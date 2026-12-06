// Copyright (c) 2026 CrySirror contributors. MIT; see LICENSE.
//! The Pasture logic-port session and its host registration.
//!
//! Pasture is the private engine; this crate reads its format layer and
//! implements one title archive of it (the `Prison` / `cabi` build,
//! [`text::TITLE_PROFILE`]). The engine has no script carrier: the port is one
//! adapter over the recovered native logic, and this module is its composition
//! root. It owns the layers the other leaves built and runs them in the order
//! the native `WM_TIMER` handler reaches them (`docs/native-api/pasture.md`
//! §2.3). Everything below the boot identity is **title-archive scope**: the
//! RVA tables, the day/economy/trust rules, the save layout, the HUD line and
//! the audio schedule are the implemented archive's, not a claim about other
//! Pasture titles.
//!
//! - **text** — the executable digest selects its title archive
//!   ([`text::title_archive`]) and its UTF-16 pool is rebuilt from the user's
//!   own installation at boot; the table never leaves the process.
//! - **input** — [`crate::vm::Machine`] polls the host frame through
//!   [`crate::input::InputMap`]; a click ends a story wait.
//! - **rules** — one admitted tick runs one measured record pass
//!   (`crate::rules::RecordBlock::advance`); the day path and its guarded
//!   autosave stay behind [`PastureVm::begin_day`].
//! - **story** — the wait/resume seam and the menu hit rectangles.
//! - **render** — the `DAY   %d` HUD line through the shared text layout and the
//!   shared scene commands, one submitted frame per admitted tick.
//! - **audio** — the three native channel groups are the port's mixer channels;
//!   the session starts them silent.
//! - **save** — a versioned [`SaveBlob`] carries the `system.dat` blob plus the
//!   port section; the original-save entry admits `system.dat` bytes, and an
//!   original `save.dat` is stored byte-for-byte through
//!   [`save::import_original`](crate::save::import_original), which needs the
//!   client Save mount.
//!
//! What stays `Open` is named, never silent: the scene flow that supplies pool
//! segment ids (`dialogue-sequencing`), the examination flow, and the
//! per-record update at `0x29480` all fail with the behaviour name and its RVA.
//! The imported `save.dat` keeps every span the archive does not fix as the
//! named `Open` of [`crate::save::SLOT_SPANS`]. The day-advance trigger lives
//! inside the unrecovered flow, so this module exposes the measured day path
//! instead of inventing a timer or an input binding for it.

use crate::{
    audio::{self, Group},
    data::SystemTable,
    input::{self, SampledInput},
    render::{FormatArg, NativeDraw, PicTable, Scene, TextStyle, NATIVE_FACE},
    rules::{self, DayChange, GameState, OpenRecordHook, HUD_DAY_FORMAT},
    save::{self, SaveBlob},
    story::{Story, Style},
    text::{self, TextTable},
    vm::{Machine, Tick, TickHooks},
};
use anyhow::{ensure, Context, Result};
use crysirror_core::{
    path::{Mount, VfsPath},
    service::{buttons, HostServices, InputFrame},
    state::{ClientId, Color, Rect},
    vm::{VmAdapter, VmYield},
    Error,
};
use serde::Deserialize;
use std::sync::Arc;

/// Adapter factory name and `engine_id` (`docs/native-api/pasture.md`).
pub const ENGINE_ID: &str = "pasture";

/// Logical canvas: the native client extent (`input::CANVAS`, `RECT` at
/// `0x776f0`). The recovered layout is bound to it.
pub const CANVAS: [u32; 2] = [input::CANVAS[0] as u32, input::CANVAS[1] as u32];

/// The `wsprintfW` draw site of the HUD line (`0x24e33`).
const HUD_SITE: u32 = 0x24e33;

