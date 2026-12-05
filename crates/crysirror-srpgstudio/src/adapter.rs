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
//! every `.js` unit on the workspace's pinned Boa, the next decrypts the data
//! section that follows the store run, and the last addresses its first event
//! page. A phase that outlives the tick's allowance yields
//! [`VmYield::BudgetExhausted`].
//!
//! The native event/data driver turns the decrypted section into event pages and
//! runs them: a page is data class 501, a command record is data class 502 and
//! names its own class through the type tag its `load` reads, and
//! [`crate::event::Machine`] runs one enter or move call per frame. The page list
//! is accepted by its own structure ([`crate::event::locate_page_list`]) because
//! the fixed sequence of data-class lists before it is not decoded yet; that
//! residual is recorded in `SATD.md`. While a record runs, the session publishes
//! it as the top scene record and as the object `root.getEventCommandObject()`
//! answers. A page whose list ended, or that reached a command `game.exe`
//! implements alone, waits for the player.
//! `docs/validation/srpgstudio.md` records what is observed and what stays
//! unobserved.

use std::{
    cell::RefCell,
    collections::BTreeMap,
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
    event::{
        Answer, CommandObject, DataSection, MOVE_END, Machine, PageList, Phase,
        VERSION_GATED_TAG, locate_page_list,
    },
    host_api::{self, RootMember, Variant},
    script_js::{Js, JsString, JsValue, LoadReport, RootDispatch, SRPG_STUDIO_JS, ScriptContext},
};

/// Engine id of this port, as the launch plan and the registry spell it.
pub const ENGINE_ID: &str = "srpgstudio";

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

/// The scene type that marks a running event command (native `0x0A`).
///
/// The handlers test one scene record's first field against this value before
/// they read or write the command's state.
const EVENT_SCENE: i32 = 0x0A;

/// The background state the engine draws as visible (native `0x64`).
const BACKGROUND_VISIBLE: i32 = 0x64;

/// The project record's layout metrics and flags.
///
/// One field per member whose handler loads `[0x503270]+offset`, so the offsets
/// are the addressing evidence and the field names are the reading. The record
/// itself is not decoded yet, so every field starts at the value a zeroed
/// record would hold; that gap is `SATD-srpgstudio-project-fields`.
#[derive(Debug, Default)]
struct Project {
    /// `+0x6B0` / `+0x6B4`: the large-face portrait size.
    large_face: [i32; 2],
    /// `+0x6B8`: whether the project uses large faces.
    large_face_use: bool,
    /// `+0x6C4`: whether the message window black-out is enabled.
    message_blackout: bool,
    /// `+0x6C8`: whether the message window is fixed in place.
    message_window_fixed: bool,
    /// `+0x6F8` / `+0x6FC`: the character-chip size.
    char_chip: [i32; 2],
    /// `+0x700` / `+0x704`: the icon size.
    icon: [i32; 2],
    /// `+0x708` / `+0x70C`: the map-chip size.
    map_chip: [i32; 2],
    /// `+0x5F4`: the opening-skip flag, read only through the console gate.
    opening_event_skip: bool,
}

/// One record of the engine's scene stack.
///
/// The native records are 36 bytes at `[0x502FB4]+0x56FB8`: the scene type at
/// `+0`, and at `+0xC` the event command's type, zero when no command runs.
#[derive(Debug, Clone, Copy)]
struct Scene {
    scene_type: i32,
    command_type: Option<i32>,
}

