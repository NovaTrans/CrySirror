//! Player factory for the Artemis Rev.3083 tag-stream machine (`vm`).
//!
//! The volumes are opened through the client's asset capability on the first
//! [`VmAdapter::step`], not in [`VmFactory::create`]: `create` receives no host,
//! so a mount there could only use an ambient filesystem path. Keeping the
//! stream handles client-scoped also keeps network sources working.
use crate::pfs::{self, Pack};
use crate::provider::PackProvider;
use crate::vm::{Boot, Machine};
use anyhow::{bail, ensure, Result};
use crysirror_core::{
    path::{Mount, VfsPath},
    service::{HostServices, InputFrame},
    state::ClientId,
    vm::{VmAdapter, VmYield},
    Error,
};
use crysirror_runtime::{model::ClientSpec, runtime::VmFactory, AdapterRegistry};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// The only ABI profile with sample evidence.
pub const PROFILE: &str = "artemis-pf8-v1";

fn default_fps() -> u32 {
    60
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// ABI profile; only [`PROFILE`] has evidence in this sample.
    pub profile: String,
    /// `BOOT` start-up script, pack-relative.
    pub boot: String,
    /// `WIDTH`/`HEIGHT` stage extent.
    pub canvas: [u32; 2],
    /// `FPS` start-up rate; 60 when `system.ini` omits the key.
    #[serde(default = "default_fps")]
    pub fps: u32,
    /// `SAVEPATH` write scope.
    pub save_path: String,
    /// `pf8` volumes in mount order, asset-root relative: `root.pfs` first,
    /// then `root.pfs.NNN` ascending. A later volume overrides an earlier name.
    pub volumes: Vec<String>,
}
impl Config {
    pub fn validate(&self) -> Result<()> {
        ensure!(self.profile == PROFILE, "unsupported Artemis ABI profile `{}`", self.profile);
        ensure!(
            VfsPath::new(Mount::Asset, &self.boot)?.relative() == self.boot,
            "Artemis BOOT script is not a canonical pack path: `{}`",
            self.boot
        );
        ensure!(self.canvas.iter().all(|axis| (1..=8192).contains(axis)), "Artemis canvas dimensions");
        ensure!((1..=240).contains(&self.fps), "Artemis frame rate");
        ensure!(
            VfsPath::new(Mount::Save, &self.save_path)?.relative() == self.save_path,
            "Artemis SAVEPATH is not a canonical write scope: `{}`",
            self.save_path
        );
        ensure!(!self.volumes.is_empty() && self.volumes.len() <= 8, "Artemis volume list");
        // Mount order decides which payload wins, so a shuffled list would
        // silently read a different game.
        ensure!(self.volumes[0] == pfs::BASE_VOLUME, "Artemis volumes must start with `{}`", pfs::BASE_VOLUME);
        let mut previous: Option<u64> = None;
        for name in &self.volumes[1..] {
            ensure!(
                VfsPath::new(Mount::Asset, name)?.relative() == name,
                "Artemis volume is not a canonical pack path: `{name}`"
            );
            let digits = name
                .strip_prefix(pfs::BASE_VOLUME)
                .and_then(|rest| rest.strip_prefix('.'))
                .filter(|suffix| !suffix.is_empty() && suffix.bytes().all(|byte| byte.is_ascii_digit()));
            let Some(digits) = digits else {
                bail!("Artemis patch volume `{name}` is not `{}` plus a numeric suffix", pfs::BASE_VOLUME);
            };
            let number = digits.parse::<u64>()?;
            ensure!(
                previous.is_none_or(|previous| number > previous),
                "Artemis patch volumes must ascend: `{name}`"
            );
            previous = Some(number);
        }
        Ok(())
    }
}

/// The native Artemis machine behind the shared adapter port.
pub struct ArtemisVm {
    client: ClientId,
    config: Config,
    /// Present once the capability streams are mounted and the boot stream is
    /// loaded; every `Open` contract surfaces through `step` errors.
    machine: Option<Machine>,
    /// Last step failure, repeated in diagnostics.
    last_error: Option<String>,
}

impl ArtemisVm {
    fn new(client: ClientId, config: Config) -> Self {
        Self {
            client,
            config,
            machine: None,
            last_error: None,
        }
    }