/// The HUD box.
///
/// The native window layout is the `fixed-width-wrapping` M row of
/// `docs/native-api/pasture.md` §4.3 and is not measured, so the box is a
/// declared port decision: the line is drawn at the native client origin, one
/// 24 px face height tall, across most of the client width. Nothing else about
/// the window layout is claimed here.
const HUD_BOX: Rect = Rect {
    x: 8,
    y: 8,
    width: 640,
    height: 32,
};
/// Face size of the HUD line, in pixels (same declared box).
const HUD_SIZE_PX: u16 = 24;
/// Straight-alpha white, the D2D brush the native text draw uses.
const HUD_COLOR: Color = Color([255, 255, 255, 255]);

/// Session configuration, as the launch plan writes it.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// Engine ABI profile (`text::PROFILE_ID`). The title archive is selected
    /// from the executable digest at boot, not by configuration.
    pub profile: String,
    /// The native executable inside the game folder (`game.exe`).
    pub executable: String,
    /// Logical canvas; the native client extent.
    pub canvas: [u32; 2],
}

impl Config {
    /// Refuses a configuration this port cannot run, before anything boots.
    ///
    /// The ABI profile fixes the format layer; the executable digest then picks
    /// the title archive, so an unknown digest is a boot refusal rather than a
    /// configuration option.
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.profile == text::PROFILE_ID,
            "Pasture profile `{}` is not `{}`: this port reads that ABI profile, and the \
             executable digest selects the title archive at boot",
            self.profile,
            text::PROFILE_ID
        );
        ensure!(
            !self.executable.is_empty()
                && !self.executable.contains(['/', '\\', ':'])
                && !self.executable.contains("..")
                && self.executable.to_ascii_lowercase().ends_with(".exe"),
            "Pasture executable `{}` is not a plain `.exe` file name inside the game folder",
            self.executable
        );
        ensure!(
            self.canvas == CANVAS,
            "Pasture canvas {:?} != the native client extent {CANVAS:?}: the recovered \
             layout is bound to it",
            self.canvas
        );
        Ok(())
    }
}

/// The stage slots one tick runs, over the rules state and the story seam.
#[derive(Debug)]
struct Stage {
    game: GameState<OpenRecordHook>,
    story: Story,
    sampled: SampledInput,
}

impl Stage {
    fn new(system: SystemTable) -> Self {
        Self {
            // The per-record update at `0x29480` is `Open`; a record that takes
            // the advance path fails by name instead of being passed through.
            game: GameState::new(system, OpenRecordHook),
            story: Story::new(story_style()),
            sampled: SampledInput::default(),
        }
    }

    /// Whether a page or a menu is waiting for the host's input edge.
    fn waiting(&self) -> bool {
        self.story.page().is_some() || self.story.menu().is_some()
    }

    /// Swap in a `system.dat` table, keeping the rest of the rules state.
    ///
    /// `GameState` only ever takes its table at construction, so the current
    /// port section is carried across; the bytes just produced cannot fail to
    /// parse, and any failure leaves the previous table live.
    fn replace_system(&mut self, system: SystemTable) -> Result<()> {
        let port = self.game.port_bytes();
        let mut game = GameState::new(system, OpenRecordHook);
        game.restore_port(&port)?;
        self.game = game;
        Ok(())
    }
}

impl TickHooks for Stage {
    fn poll_input(&mut self, input: &SampledInput) -> Result<()> {
        self.sampled = *input;
        // The native wait ends on the click the screen tests: a menu answer is
        // the `PtInRect` hit (`0x25bad`), a shown page is any left press. A
        // press outside the menu rectangles consumes nothing, and a press the
        // pointer never carried inside the canvas is not polled at all
        // (`input::InputMap` reports no edges there).
        let edge = input.pressed & buttons::MOUSE_LEFT != 0;
        let menu = self.story.menu().is_some();
        let answered = menu
            && self
                .story
                .menu()
                .is_some_and(|menu| menu.hit(input.pointer[0], input.pointer[1]).is_some());
        if edge && (answered || (!menu && self.story.page().is_some())) {
            self.story.resume(true);
        }
        Ok(())
    }

    /// One admitted tick runs one measured record pass (`rules`).
    fn advance_rules(&mut self, tick: &Tick) -> Result<()> {
        TickHooks::advance_rules(&mut self.game, tick)
    }

