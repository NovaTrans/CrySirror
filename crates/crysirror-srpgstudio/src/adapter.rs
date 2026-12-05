// SPDX-License-Identifier: MPL-2.0
//! The SRPG Studio port: registration, the copy's config and the VM itself.
//!
//! The engine has no bytecode. `game.exe` hands the 255 JavaScript units of one
//! plaintext `data.dts` store to its script host and drives them through the
//! `root.*` members of the `MyScriptLib`/`IRootItem` surface and the 27
//! `ScriptCall_*` hooks ([`crate::script_js`], [`crate::host_api`]).
//! [`register`] links engine id `srpgstudio` into the player's registry,
//! [`Config`] names the copy, and [`SrpgVm`] boots the record store and the
//! script layer.
//!
//! Boot runs in bounded phases so the owner never loses a frame to an unbounded
//! read: one phase opens `data.dts` and walks its store run, the next evaluates
//! every `.js` unit on the workspace's pinned Boa, and the last decrypts the data
//! section that follows the store run. A phase that outlives the tick's
//! allowance yields [`VmYield::BudgetExhausted`].
//!
//! The native event/data driver — the layer that turns decrypted data records
//! into `BaseEventCommand` instances, calls the hooks and consumes the player's
//! commands — is implemented as far as its input is established: the data
//! section after the store run is decrypted and its key copy checked
//! ([`crate::event::DataSection`]), the record grammar and the five command
//! classes whose `load` was read are decoded ([`crate::event::COMMAND_CLASSES`]),
//! and [`crate::event::Machine`] runs one cycle call per frame. What is still
//! missing is the container that maps a list to its class, so no command of an
//! installed copy can be addressed ([`SATD_CONTAINER`], registered in `SATD.md`).
//! The session therefore hands the host one frame boundary ([`VmYield::WaitUntil`])
//! and then parks at [`VmYield::WaitForInput`], reporting the boundary once at
//! error level instead of advancing a scenario it cannot address.
//! `docs/validation/srpgstudio.md` records what is observed and what stays
//! unobserved.

use std::{
    cell::RefCell,
    fs::File,
    path::PathBuf,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail, ensure};
use crysirror_core::{
    Error,
    service::{HostServices, InputFrame},
    state::ClientId,
    vm::{VmAdapter, VmYield},
};
use crysirror_runtime::{AdapterRegistry, model::ClientSpec, runtime::VmFactory};
use serde::Deserialize;

use crate::{
    archive::sdts::{Store, read_data_section, read_header, read_store_run},
    crypto::{derive_data_schedule, record_material},
    event::DataSection,
    host_api::{self, RootMember, Variant},
    script_js::{Js, JsString, JsValue, LoadReport, RootDispatch, SRPG_STUDIO_JS},
};

/// Engine id of this port, as the launch plan and the registry spell it.
pub const ENGINE_ID: &str = "srpgstudio";

/// Debt id: the command container that maps a record list to its class, which is
/// what would let an installed copy's commands be addressed.
pub const SATD_CONTAINER: &str = "SATD-srpgstudio-event-container";

/// Debt id: the range and seed of `root.getRandomNumber`'s stream.
pub const SATD_RANDOM: &str = "SATD-srpgstudio-random-number";

/// The port's frame cadence: one boundary per 60 Hz frame.
const FRAME_MS: u64 = 16;
/// How long one tick may spend on boot phases before it hands the frame back.
const SLICE: Duration = Duration::from_millis(4);
/// Start of the session's random stream. Fixed so a run is reproducible; the
/// retail seed is not observable ([`SATD_RANDOM`]).
const STREAM_SEED: u64 = 0x9E37_79B9_7F4A_7C15;

/// What the launch plan says about one installed copy.
///
/// Detection writes all three fields; a hand-written project may omit
/// `language` because the text tables are not read yet.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// Absolute path of the installed copy: the directory holding `data.dts`
    /// and `runtime.rts`. The port opens the containers through it read-only and
    /// never writes under it.
    pub game_dir: PathBuf,
    /// Language name from the copy's own list (`japanese`, `english`, …). The
    /// `localization.dat`/`language.dat` tables are not read yet, so the value is
    /// validated and then unused.
    #[serde(default)]
    pub language: Option<String>,
    /// Game area `[width, height]` the port asks the host to present. It is the
    /// value `root.getGameAreaWidth`/`getGameAreaHeight` answer with.
    pub screen: [u32; 2],
}