/// Session state `root.*` members read.
///
/// Each field names the native storage its handler body loads or stores, so a
/// row's [`host_api::Dependency`] can be traced back to a byte range. The
/// values the port cannot read yet (the project record and the game.ini flags)
/// start at the value a zeroed engine field would hold and are registered in
/// `SATD.md`.
#[derive(Debug)]
struct Session {
    /// Pointer position of the host's last admitted input frame (`[0x510550]`).
    pointer: [i32; 2],
    /// The stream behind `getRandomNumber` (`[0x503118]`).
    stream: u64,
    /// The game area the host presents (`[0x503108]` / `[0x503110]`).
    screen: [u32; 2],
    /// The project record (`[0x503270]`).
    project: Project,
    /// The game area's viewport origin (`[0x5102CC]` / `[0x5102C8]`).
    viewport: [i32; 2],
    /// `[0x510500]+0x14`: the screen-mode state; zero means the mode is
    /// resolved from the full-screen flag, non-zero means mode 0.
    screen_state: u32,
    /// `[0x510500]+0x18`: whether the app runs full screen.
    full_screen: bool,
    /// `[0x502FB4]+0x4F1D8`: the high-performance flag.
    high_perf: bool,
    /// `game.ini` `TestPlay`: the test-play flag.
    test_play: bool,
    /// `[0x510500]+4 -> +8`: the absolute-hit flag; `None` is the null pointer
    /// the handler answers FALSE from.
    absolute_hit: Option<bool>,
    /// `[0x5102EC`: the debug console gate `log` and `isOpeningEventSkip` test.
    console: bool,
    /// `[0x502FB4]+0x57208`, seven slots: the system settings table.
    settings: [bool; 7],
    /// `[0x502FB4]+0x5715C`: the self-switch slots, sparse because the native
    /// writer bounds no index.
    self_switches: BTreeMap<u32, bool>,
    /// `[0x502FB4]+0xEFC`: the event skip flag.
    skip_mode: bool,
    /// `[0x502FB4]+0x4F20C`: the event exit code.
    exit_code: i32,
    /// `[0x502FB4]+0x56F8C -> +0xA4`: the event background state.
    background: i32,
    /// `[0x502FB4]+0x57120`: the chain-event slot count, one more than the
    /// count the getter answers.
    chain_slots: i32,
    /// `[0x502FB4]+0x56FB8`: the scene stack, base first.
    scenes: Vec<Scene>,
    /// The command object `root.getEventCommandObject()` answers, set while the
    /// event machine runs a command record.
    command: Option<CommandObject>,
}

impl Session {
    fn new(screen: [u32; 2]) -> Self {
        Self {
            pointer: [0, 0],
            stream: STREAM_SEED,
            screen,
            project: Project::default(),
            viewport: [0, 0],
            screen_state: 0,
            full_screen: false,
            high_perf: false,
            test_play: false,
            absolute_hit: None,
            console: false,
            settings: [false; 7],
            self_switches: BTreeMap::new(),
            skip_mode: false,
            exit_code: 0,
            background: 0,
            chain_slots: 0,
            scenes: Vec::new(),
            command: None,
        }
    }

    /// One value of the session stream ([`SATD_RANDOM`]).
    ///
    /// The native handler at `0x426F40` advances `[0x503118]` with the C
    /// library's linear congruential step, `state = state * 0x343FD + 0x269EC3`,
    /// and answers `(state >> 16) & 0x7FFF`, so the answer is an integer in
    /// `[0, 32767]` and not a fraction.
    fn random(&mut self) -> i32 {
        self.stream = self
            .stream
            .wrapping_mul(0x343F_D)
            .wrapping_add(0x269E_C3);
        ((self.stream >> 16) & 0x7FFF) as i32
    }

    /// The scene record the handlers read: the top of the stack.
    fn top(&self) -> Option<&Scene> {
        self.scenes.last()
    }

    /// The scene type of the top record, zero when the stack is empty.
    fn current_scene(&self) -> i32 {
        self.top().map_or(0, |scene| scene.scene_type)
    }