    /// The port section: the day counter, the pass count and the record block.
    fn snapshot(&self) -> Vec<u8> {
        self.game.port_bytes()
    }

    /// Restores the rules section. The presented page or menu is not part of
    /// it: a page's formatted values are call-site arguments that the snapshot
    /// does not carry, so a restored session presents nothing until the scene
    /// flow presents again. The input latch is dropped for the same reason a
    /// press is a host fact, not state.
    fn restore(&mut self, bytes: &[u8]) -> Result<()> {
        self.game.restore_port(bytes)?;
        self.story = Story::new(story_style());
        self.sampled = SampledInput::default();
        Ok(())
    }
}

/// The story presentation style: the native face at the HUD box.
fn story_style() -> Style {
    Style {
        font: NATIVE_FACE.to_owned(),
        size_px: HUD_SIZE_PX,
        bounds: HUD_BOX,
        color: HUD_COLOR,
    }
}

/// One booted session.
#[derive(Debug)]
struct Session {
    machine: Machine<Stage>,
    /// The pool rebuilt from the user's executable; ids are segment RVAs.
    text: TextTable,
    scene: Scene,
    /// Title archive the executable digest selected (`text::title_archive`).
    title: &'static str,
    /// SHA-256 of the executable this session booted from.
    digest: String,
    /// `pic\*.tad` literals the executable stores.
    pictures: usize,
}

/// The Pasture adapter.
#[derive(Debug)]
pub struct PastureVm {
    client: ClientId,
    config: Config,
    session: Option<Session>,
    /// Validated `system.dat` bytes an import staged before boot.
    pending_system: Option<SystemTable>,
    error: Option<String>,
}

impl PastureVm {
    /// A session that has not booted yet; nothing is read until the first
    /// admitted step, because a factory call has no host.
    pub fn new(client: ClientId, config: Config) -> Result<Self> {
        config.validate()?;
        Ok(Self {
            client,
            config,
            session: None,
            pending_system: None,
            error: None,
        })
    }

    /// Reads the installation through the client's asset mount and boots.
    ///
    /// Identity first: the executable digest selects the title archive whose
    /// pool, `pic\*.tad` table and RVAs this port implements, so a build
    /// outside [`text::TITLE_ARCHIVES`] fails by name before any of its bytes
    /// are read as a table. The session then speaks the selected archive's
    /// rules; nothing is run under another archive's offsets.
    fn boot(&mut self, host: &mut dyn HostServices) -> Result<()> {
        let executable = VfsPath::new(Mount::Asset, &self.config.executable)
            .with_context(|| format!("Pasture executable {:?}", self.config.executable))?;
        let image = host
            .read(self.client, &executable)
            .with_context(|| format!("read {}", self.config.executable))?;
        let digest = text::exe_sha256(&image);
        let title = text::title_archive(&digest)?;
        let table = text::scan_pool(&image).context("rebuild the text pool")?;
        let pics = PicTable::scan(&image).context("scan the pic\\*.tad table")?;
        let pictures = pics.entries().len();
        let system = match self.pending_system.take() {
            Some(staged) => staged,
            None => {
                let path = VfsPath::new(Mount::Asset, "system/system.dat")?;
                let blob = host.read(self.client, &path).context("read system/system.dat")?;
                SystemTable::parse(&blob)?
            }
        };
        // The session starts with the three native groups silent: the shared
        // mixer carries no voice until a trigger site plays one.
        for group in Group::ALL {
            audio::stop(host, self.client, group)?;
        }
        self.session = Some(Session {
            machine: Machine::new(Stage::new(system)),
            text: table,
            scene: Scene::new(self.client, pics),
            title,
            digest,
            pictures,
        });
        Ok(())
    }

    /// One native tick: input poll, rules, story, then the submitted frame.
    fn step_inner(
        &mut self,
        host: &mut dyn HostServices,
        input: InputFrame,
        budget: u32,
    ) -> Result<VmYield> {
        if self.session.is_none() {
            self.boot(host)?;
        }
        let session = self
            .session
            .as_mut()
            .expect("a session that just booted is present");
        let Session {
            machine, scene, ..
        } = session;
        let outcome = machine.step(host, input, budget)?;
        if outcome == VmYield::BudgetExhausted {
            return Ok(outcome);
        }
        // The host-facing half of the tick: the HUD line and the frame commit.
        draw_hud(machine.hooks(), scene, host)?;
        if machine.hooks().waiting() {
            return Ok(VmYield::WaitForInput);
        }
        Ok(outcome)
    }