    /// Mounts the configured volumes from the client's asset capability and
    /// boots the pack's start-up stream.
    ///
    /// Reads are streamed: every volume stays a ranged capability reader, so
    /// the 3 GB sample pack is never copied into memory.
    fn mount(&mut self, host: &mut dyn HostServices) -> Result<()> {
        let storage = host
            .storage(self.client)
            .map_err(|error| anyhow::anyhow!("Artemis asset capability: {error}"))?;
        let mut volumes = Vec::with_capacity(self.config.volumes.len());
        for name in &self.config.volumes {
            let path = VfsPath::new(Mount::Asset, name)?;
            let source = storage
                .open_read(&path)
                .map_err(|error| anyhow::anyhow!("Artemis volume `{name}`: {error}"))?;
            volumes.push((name.clone(), source));
        }
        let pack: Pack = pfs::mount_readers(volumes)?;
        let boot = Boot {
            script: self.config.boot.clone(),
            canvas: self.config.canvas,
            fps: self.config.fps,
            save_path: self.config.save_path.clone(),
        };
        let machine = Machine::boot_with(self.client, pack, boot)?;
        // The native layer tree draws pack entries where they are stored, so
        // the pack is mounted in the client's asset namespace once: every
        // later `lyc` references the entry by path instead of publishing a
        // copy through `upload_encoded_image`.
        host.mount_asset_provider(
            self.client,
            "",
            Arc::new(PackProvider::new(machine.pack().clone())),
        )
        .map_err(|error| anyhow::anyhow!("Artemis asset provider: {error}"))?;
        self.machine = Some(machine);
        Ok(())
    }

    fn failure(&mut self, error: anyhow::Error) -> Error {
        let error = format!("{error:#}");
        self.last_error = Some(error.clone());
        Error::Io(error)
    }
}

impl VmAdapter for ArtemisVm {

    /// The framework boot runs several Lua files and the tag stream to its
    /// first named gate; the 1024-instruction default would stretch that over
    /// minutes at one step per frame. The host clamps this to 100_000.
    fn instruction_budget(&self) -> u32 {
        100_000
    }
    fn engine_id(&self) -> &'static str {
        "artemis"
    }
    fn snapshot_schema(&self) -> u32 {
        1
    }
    /// Dormant boot phase: the volumes are read through the host capability,
    /// which only `step` receives.
    fn preparation_pending(&self) -> bool {
        self.machine.is_none()
    }
    fn step(
        &mut self,
        host: &mut dyn HostServices,
        input: InputFrame,
        budget: u32,
    ) -> crysirror_core::Result<VmYield> {
        if self.machine.is_none() {
            if let Err(error) = self.mount(host) {
                return Err(self.failure(error));
            }
            // Ready now; the boot stream itself starts on the next tick.
            return Ok(VmYield::BudgetExhausted);
        }
        let machine = self.machine.as_mut().expect("machine mounted above");
        match machine.step(host, input, budget.max(1)) {
            Ok(yielded) => Ok(yielded),
            Err(error) => Err(self.failure(error)),
        }
    }
    /// No native snapshot strategy exists: `BOWG`/`BOWX` plus a Pluto payload
    /// is registered in SATD, so this stays a visible refusal.
    fn snapshot(&self) -> crysirror_core::Result<Vec<u8>> {
        Err(Error::Unsupported("Artemis snapshot"))
    }
    fn restore(&mut self, _bytes: &[u8]) -> crysirror_core::Result<()> {
        Err(Error::Unsupported("Artemis restore"))
    }
    fn diagnostics(&self) -> Vec<u8> {
        let mut report = match &self.machine {
            Some(machine) => {
                let mut report = serde_json::from_slice(&machine.diagnostics())
                    .unwrap_or_else(|_| serde_json::json!({"engine": "artemis"}));
                report["booted"] = serde_json::Value::Bool(true);
                report
            }
            None => serde_json::json!({
                "engine": "artemis",
                "booted": false,
                "profile": self.config.profile,
                "boot": self.config.boot,
                "canvas": self.config.canvas,
                "fps": self.config.fps,
                "save_path": self.config.save_path,
                "volumes": self.config.volumes,
            }),
        };
        if let Some(error) = &self.last_error {
            report["error"] = serde_json::Value::String(error.clone());
        }
        serde_json::to_vec(&report).unwrap_or_default()
    }
}

pub struct Factory;
impl VmFactory for Factory {
    fn create(&self, client: ClientId, spec: &ClientSpec) -> Result<Box<dyn VmAdapter>> {
        ensure!(spec.program.is_empty(), "Artemis executes native tag streams, not data VM actions");
        let config: Config = serde_json::from_value(spec.config.clone())?;
        config.validate()?;
        Ok(Box::new(ArtemisVm::new(client, config)))
    }
}

pub fn register(registry: &mut AdapterRegistry) -> Result<()> {
    registry.register("artemis", Arc::new(Factory))
}