    /// Whether an event command is running on the top record.
    fn in_event_scene(&self) -> bool {
        self.top().is_some_and(|scene| scene.scene_type == EVENT_SCENE)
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
    /// The page list the container addressed, and the machine that runs it.
    page_list: Option<PageList>,
    events: Option<Machine>,
    /// Offset of the addressed page list inside the section.
    page_offset: Option<usize>,
    /// The frame boundary handed to the host.
    frame_due: Option<u64>,
    /// Set once the event machine ended or stopped on a class the engine
    /// implements alone; the session then waits for the player.
    event_idle: bool,
}

impl SrpgVm {
    /// A dormant session: no file is open and the script host does not exist yet.
    pub fn new(client: ClientId, config: Config) -> Self {
        let session = Session::new(config.screen);
        Self {
            client,
            config,
            boot: Boot::Closed,
            session: Rc::new(RefCell::new(session)),
            js: None,
            data: None,
            page_list: None,
            events: None,
            page_offset: None,
            frame_due: None,
            event_idle: false,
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

    /// Address one event page through the container the engine uses.
    ///
    /// The page list is the data class 501 list an event record holds. A list is
    /// accepted only when its pages, the tagged command lists inside them and the
    /// event-record tail all parse; the first one is the session's event work.
    fn locate_events(&mut self) -> Result<()> {
        let section = self
            .data
            .as_ref()
            .context("srpgstudio: the data section is not decrypted yet")?;
        let located = locate_page_list(section.bytes(), section.cursor(), VERSION_GATED_TAG)
            .with_context(|| {
                format!(
                    "srpgstudio: {} carries no event page list the command container can address",
                    self.config.game_dir.join("data.dts").display()
                )
            })?;
        let page = located
            .list
            .pages
            .first()
            .cloned()
            .context("srpgstudio: the addressed page list holds no page")?;
        log::info!(
            "srpgstudio: event page list at {:#x} ({} page(s)), page 0 at {:#x} carries {} \
             command(s), event name {:?}",
            located.offset,
            located.list.pages.len(),
            page.offset,
            page.commands.len(),
            located.list.event_name
        );
        let machine = Machine::new_page(page)?;
        self.page_offset = Some(located.offset);
        self.page_list = Some(located.list);
        self.events = Some(machine);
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
                if self.events.is_none() {
                    return self.locate_events();
                }
                Ok(())
            }
        }
    }

    fn ready(&self) -> bool {
        matches!(self.boot, Boot::Loaded(_)) && self.data.is_some() && self.events.is_some()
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

    /// The frame boundary after boot, then one event frame per boundary.
    ///
    /// The boundary comes first and the frame runs when the clock reaches it, so
    /// the host always gets its frame back. A session whose event list ended, or
    /// that reached a command `game.exe` implements alone, waits for the player.
    fn present(&mut self, host: &mut dyn HostServices) -> Result<VmYield> {
        if self.event_idle {
            return Ok(VmYield::WaitForInput);
        }
        let now = host.now_ms();
        match self.frame_due {
            None => {
                let due = now.saturating_add(FRAME_MS);
                self.frame_due = Some(due);
                Ok(VmYield::WaitUntil(due))
            }
            Some(due) if now < due => Ok(VmYield::WaitUntil(due)),
            Some(_) => {
                self.frame_due = None;
                self.event_frame()?;
                if self.event_idle {
                    return Ok(VmYield::WaitForInput);
                }
                let due = now.saturating_add(FRAME_MS);
                self.frame_due = Some(due);
                Ok(VmYield::WaitUntil(due))
            }
        }
    }

    /// Run one enter or move call of the addressed page.
    ///
    /// The session publishes the running record as the top scene record and as
    /// `root.getEventCommandObject()`, exactly the two reads the native handlers
    /// make (`+0x56FC4` and the wrapper table). The cycle answers model the
    /// class's boundary: a command enters and ends; a class body that needs a
    /// renderer or a message view is not executed, so the port answers the
    /// boundary and charges the frame, it does not invent a message pace.
    fn event_frame(&mut self) -> Result<()> {
        let Some(machine) = self.events.as_mut() else {
            self.event_idle = true;
            return Ok(());
        };
        let Some(record) = machine.current().cloned() else {
            self.finish_event();
            return Ok(());
        };
        {
            let mut session = self.session.borrow_mut();
            match session.scenes.last_mut() {
                Some(scene) if scene.scene_type == EVENT_SCENE => {
                    scene.command_type = Some(record.type_id as i32);
                }
                _ => session.scenes.push(Scene {
                    scene_type: EVENT_SCENE,
                    command_type: Some(record.type_id as i32),
                }),
            }
            session.command = Some(CommandObject::from_record(&record));
        }
        let phase = machine.phase();
        let answer = match phase {
            Phase::Enter => Answer::Enter(true),
            Phase::Move => Answer::Move(MOVE_END),
            Phase::Done => return Ok(()),
        };
        let frame = machine.frame(answer)?;
        log::debug!(
            "srpgstudio: event frame {frame:?} ({}/{})",
            machine.frames(),
            machine.commands().len()
        );
        if machine.finished() {
            self.finish_event();
        }
        Ok(())
    }

    /// Retire the running command from the session and report why the list ended.
    fn finish_event(&mut self) {
        if let Some(halted) = self.events.as_ref().and_then(|machine| machine.halted()) {
            log::error!(
                "srpgstudio: the event stops on the {} command at record {}: the store ships no \
                 class for it, so `game.exe` implements it alone and the port has no body to run",
                halted.class.class,
                halted.index
            );
        } else {
            log::info!("srpgstudio: the addressed event page reached its end");
        }
        let mut session = self.session.borrow_mut();
        if session
            .scenes
            .last()
            .is_some_and(|scene| scene.scene_type == EVENT_SCENE)
        {
            session.scenes.pop();
        }
        session.command = None;
        self.event_idle = true;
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
        let first = self
            .events
            .as_ref()
            .and_then(|machine| machine.commands().first());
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
            "event_page": self.page_offset,
            "event_name": self.page_list.as_ref().map(|list| list.event_name.clone()),
            "event_class": first.map(|record| record.class.class),
            "event_text": first.map(|record| {
                record
                    .texts()
                    .first()
                    .map(|text| text.trim_end_matches('\0').to_string())
                    .unwrap_or_default()
            }),
            "event_commands": self.events.as_ref().map_or(0, |machine| machine.commands().len()),
            "event_frames": self.events.as_ref().map_or(0, Machine::frames),
            "event_idle": self.event_idle,
            "frame_due": self.frame_due,
        });
        serde_json::to_vec(&value).unwrap_or_default()
    }
}