impl Config {
    /// Reject a config the port cannot run, before any file is opened.
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.game_dir.is_absolute(),
            "srpgstudio: game_dir must be the host's absolute path to the installed copy, \
             got {:?}",
            self.game_dir
        );
        ensure!(
            self.screen.iter().all(|side| (1..=8192).contains(side)),
            "srpgstudio: game area {}x{} is outside the presenter's range",
            self.screen[0],
            self.screen[1]
        );
        if let Some(language) = &self.language {
            ensure!(
                !language.is_empty()
                    && language.len() <= 32
                    && language
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'),
                "srpgstudio: language {language:?} is not a name of the engine's own \
                 language list"
            );
        }
        Ok(())
    }
}

/// Builds this port's VMs. Dormant: `create` reads no file and opens no window.
pub struct Factory;

impl VmFactory for Factory {
    fn create(&self, client: ClientId, spec: &ClientSpec) -> Result<Box<dyn VmAdapter>> {
        ensure!(
            spec.program.is_empty(),
            "srpgstudio: the engine runs the game's own JavaScript; a data-VM program \
             must be empty"
        );
        let config: Config =
            serde_json::from_value(spec.config.clone()).context("srpgstudio: config")?;
        config.validate()?;
        Ok(Box::new(SrpgVm::new(client, config)))
    }
}

/// Link the port into a player's adapter registry.
pub fn register(registry: &mut AdapterRegistry) -> Result<()> {
    registry.register(ENGINE_ID, Arc::new(Factory))?;
    Ok(())
}

/// One boot phase, or the report of a finished boot.
enum Boot {
    /// Nothing of the copy is open.
    Closed,
    /// `data.dts` is open and its store run is walked; the script store is known.
    Opened { file: File, store: Store },
    /// Every `.js` unit of the store ran on the script host.
    Loaded(LoadReport),
}

/// Session state `root.*` members read.
#[derive(Debug)]
struct Session {
    /// Pointer position of the host's last admitted input frame.
    pointer: [i32; 2],
    stream: u64,
}

impl Session {
    fn new() -> Self {
        Self {
            pointer: [0, 0],
            stream: STREAM_SEED,
        }
    }

    /// One value of the session stream, in `[0, 1)` ([`SATD_RANDOM`]).
    fn random(&mut self) -> f64 {
        self.stream ^= self.stream << 13;
        self.stream ^= self.stream >> 7;
        self.stream ^= self.stream << 17;
        (self.stream >> 11) as f64 / (1u64 << 53) as f64
    }
}

/// The SRPG Studio session a player's runtime steps.
pub struct SrpgVm {
    client: ClientId,
    config: Config,
    boot: Boot,
    session: Rc<RefCell<Session>>,
    js: Option<Js>,
    /// The decrypted data section after the store run, once its key copy checks
    /// out against `system.dat`'s body.
    data: Option<DataSection>,
    /// The frame boundary handed to the host after boot.
    frame_due: Option<u64>,
    /// Set once the boundary passed and the session has no addressable command.
    parked: bool,
}

impl SrpgVm {
    /// A dormant session: no file is open and the script host does not exist yet.
    pub fn new(client: ClientId, config: Config) -> Self {
        let session = Session::new();
        Self {
            client,
            config,
            boot: Boot::Closed,
            session: Rc::new(RefCell::new(session)),
            js: None,
            data: None,
            frame_due: None,
            parked: false,
        }
    }

    /// Open `data.dts` read-only and walk its store run.
    fn open(&mut self) -> Result<()> {
        let path = self.config.game_dir.join("data.dts");
        let mut file = File::open(&path)
            .with_context(|| format!("srpgstudio: cannot open {} read-only", path.display()))?;
        let header = read_header(&mut file)
            .with_context(|| format!("srpgstudio: {} is not an SDTS v1 container", path.display()))?;
        let run_start = *header
            .groups
            .last()
            .context("srpgstudio: the SDTS header declares no group table")?;
        let stores = read_store_run(&mut file, run_start, header.payload_end).with_context(|| {
            format!(
                "srpgstudio: the store run {run_start:#x}..{:#x} of {} does not align",
                header.payload_end,
                path.display()
            )
        })?;
        let store = stores
            .into_iter()
            .find(|store| {
                store
                    .records
                    .iter()
                    .any(|record| record.name.to_ascii_lowercase().ends_with(".js"))
            })
            .context("srpgstudio: the store run carries no `.js` unit")?;
        self.boot = Boot::Opened { file, store };
        Ok(())
    }