    /// One native day advance (`0x27b17`) with the autosave the deadline at
    /// `0x27cfb` guards.
    ///
    /// The native caller of the day path is inside the per-screen flow the port
    /// does not have yet (`dialogue-sequencing` and `examination-flow` are
    /// `Open`), so there is no recovered trigger to wire it to. The measured day
    /// path is exposed here rather than behind an invented timer or input
    /// binding; the autosave slot it writes is the ordinary `SaveBlob`.
    pub fn begin_day(&mut self, host: &mut dyn HostServices) -> Result<DayChange> {
        if self.session.is_none() {
            self.boot(host)?;
        }
        let game = &mut self
            .session
            .as_mut()
            .expect("a session that just booted is present")
            .machine
            .hooks_mut()
            .game;
        let (change, _slot) = game.advance_day(host, self.client)?;
        Ok(change)
    }
}

/// The HUD line and the frame commit for one admitted tick.
///
/// The line is the native `DAY   %d` draw: formatted by the recorded
/// `wsprintfW` site semantics, laid out by the shared shaper and submitted with
/// the rest of the frame as one command batch.
fn draw_hud(stage: &Stage, scene: &mut Scene, host: &mut dyn HostServices) -> Result<()> {
    let day = i32::try_from(stage.game.day().day()).context("day counter")?;
    let style = TextStyle {
        bounds: HUD_BOX,
        size_px: HUD_SIZE_PX,
        color: HUD_COLOR,
    };
    scene.draw(
        host,
        &NativeDraw::Text {
            site: HUD_SITE,
            format: HUD_DAY_FORMAT,
            args: &[FormatArg::Int(day)],
            style: &style,
        },
    )?;
    scene.finish(host)
}

/// Wrap an adapter error for the host boundary, keeping the full cause chain.
fn host_error(error: anyhow::Error) -> Error {
    Error::Io(format!("{error:#}"))
}