/// Answers `root.*` calls of the game's scripts.
///
/// Every `Handled` row answers here from the state its `Dependency` names, and
/// the answer holds the class the type library declares.
/// `root.getEventCommandObject` answers an object rather than a value, so it is
/// built by [`RootSurface::event_command`] through
/// [`RootDispatch::call_root_object`]. The 59 `Open` rows reach no arm:
/// [`host_api::call_root`] refuses them by name before this method runs, because
/// their handler steps leave the port (a renderer, a scene driver, an object
/// graph, a handle table, an input code space) and answering them would mean
/// inventing the value.
struct RootSurface {
    session: Rc<RefCell<Session>>,
}

impl RootSurface {
    /// `root.getEventCommandObject()`: the wrapper of the running command.
    ///
    /// The handler at `0x427900` answers null unless the top scene record is the
    /// event scene (`0x0A`); inside one it reads the current command object's
    /// type at `+0xC` and answers the wrapper table entry at `0x470DB0`. The
    /// port answers the same null outside a running command, and builds the
    /// wrapper for a record whose interface it read; a type whose wrapper was
    /// not read fails by name instead of answering an empty object.
    fn event_command(&self, ctx: &mut ScriptContext) -> Result<JsValue> {
        let session = self.session.borrow();
        if !session.in_event_scene() {
            return Ok(JsValue::null());
        }
        let Some(command) = session.command.as_ref() else {
            return Ok(JsValue::null());
        };
        crate::script_js::event_command_object(command, ctx)
    }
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
        let mut answer = move |row: &'static RootMember, args: &[Variant]| -> Result<Variant> {
            session.borrow_mut().answer(row, args)
        };
        Ok(value_of(host_api::call_root(
            member,
            &arguments,
            &mut answer,
        )?)?)
    }

    /// `root.getEventCommandObject` is the one member whose result is an object.
    fn call_root_object(
        &mut self,
        _host: &mut dyn HostServices,
        member: &str,
        _args: &[JsValue],
        ctx: &mut ScriptContext,
    ) -> Option<Result<JsValue>> {
        if member == "getEventCommandObject" {
            Some(self.event_command(ctx))
        } else {
            None
        }
    }
}

/// One `long` argument of a call.
///
/// The engine's IDispatch converts a script number to a `long` by truncation, so
/// a fractional argument loses its fraction rather than being refused.
fn long_arg(args: &[Variant], index: usize, member: &str) -> Result<i32> {
    match args.get(index) {
        Some(Variant::Number(number)) => Ok(number.trunc() as i32),
        other => bail!(
            "srpgstudio: root.{member} takes a long at argument {}, got {other:?}",
            index + 1
        ),
    }
}