    /// Build the script host, publish the declared `root` surface and evaluate
    /// every unit of the store in definition order.
    fn load(&mut self, host: &mut dyn HostServices, mut file: File, store: Store) -> Result<()> {
        let mut js = Js::new(&SRPG_STUDIO_JS)?;
        js.set_dispatch(Box::new(RootSurface {
            screen: self.config.screen,
            session: Rc::clone(&self.session),
        }));
        for member in host_api::ROOT_MEMBERS {
            js.register_root(member.name)?;
        }
        let report = {
            let mut scope = js.host(host);
            scope.load_store(&store, &mut file)?
        };
        log::info!(
            "srpgstudio: {} of {} script units of {} evaluated in definition order, {} \
             unit error(s); {} declared root members published",
            report.evaluated,
            report.units,
            self.config.game_dir.display(),
            report.failed.len(),
            host_api::ROOT_MEMBERS.len()
        );
        for (unit, error) in &report.failed {
            log::warn!("srpgstudio: unit {unit} did not evaluate: {error}");
        }
        self.js = Some(js);
        self.boot = Boot::Loaded(report);
        Ok(())
    }

    /// Decrypt the data section after the store run and check its self-proof.
    ///
    /// The section is the game's own data (`crypto::derive_data_schedule`); its
    /// first 16 bytes are `system.dat[8..24]`, so a wrong key or boundary fails
    /// by name here instead of decoding a keystream.
    fn read_data(&mut self) -> Result<()> {
        let path = self.config.game_dir.join("data.dts");
        let mut file = File::open(&path)
            .with_context(|| format!("srpgstudio: cannot open {} read-only", path.display()))?;
        let header = read_header(&mut file)
            .with_context(|| format!("srpgstudio: {} is not an SDTS v1 container", path.display()))?;
        let system_path = self.config.game_dir.join("system.dat");
        let system = std::fs::read(&system_path).with_context(|| {
            format!(
                "srpgstudio: cannot read {} (the data section's key travels in it)",
                system_path.display()
            )
        })?;
        let material = record_material(&system)
            .with_context(|| format!("srpgstudio: {} is not an SDAT file", system_path.display()))?;
        let plaintext = read_data_section(&mut file, &header, Some(&derive_data_schedule()))
            .with_context(|| {
                format!(
                    "srpgstudio: the data section of {} cannot be decrypted",
                    path.display()
                )
            })?;
        let section = DataSection::open(plaintext, &material)?;
        log::info!(
            "srpgstudio: {} data section bytes decrypted from {:#x}, leading word {}, per-class \
             loaders at {:#x}",
            section.bytes().len(),
            header.payload_end,
            section.lead(),
            section.cursor()
        );
        self.data = Some(section);
        Ok(())
    }

    /// Run the next boot phase.
    fn boot_phase(&mut self, host: &mut dyn HostServices) -> Result<()> {
        match std::mem::replace(&mut self.boot, Boot::Closed) {
            Boot::Closed => self.open(),
            Boot::Opened { file, store } => self.load(host, file, store),
            Boot::Loaded(report) => {
                self.boot = Boot::Loaded(report);
                if self.data.is_none() {
                    return self.read_data();
                }
                Ok(())
            }
        }
    }

    fn ready(&self) -> bool {
        matches!(self.boot, Boot::Loaded(_)) && self.data.is_some()
    }

    /// Boot within the tick's allowance: phases run while the budget and the
    /// slice have room, otherwise the host gets the frame back.
    fn boot(&mut self, host: &mut dyn HostServices, budget: u32) -> Result<Option<VmYield>> {
        let started = Instant::now();
        let mut admitted = 0u32;
        while !self.ready() {
            if admitted >= budget || (admitted > 0 && started.elapsed() >= SLICE) {
                return Ok(Some(VmYield::BudgetExhausted));
            }
            self.boot_phase(host)?;
            admitted += 1;
        }
        Ok(None)
    }

    /// The frame boundary after boot, then the parked session.
    fn present(&mut self, host: &mut dyn HostServices) -> Result<VmYield> {
        let now = host.now_ms();
        match self.frame_due {
            None if !self.parked => {
                let due = now.saturating_add(FRAME_MS);
                self.frame_due = Some(due);
                Ok(VmYield::WaitUntil(due))
            }
            Some(due) if now < due => Ok(VmYield::WaitUntil(due)),
            Some(_) => {
                self.frame_due = None;
                self.parked = true;
                let (units, evaluated) = match &self.boot {
                    Boot::Loaded(report) => (report.units, report.evaluated),
                    _ => (0, 0),
                };
                let (bytes, lead, cursor) = match &self.data {
                    Some(section) => (section.bytes().len(), section.lead(), section.cursor()),
                    None => (0, 0, 0),
                };
                log::error!(
                    "srpgstudio: {evaluated}/{units} script units and the {bytes}-byte data \
                     section are loaded (leading word {lead}, loaders at {cursor:#x}), but the \
                     command container that maps a record list to its class is not read \
                     ({SATD_CONTAINER}); no event command can be addressed, so the session has \
                     no frame work and waits for the player"
                );
                Ok(VmYield::WaitForInput)
            }
            None => Ok(VmYield::WaitForInput),
        }
    }
}