impl VmAdapter for PastureVm {
    fn engine_id(&self) -> &'static str {
        ENGINE_ID
    }

    fn snapshot_schema(&self) -> u32 {
        save::snapshot_schema()
    }

    fn step(
        &mut self,
        host: &mut dyn HostServices,
        input: InputFrame,
        instruction_budget: u32,
    ) -> crysirror_core::Result<VmYield> {
        match self.step_inner(host, input, instruction_budget) {
            Ok(yielded) => Ok(yielded),
            Err(error) => {
                let message = format!("{error:#}");
                self.error = Some(message.clone());
                Err(Error::Io(message))
            }
        }
    }

    /// The `system.dat` blob plus the machine section: tick ordinal, day
    /// counter, pass count and the record block. Host-side resources (uploaded
    /// images, glyph caches, audio voices) are never part of it.
    fn snapshot(&self) -> crysirror_core::Result<Vec<u8>> {
        let Some(session) = &self.session else {
            return Err(Error::Unsupported(
                "Pasture snapshot before boot: the session holds no state yet",
            ));
        };
        let port = session.machine.snapshot().map_err(host_error)?;
        let blob = SaveBlob::new(session.machine.hooks().game.system().clone(), port);
        Ok(blob.snapshot())
    }

    /// Validates the whole blob before replacing anything: a foreign, truncated
    /// or malformed snapshot leaves the live session exactly as it was.
    fn restore(&mut self, bytes: &[u8]) -> crysirror_core::Result<()> {
        let blob = SaveBlob::restore(bytes).map_err(host_error)?;
        let Some(session) = &mut self.session else {
            return Err(Error::Unsupported(
                "Pasture snapshot restore before boot: there is no session to restore into",
            ));
        };
        session.machine.restore(&blob.port).map_err(host_error)?;
        session
            .machine
            .hooks_mut()
            .replace_system(blob.system)
            .map_err(host_error)?;
        Ok(())
    }

    fn export_original_save(&mut self) -> crysirror_core::Result<Vec<u8>> {
        match (&self.session, &self.pending_system) {
            (Some(session), _) => Ok(save::export_original_save(
                session.machine.hooks().game.system(),
            )),
            (None, Some(staged)) => Ok(save::export_original_save(staged)),
            (None, None) => Err(Error::Unsupported(
                "Pasture original save export before boot: system.dat is read from the \
                 installation at boot and no import is staged",
            )),
        }
    }

    /// `system.dat` bytes only. An original `save.dat` needs the client Save
    /// mount, so it goes through `save::import_original` with a host; this
    /// `VmAdapter` entry carries no host and refuses the 65,016-byte image by
    /// name instead of pretending to import it.
    fn import_original_save(&mut self, bytes: &[u8]) -> crysirror_core::Result<()> {
        let table = save::import_original_save(bytes).map_err(host_error)?;
        match &mut self.session {
            // The native read at `0x40f1b` would have been replaced before the
            // state block was used, so the staged table is what boots.
            Some(session) => session
                .machine
                .hooks_mut()
                .replace_system(table)
                .map_err(host_error),
            None => {
                self.pending_system = Some(table);
                Ok(())
            }
        }
    }

    fn original_save_import_is_transactional(&self) -> bool {
        // `import_original_save` parses the whole blob before the table is
        // swapped, so a rejected import changes neither the rules state nor a
        // queued host request.
        true
    }

    fn diagnostics(&self) -> Vec<u8> {
        let groups: Vec<u32> = Group::ALL.iter().map(|group| group.channel()).collect();
        let value = match &self.session {
            Some(session) => serde_json::json!({
                "engine": ENGINE_ID,
                "profile": text::PROFILE_ID,
                "title": session.title,
                "executable": self.config.executable,
                "digest": session.digest,
                "canvas": self.config.canvas,
                "booted": true,
                "tick": session.machine.ticks(),
                "day": session.machine.hooks().game.day().day(),
                "passes": session.machine.hooks().game.passes(),
                "records": rules::RECORD_COUNT,
                "pool_segments": session.text.len(),
                "pool_chars": session.text.total_chars(),
                "pictures": session.pictures,
                "story": if session.machine.hooks().story.page().is_some() {
                    "page"
                } else if session.machine.hooks().story.menu().is_some() {
                    "menu"
                } else {
                    "idle"
                },
                "audio_groups": groups,
                "audio_trigger_sites": audio::TRIGGERS.len(),
                "audio_open_sites": audio::open_sites().count(),
                "audio_files": audio::INSTALLED_WAVS,
                "error": self.error,
            }),
            None => serde_json::json!({
                "engine": ENGINE_ID,
                "profile": text::PROFILE_ID,
                "executable": self.config.executable,
                "canvas": self.config.canvas,
                "booted": false,
                "pending_import": self.pending_system.is_some(),
                "error": self.error,
            }),
        };
        serde_json::to_vec(&value).unwrap_or_default()
    }
}

/// Creates one [`PastureVm`] per client from a project's client spec.
///
/// Public so a host can build a session without going through a registry, and so
/// the factory path can be pinned by a test.
pub struct Factory;

impl crysirror_runtime::runtime::VmFactory for Factory {
    fn create(
        &self,
        client: ClientId,
        spec: &crysirror_runtime::model::ClientSpec,
    ) -> Result<Box<dyn VmAdapter>> {
        ensure!(
            spec.program.is_empty(),
            "Pasture executes its native logic; a data-VM program has nothing to run"
        );
        let config: Config = serde_json::from_value(spec.config.clone()).context("Pasture config")?;
        Ok(Box::new(PastureVm::new(client, config)?))
    }
}

/// Register the Pasture factory. Called once per process by the launch host.
pub fn register(registry: &mut crysirror_runtime::AdapterRegistry) -> Result<()> {
    registry.register(ENGINE_ID, Arc::new(Factory))?;
    Ok(())
}