/// One `VARIANT_BOOL` argument of a call.
///
/// The handlers compare the argument with `-1`, the VARIANT_BOOL truth value, so
/// a script number is true only when it is exactly `-1`; that comparison is the
/// evidence for this conversion and is not a convenience default.
fn flag_arg(args: &[Variant], index: usize, member: &str) -> Result<bool> {
    match args.get(index) {
        Some(Variant::Boolean(flag)) => Ok(*flag),
        Some(Variant::Number(number)) => Ok(*number == -1.0),
        other => bail!(
            "srpgstudio: root.{member} takes a boolean at argument {}, got {other:?}",
            index + 1
        ),
    }
}

impl Session {
    /// Answer one `Handled` member from this session's state.
    ///
    /// Every arm mirrors one handler body: the same field, the same gate and the
    /// same class. An arm that would need state this session does not carry is
    /// not written here — the row is `Open` instead.
    fn answer(&mut self, row: &RootMember, args: &[Variant]) -> Result<Variant> {
        let member = row.name;
        let number = |value: i32| Ok(Variant::Number(f64::from(value)));
        let flag = |value: bool| Ok(Variant::Boolean(value));
        match member {
            // `[0x503108]` / `[0x503110]`: the game area the host presents.
            "getGameAreaWidth" => number(self.screen[0] as i32),
            "getGameAreaHeight" => number(self.screen[1] as i32),
            // `[0x510550]` vtable `+0x20`: the input device's pointer.
            "getMouseX" => number(self.pointer[0]),
            "getMouseY" => number(self.pointer[1]),
            // `0x426F40`: the C `rand()` step over `[0x503118]`.
            "getRandomNumber" => number(self.random()),
            // `0x426F20`: the immediate `0x524`.
            "getScriptVersion" => number(0x524),
            // `[0x503270]+offset`: the project record.
            "getLargeFaceWidth" => number(self.project.large_face[0]),
            "getLargeFaceHeight" => number(self.project.large_face[1]),
            "isLargeFaceUse" => flag(self.project.large_face_use),
            "isMessageBlackOutEnabled" => flag(self.project.message_blackout),
            "isMessageWindowFixed" => flag(self.project.message_window_fixed),
            "getCharChipWidth" => number(self.project.char_chip[0]),
            "getCharChipHeight" => number(self.project.char_chip[1]),
            "getIconWidth" => number(self.project.icon[0]),
            "getIconHeight" => number(self.project.icon[1]),
            "getMapChipWidth" => number(self.project.map_chip[0]),
            "getMapChipHeight" => number(self.project.map_chip[1]),
            // `[0x5102CC]` / `[0x5102C8]`: the viewport origin.
            "getViewportX" => number(self.viewport[0]),
            "getViewportY" => number(self.viewport[1]),
            "setViewportPos" => {
                self.viewport = [
                    long_arg(args, 0, member)?,
                    long_arg(args, 1, member)?,
                ];
                Ok(Variant::Undefined)
            }
            // `0x426FB0`: 0 from the screen-mode state, else 1/2 from the
            // full-screen flag.
            "getAppScreenMode" => number(if self.screen_state != 0 {
                0
            } else if self.full_screen {
                1
            } else {
                2
            }),
            // `[0x502FB4]+0x4F1D8`: the high-performance flag.
            "isHighPerfMode" => flag(self.high_perf),
            // `0x425D10`: the `game.ini` test-play integer.
            "isTestPlay" => flag(self.test_play),
            // `0x425DA0`: FALSE from the null pointer, else `[ptr+8]`.
            "isAbsoluteHit" => flag(self.absolute_hit.unwrap_or(false)),
            // `0x425D60`: FALSE without the console, else the project flag.
            "isOpeningEventSkip" => {
                flag(self.console && self.project.opening_event_skip)
            }
            // `0x427AB0`: the console gate, then the text.
            "log" => {
                if self.console {
                    log::info!(
                        "srpgstudio: {}",
                        match args.first() {
                            Some(Variant::Text(text)) => text.as_str(),
                            _ => "",
                        }
                    );
                }
                Ok(Variant::Undefined)
            }
            // `[0x502FB4]+type*4+0x57208`: seven bounded slots.
            "isSystemSettings" => {
                let slot = long_arg(args, 0, member)?;
                let Some(value) = usize::try_from(slot)
                    .ok()
                    .and_then(|slot| self.settings.get(slot))
                else {
                    bail!(
                        "srpgstudio: root.{member} takes a settings slot 0..=6, got {slot}; \
                         the native handler bounds the index and leaves the answer unwritten"
                    );
                };
                flag(*value)
            }
            // `[0x502FB4]+lIndex*4+0x5715C`: unbounded in the native writer.
            "setSelfSwitch" => {
                let slot = long_arg(args, 0, member)?;
                let value = flag_arg(args, 1, member)?;
                self.self_switches.insert(slot as u32, value);
                Ok(Variant::Undefined)
            }
            // `0x426170`: FALSE unless an event command runs.
            "isEventSkipMode" => flag(self.in_event_scene() && self.skip_mode),
            // `0x426150`: the write itself is ungated.
            "setEventSkipMode" => {
                self.skip_mode = flag_arg(args, 0, member)?;
                Ok(Variant::Undefined)
            }
            // `0x427A80`: the write is gated on a running event command.
            "setEventExitCode" => {
                let code = long_arg(args, 0, member)?;
                if self.in_event_scene() {
                    self.exit_code = code;
                }
                Ok(Variant::Undefined)
            }
            // `[0x502FB4]+0x4F20C`: the last exit code.
            "getEventExitCode" => number(self.exit_code),
            // `0x4279E0`: -1 when no command runs on the top record.
            "getEventCommandType" => number(
                self.top()
                    .and_then(|scene| scene.command_type)
                    .unwrap_or(-1),
            ),
            // `0x425E70`: the top record's scene type against `0x0A`.
            "isEventSceneActived" => flag(self.in_event_scene()),
            // `0x425F20` / `0x425F50`: the top and the base record.
            "getCurrentScene" => number(self.current_scene()),
            "getBaseScene" => number(self.scenes.first().map_or(0, |scene| scene.scene_type)),
            // `0x425EA0`: the stored slot count minus one.
            "getChainEventCount" => number(self.chain_slots.wrapping_sub(1)),
            // `0x426120`: the background state against `0x64`.
            "isEventBackgroundVisible" => flag(self.background == BACKGROUND_VISIBLE),
            other => bail!(
                "srpgstudio: root.{other} is a {:?} member and this port has no service \
                 behind it yet",
                row.dependency
            ),
        }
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
        let mut state = Session::new([640, 480]);
        state.pointer = pointer;
        Rc::new(RefCell::new(state))
    }