/// A port error as the runtime's error: the message keeps the named cause.
fn port(error: anyhow::Error) -> Error {
    Error::Io(format!("{error:#}"))
}

impl VmAdapter for SrpgVm {
    fn engine_id(&self) -> &'static str {
        ENGINE_ID
    }

    fn snapshot_schema(&self) -> u32 {
        1
    }

    /// True until the container is walked and every unit has run.
    fn preparation_pending(&self) -> bool {
        !self.ready()
    }

    fn step(
        &mut self,
        host: &mut dyn HostServices,
        input: InputFrame,
        instruction_budget: u32,
    ) -> crysirror_core::Result<VmYield> {
        self.session.borrow_mut().pointer = [input.pointer_x, input.pointer_y];
        match self.boot(host, instruction_budget).map_err(port)? {
            Some(yielded) => Ok(yielded),
            None => self.present(host).map_err(port),
        }
    }

    fn snapshot(&self) -> crysirror_core::Result<Vec<u8>> {
        Err(Error::Unsupported("SRPG Studio session snapshot"))
    }

    fn restore(&mut self, _bytes: &[u8]) -> crysirror_core::Result<()> {
        Err(Error::Unsupported("SRPG Studio session snapshot"))
    }

    /// `save%02d.sav`/`interruption.sav` stay unread: the envelope is not
    /// established, so the port refuses instead of guessing one.
    fn export_original_save(&mut self) -> crysirror_core::Result<Vec<u8>> {
        Err(Error::Unsupported("SRPG Studio save%02d.sav"))
    }

    fn import_original_save(&mut self, _bytes: &[u8]) -> crysirror_core::Result<()> {
        Err(Error::Unsupported("SRPG Studio save%02d.sav"))
    }

    fn diagnostics(&self) -> Vec<u8> {
        let (phase, report) = match &self.boot {
            Boot::Closed => ("closed", None),
            Boot::Opened { .. } => ("opened", None),
            Boot::Loaded(report) => ("loaded", Some(report)),
        };
        let value = serde_json::json!({
            "engine": ENGINE_ID,
            "client": self.client.0,
            "phase": phase,
            "units": report.map_or(0, |report| report.units),
            "evaluated": report.map_or(0, |report| report.evaluated),
            "failed": report.map(|report| report.failed.clone()).unwrap_or_default(),
            "root_members": host_api::ROOT_MEMBERS.len(),
            "data_section_bytes": self.data.as_ref().map_or(0, |section| section.bytes().len()),
            "data_lead": self.data.as_ref().map(|section| section.lead()),
            "data_cursor": self.data.as_ref().map(|section| section.cursor()),
            "parked": self.parked,
            "frame_due": self.frame_due,
            "satd": SATD_CONTAINER,
        });
        serde_json::to_vec(&value).unwrap_or_default()
    }
}

/// Answers `root.*` calls of the game's scripts.
///
/// Only the members whose native contract 06.5 established answer, and each
/// answer comes from the state named by its row's [`host_api::Dependency`]: the host's last
/// admitted pointer, the session's game area or the session's random stream. The
/// drawing, text and audio members are `Open` rows, so they reach no host
/// service yet: their calls fail by name in [`host_api::call_root`] instead of
/// answering a guessed value.
struct RootSurface {
    screen: [u32; 2],
    session: Rc<RefCell<Session>>,
}

