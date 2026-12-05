//! Player factory for the Aoi `AOIEV8` executor (`vm`), `adopt` mode.
//!
//! The adapter is a thin shell: it mounts the game directory through
//! [`crate::archive::mount_archives`] (shared `aoi/vfs` reader), opens the boot
//! script and forwards [`crysirror_core::vm::VmAdapter`] calls to
//! [`crate::vm::Machine`]. Nothing here renders, mixes or decodes: draws go out
//! as `Command::PutVisual` after the shared `aoi/iph` decoder ran, and audio as
//! `Command::PlayAudio`/`StopAudio`.
//!
//! The boot path is the native one measured for SP.1: `0x422ce0` allocates the
//! `GameStart` task and `0x422d72` calls `0x402334(work, "pro.box", 0, 0)`, so
//! the configured container/entry pair is what a `crysirror play` boot opens.
//! The title frame is a native task (`0x409d51`), not a script draw: once that
//! script runs off its code section, [`AoiVm::step`] hands the session to
//! [`crate::native::boot_title`] once and waits for input there instead of
//! ending the session.

use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{Context, Result, ensure};
use crysirror_core::service::{HostServices, InputFrame};
use crysirror_core::state::ClientId;
use crysirror_core::vm::{VmAdapter, VmYield};
use crysirror_runtime::AdapterRegistry;
use crysirror_runtime::model::ClientSpec;
use crysirror_runtime::runtime::VmFactory;
use serde::{Deserialize, Serialize};

use crate::archive::{Mount, mount_archives};
use crate::vm::{Machine, OpenSyscall};

/// Adapter id registered in [`AdapterRegistry`].
pub const ENGINE_ID: &str = "aoi";

/// Boot configuration.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// Game directory that holds the `*.vfs` archives. Read-only.
    pub root: String,
    /// BOX8 container opened at boot (`0x402334` first argument).
    pub container: String,
    /// Entry inside that container (`0x4024b7` index 0 in the native boot).
    pub entry: String,
}

impl Config {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            !self.root.is_empty() && self.root.len() <= 1024 && !self.root.contains('\0'),
            "aoi game root"
        );
        ensure!(
            !self.container.is_empty()
                && self.container.len() <= 64
                && !self.container.contains(['/', '\\', '\0']),
            "aoi boot container"
        );
        ensure!(
            !self.entry.is_empty()
                && self.entry.len() <= 64
                && !self.entry.contains(['/', '\\', '\0']),
            "aoi boot entry"
        );
        Ok(())
    }
}

/// One Aoi client.
pub struct AoiVm {
    client: ClientId,
    mount: Mount,
    machine: Machine,
    last_error: Option<String>,
}

impl AoiVm {
    /// Mount `root` and open the boot script. No host side effect.
    pub fn new(client: ClientId, config: &Config) -> Result<Self> {
        config.validate()?;
        let mount = mount_archives(&PathBuf::from(&config.root), client)
            .with_context(|| format!("mount {}", config.root))?;
        let script = mount
            .script(&config.container, &config.entry)
            .with_context(|| format!("boot script {}/{}", config.container, config.entry))?;
        let machine = Machine::load(script)?;
        Ok(Self {
            client,
            mount,
            machine,
            last_error: None,
        })
    }

    pub fn machine(&self) -> &Machine {
        &self.machine
    }

    pub fn mount(&self) -> &Mount {
        &self.mount
    }

    pub fn last_error(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    /// `0x409d51`: the `Title` task the boot allocates as a child of `GameStart`
    /// draws the first present title entry. It is not a script draw, so it runs
    /// here rather than in [`Machine`]. A copy that carries none of the
    /// literal-pool entries fails by name instead of drawing nothing.
    fn draw_title(&mut self, host: &mut dyn HostServices) -> crysirror_core::Result<()> {
        crate::native::boot_title(&self.mount, host, self.client)
            .map(|_frame| ())
            .map_err(|error| {
                let text = format!("{error:#}");
                self.last_error = Some(text);
                vm_error(error)
            })
    }
}

fn vm_error(error: anyhow::Error) -> crysirror_core::Error {
    match error.downcast_ref::<OpenSyscall>() {
        Some(open) => crysirror_core::Error::Unsupported(open.id),
        None => crysirror_core::Error::Io(format!("{error:#}")),
    }
}

impl VmAdapter for AoiVm {
    fn engine_id(&self) -> &'static str {
        ENGINE_ID
    }

    fn snapshot_schema(&self) -> u32 {
        1
    }

    fn step(
        &mut self,
        host: &mut dyn HostServices,
        input: InputFrame,
        budget: u32,
    ) -> crysirror_core::Result<VmYield> {
        // The `GameStart` script is over and the `Title` task already ran: the
        // session stays on the title screen, which waits for input. Stepping the
        // halted machine again is not a second boot.
        if self.machine.halted() {
            return Ok(VmYield::WaitForInput);
        }
        let outcome = self
            .machine
            .step(host, input, budget.max(1), &self.mount, self.client)
            .map_err(|error| {
                let text = format!("{error:#}");
                self.last_error = Some(text);
                vm_error(error)
            })?;
        if outcome != VmYield::Halted {
            return Ok(outcome);
        }
        // `GameStart` ended where the native boot chains the next task, so this
        // is the one hand-over: the title frame goes out, the session stays up.
        self.draw_title(host)?;
        Ok(VmYield::WaitForInput)
    }

    fn snapshot(&self) -> crysirror_core::Result<Vec<u8>> {
        Ok(self.machine.snapshot())
    }

    fn restore(&mut self, bytes: &[u8]) -> crysirror_core::Result<()> {
        self.machine
            .restore(bytes)
            .map_err(|error| crysirror_core::Error::Io(format!("{error:#}")))
    }

    fn diagnostics(&self) -> Vec<u8> {
        serde_json::to_vec(&serde_json::json!({
            "engine": ENGINE_ID,
            "script": self.machine.script().label,
            "pc": self.machine.pc(),
            "unit": self.machine.unit(),
            "depth": self.machine.depth(),
            "draws": self.machine.draws().len(),
            "recorded": self.machine.unmapped().len(),
            "slots": self.machine.slots().len(),
            "counters": self.machine.counters().len(),
            "flags": self.machine.flags().len(),
            "error": self.last_error,
        }))
        .unwrap_or_default()
    }
}

struct Factory;

impl VmFactory for Factory {
    fn create(&self, client: ClientId, spec: &ClientSpec) -> Result<Box<dyn VmAdapter>> {
        ensure!(
            spec.program.is_empty(),
            "Aoi executes native AOIEV8 scripts, not data VM actions"
        );
        let config: Config = serde_json::from_value(spec.config.clone()).context("aoi config")?;
        Ok(Box::new(AoiVm::new(client, &config)?))
    }
}

/// Register the `aoi` factory. Called from `crysirror-launch`'s registry.
pub fn register(registry: &mut AdapterRegistry) -> Result<()> {
    registry.register(ENGINE_ID, Arc::new(Factory))
}