    #[test]
    fn root_surface_answers_the_established_members() -> Result<()> {
        let mut host = Host { clock: 0 };
        let session = session([17, 23]);
        let mut js = Js::new(&SRPG_STUDIO_JS)?;
        js.set_dispatch(Box::new(RootSurface {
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
        // `0x426F40` answers `(state >> 16) & 0x7FFF` from the LCG step, so the
        // first value of the default seed is a whole number in `[0, 32767]`.
        let first = scope.eval_code("root.getRandomNumber()")?;
        let first = first.as_number().expect("a number");
        assert!(
            (0.0..=32767.0).contains(&first) && first.fract() == 0.0,
            "the session stream answers the C rand() step, got {first}"
        );
        // The engine's own constant, and the project record's zeroed metrics.
        let version = scope.eval_code("root.getScriptVersion()")?;
        assert_eq!(version.as_number(), Some(1316.0));
        let chip = scope.eval_code("root.getCharChipWidth()")?;
        assert_eq!(chip.as_number(), Some(0.0));
        // A setter writes the session and its getter reads it back.
        scope.eval_code("root.setViewportPos(32, 48)")?;
        let viewport = scope.eval_code("root.getViewportX() + root.getViewportY()")?;
        assert_eq!(viewport.as_number(), Some(80.0));
        // The bounded settings table refuses a slot the native handler bounds.
        let refused = scope
            .eval_code("root.isSystemSettings(7)")
            .expect_err("the native comparison bounds the slot at 6");
        assert!(
            refused.to_string().contains("isSystemSettings"),
            "the refusal names the member: {refused}"
        );
        // An `Open` row still refuses by name even though its class is declared.
        let open = scope
            .eval_code("root.getCurrentSession()")
            .expect_err("an Open row answers nothing");
        assert!(
            open.to_string().contains("getCurrentSession"),
            "the refusal names the member: {open}"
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