impl RootDispatch for RootSurface {
    fn call_root(
        &mut self,
        _host: &mut dyn HostServices,
        member: &str,
        args: &[JsValue],
    ) -> Result<JsValue> {
        let mut arguments = Vec::with_capacity(args.len());
        for value in args {
            arguments.push(variant_of(value)?);
        }
        let session = Rc::clone(&self.session);
        let screen = self.screen;
        let mut answer = move |row: &'static RootMember, _args: &[Variant]| -> Result<Variant> {
            match row.name {
                "getMouseX" => Ok(Variant::Number(f64::from(session.borrow().pointer[0]))),
                "getMouseY" => Ok(Variant::Number(f64::from(session.borrow().pointer[1]))),
                "getGameAreaWidth" => Ok(Variant::Number(f64::from(screen[0]))),
                "getGameAreaHeight" => Ok(Variant::Number(f64::from(screen[1]))),
                "getRandomNumber" => Ok(Variant::Number(session.borrow_mut().random())),
                other => bail!(
                    "srpgstudio: root.{other} is a {:?} member and this port has no service \
                     behind it yet",
                    row.dependency
                ),
            }
        };
        Ok(value_of(host_api::call_root(
            member,
            &arguments,
            &mut answer,
        )?)?)
    }
}

/// One script value as the VARIANT the host boundary carries.
fn variant_of(value: &JsValue) -> Result<Variant> {
    if value.is_undefined() {
        return Ok(Variant::Undefined);
    }
    if let Some(boolean) = value.as_boolean() {
        return Ok(Variant::Boolean(boolean));
    }
    if let Some(number) = value.as_number() {
        return Ok(Variant::Number(number));
    }
    if let Some(text) = value.as_string() {
        return Ok(Variant::Text(text.to_std_string_escaped()));
    }
    bail!(
        "srpgstudio: a script argument of this kind has no VARIANT shape at the host \
         boundary ({} call site(s) use the member)",
        host_api::DENOMINATOR
    )
}

/// The VARIANT a member answered as the script's value.
fn value_of(variant: Variant) -> Result<JsValue> {
    match variant {
        Variant::Undefined => Ok(JsValue::undefined()),
        Variant::Boolean(boolean) => Ok(JsValue::from(boolean)),
        Variant::Number(number) => Ok(JsValue::from(number)),
        Variant::Text(text) => Ok(JsValue::from(JsString::from(text))),
        Variant::Handle(_) => bail!(
            "srpgstudio: an opaque handle cannot cross into the script layer; the port \
             carries no handle table yet"
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crysirror_core::{
        path::VfsPath,
        service::FileSystem,
        state::Command,
    };

    struct Host {
        clock: u64,
    }

    impl FileSystem for Host {
        fn read(&mut self, _client: ClientId, _path: &VfsPath) -> crysirror_core::Result<Vec<u8>> {
            Err(Error::NotFound)
        }
        fn write_atomic(
            &mut self,
            _client: ClientId,
            _path: &VfsPath,
            _data: &[u8],
        ) -> crysirror_core::Result<()> {
            Err(Error::ReadOnly)
        }
    }

    impl HostServices for Host {
        fn submit(
            &mut self,
            _client: ClientId,
            _commands: &[Command],
        ) -> crysirror_core::Result<()> {
            Ok(())
        }
        fn now_ms(&self) -> u64 {
            self.clock
        }
    }

    fn session(pointer: [i32; 2]) -> Rc<RefCell<Session>> {
        let mut state = Session::new();
        state.pointer = pointer;
        Rc::new(RefCell::new(state))
    }

    #[test]
    fn root_surface_answers_the_established_members() -> Result<()> {
        let mut host = Host { clock: 0 };
        let session = session([17, 23]);
        let mut js = Js::new(&SRPG_STUDIO_JS)?;
        js.set_dispatch(Box::new(RootSurface {
            screen: [640, 480],
            session: Rc::clone(&session),
        }));
        for member in host_api::ROOT_MEMBERS {
            js.register_root(member.name)?;
        }
        let mut scope = js.host(&mut host);
        let width = scope.eval_code("root.getGameAreaWidth()")?;
        assert_eq!(width.as_number(), Some(640.0));
        let height = scope.eval_code("root.getGameAreaHeight()")?;
        assert_eq!(height.as_number(), Some(480.0));
        let x = scope.eval_code("root.getMouseX()")?;
        assert_eq!(x.as_number(), Some(17.0));
        let y = scope.eval_code("root.getMouseY()")?;
        assert_eq!(y.as_number(), Some(23.0));
        let first = scope.eval_code("root.getRandomNumber()")?;
        let first = first.as_number().expect("a number");
        assert!(
            (0.0..1.0).contains(&first),
            "the session stream answers in [0, 1), got {first}"
        );
        let error = scope
            .eval_code("root.getAllResourceHandle()")
            .expect_err("a member outside the declared surface");
        assert!(
            error.to_string().contains("getAllResourceHandle"),
            "an unlisted member fails with its name: {error}"
        );
        Ok(())
    }
}
