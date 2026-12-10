// SPDX-License-Identifier: MIT
//! The Bishop factory and its host registration (engine id `bishop`).
//!
//! The adapter is the composition root the 02.4 [`Machine`] was missing: it
//! validates the launch configuration, hands [`crysirror_core::vm::VmAdapter`]
//! calls to the machine, and registers the factory under `bishop` so
//! `crysirror-launch` can create a session from a project's client spec.
//!
//! ## What a session is
//!
//! Nothing is read at construction: [`Machine::new`] only builds the shared Lua
//! VM, binds the three host names (`LoadExScript`, `OutputData`, `InputData`)
//! and validates the configuration. The first admitted [`step`](BishopVm::step)
//! is the boot: `data/embed.bsa` is mounted through the shared
//! [`crysirror_resource::FormatRegistry`], `boot.lua` runs on the shared
//! [`crysirror_lua::Lua`] in [`DIALECT`], and `data/bsxx.dat` opens as the
//! `bishop-bsx-3.3` scenario container.
//!
//! ## What a session is not
//!
//! The retail boot does not reach gameplay, and this module says so instead of
//! pretending otherwise:
//!
//! - `boot.lua` requests six `LoadExScript` units whose bodies are in no shipped
//!   `data/` file, so the boot script stops there with the unit's name
//!   (`SATD-bishop-script-registry`).
//! - Every BSXScript record the machine decodes fails with its program counter
//!   and, for the two native-call forms, its target: the instruction effects are
//!   not recovered (`SATD-bishop-opcodes`, `SATD-bishop-native-calls`).
//! - `OutputData`/`InputData` have no recovered native stream contract
//!   (`SATD-bishop-save`), so the original save cannot be produced from a
//!   session. The **rewritten save — not a restoration** (design §02.10.10)
//!   is the adapter's own schema-1 session snapshot on the client Save mount;
//!   the title 读取 item and the two script bindings use that store.
//!
//! `snapshot`/`restore` refuse by name because the shared Lua VM exposes no
//! state serialisation (`SATD-bishop-snapshot`): a snapshot that cannot restore
//! the script state would be a save file that silently loses the game.
//!
//! ## The rewritten entry and title scene (02.10g/h)
//!
//! The four `0x37` engine-entry bodies hand off to [`crate::entry::SceneManager`]
//! (design §02.10.8): the `title` handoff shows the rewritten title menu
//! (`crate::title_scene` — rewritten title scene, not a restoration), 开始
//! enters the Game scene at `prologue`, and a VM stop in `Game` becomes a
//! visible `Blocked` diagnostic that keeps the session alive. The other three
//! handoffs are a named skip (`opening`) or a named `Open`
//! (`staffroll`/`map_main`).
//!
//! ## The rewritten game-scene execution (02.10.9)
//!
//! The Game scene runs under the runtime execution table
//! ([`Machine::begin_game_execution`], design §02.10.9.6): the operators the
//! flow meets (the `0x1B`/`0x1C` steps, the six comparison forms, the
//! arithmetic/logic family, `0x1A`/`0x3D`, `temp[0]` jumps) run their
//! recovered interpreter semantics, and unread compact commands stay recorded
//! no-ops; every executed definition records one note per site
//! (`SATD-bishop-game-execution`). **This is `rewritten game-scene execution —
//! not a restoration`**: the compact command effects and the retail scene
//! selection are still unrecovered, and operators outside the table still stop
//! the session with their names, which the `Blocked` state draws.

use crate::entry::{Scene, SceneManager};
use crate::save::{self, SavedScene, SessionSnapshot};
use crate::title_scene::{DIAGNOSTIC_VISUAL_ID, TitleEvent};
use crate::vm::{
    BOOT_ARCHIVE, CANVAS, FRAME_MS, Machine, PROFILE, SCRIPT_PACK, SaveHelper, SaveRequest,
    TEXT_FACE,
};
use anyhow::{Context, Result, anyhow, ensure};
use crysirror_core::{
    Error,
    service::{HostServices, InputFrame, SIMPLE_TEXT_LAYOUT, buttons},
    state::{ClientId, Color, Command, Rect, TextRun, Visual, VisualNode},
    vm::{VmAdapter, VmYield},
};
use crysirror_runtime::{AdapterRegistry, model::ClientSpec, runtime::VmFactory};
use std::sync::Arc;

/// Factory name and engine id, frozen by the domain proposal.
pub const ENGINE_ID: &str = "bishop";

/// Schema of the rewritten session save (design §02.10.10) and of the
/// `VmAdapter` snapshot identifier.
///
/// The two are distinct artefacts: `snapshot`/`restore` still refuse because
/// the shared Lua VM exposes no state serialisation (`SATD-bishop-snapshot`),
/// while the save face writes [`crate::save::SessionSnapshot`] through the
/// client Save mount (`SATD-bishop-save`). Both identify their payloads with
/// this schema so a future format cannot collide with schema 1.
pub use crate::save::SNAPSHOT_SCHEMA;

/// The launch configuration.
///
/// It is the machine's own [`crate::vm::Config`] and not a second copy: the
/// launch plan, the factory and the machine all read the same `archives` and
/// `canvas` fields, and there is one validator for them.
pub use crate::vm::Config;

/// One Bishop client.
pub struct BishopVm {
    /// The client this session's shared services are scoped to.
    client: ClientId,
    machine: Machine,
    /// The adapter-owned scene manager (design §02.10.8): entry-body handoffs,
    /// the title scene and the Game/Blocked states.
    scenes: SceneManager,
    /// The last failure, kept for [`diagnostics`](VmAdapter::diagnostics): the
    /// host boundary flattens the cause chain into one message.
    error: Option<String>,
}

impl BishopVm {
    /// A session that has not booted yet.
    ///
    /// The machine validates the configuration (canonical archive paths, the
    /// boot volume listed, canvas in range) before a session exists, so a
    /// misconfigured client fails here rather than on its first frame.
    pub fn new(client: ClientId, config: Config) -> Result<Self> {
        Ok(Self {
            client,
            machine: Machine::new(client, config).context("Bishop session")?,
            scenes: SceneManager::new(),
            error: None,
        })
    }

    pub fn machine(&self) -> &Machine {
        &self.machine
    }

    /// The scene manager's state, for evidence and diagnostics.
    pub fn scenes(&self) -> &SceneManager {
        &self.scenes
    }

    /// The last failure text, if the session failed.
    pub fn last_error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// Records a failure once and hands it to the host boundary.
    fn fail(&mut self, error: anyhow::Error) -> Error {
        let message = format!("{error:#}");
        self.error = Some(message.clone());
        Error::Io(message)
    }

    /// Saves the live Game session as one rewritten save slot (design
    /// §02.10.10).
    ///
    /// **rewritten save — not a restoration.** The write goes through
    /// `boot.lua`'s own `StoreCommonData` helper (the script's readable call
    /// surface), whose `OutputData` binding records the request; the adapter
    /// builds the schema-1 session snapshot and commits it with the shared
    /// atomic storage write. Only the Game scene is savable: Boot/Title/Blocked
    /// carry no game progress and fail by name.
    pub fn save_session(&mut self, host: &mut dyn HostServices, slot: u32) -> anyhow::Result<()> {
        ensure!(
            matches!(self.scenes.scene(), Scene::Game),
            "Bishop rewritten save is taken in the Game scene only, not {:?}; the title scene \
             carries no game progress (SATD-bishop-save)",
            self.scenes.scene()
        );
        let request = self
            .machine
            .call_save_helper(host, SaveHelper::StoreCommon, slot)?;
        ensure!(
            request == SaveRequest::Output { slot },
            "Bishop StoreCommonData recorded {request:?}, not the OutputData request for slot \
             {slot} (SATD-bishop-save)"
        );
        let snapshot = SessionSnapshot::from_machine(
            &self.machine,
            SavedScene::Game,
            self.scenes.menu().cursor(),
            host.now_ms(),
        )?;
        save::write_session(host, self.client, slot, &snapshot)
    }

    /// Loads one rewritten save slot into the live session (design §02.10.10).
    ///
    /// The read validates the whole envelope before the machine or the scene
    /// changes; a corrupt or absent slot fails by name and leaves the session
    /// untouched. The script's own `RestoreCommonData` helper is the call
    /// surface, the same one the save path uses.
    pub fn load_session(&mut self, host: &mut dyn HostServices, slot: u32) -> anyhow::Result<()> {
        let request = self
            .machine
            .call_save_helper(host, SaveHelper::RestoreCommon, slot)?;
        ensure!(
            request == SaveRequest::Input { slot },
            "Bishop RestoreCommonData recorded {request:?}, not the InputData request for slot \
             {slot} (SATD-bishop-save)"
        );
        let snapshot = save::read_session(host, self.client, slot)?.with_context(|| {
            format!(
                "Bishop rewritten save slot no{slot:03} holds no save; nothing to load \
                 (SATD-bishop-save)"
            )
        })?;
        self.scenes.load_session(&mut self.machine, &snapshot)
    }

    /// Applies the save requests the script bindings recorded during one
    /// machine step. A request recorded before the session booted surfaces on
    /// the first post-boot tick and is refused there by name (no session
    /// state exists to save), never dropped silently.
    fn apply_save_requests(&mut self, host: &mut dyn HostServices) -> anyhow::Result<()> {
        while let Some(request) = self.machine.take_save_request() {
            match request {
                SaveRequest::Output { slot } => self.save_session(host, slot)?,
                SaveRequest::Input { slot } => self.load_session(host, slot)?,
            }
        }
        Ok(())
    }

    /// One machine tick: entry-body handoffs reach the scene manager; a VM
    /// stop in the `Game` scene becomes a visible `Blocked` state instead of
    /// killing the session (design §02.10.8.2). `Boot` keeps the fail-by-name
    /// chain unchanged.
    fn tick_machine(
        &mut self,
        host: &mut dyn HostServices,
        input: InputFrame,
        instruction_budget: u32,
        game: bool,
    ) -> crysirror_core::Result<VmYield> {
        match self.machine.step(host, input, instruction_budget) {
            Ok(yielded) => {
                if let Err(error) = self.apply_save_requests(host) {
                    return Err(self.fail(error));
                }
                if let Some(handoff) = self.machine.take_entry_handoff() {
                    if let Err(error) = self.scenes.on_handoff(&mut self.machine, handoff) {
                        return Err(self.fail(error));
                    }
                }
                Ok(yielded)
            }
            Err(error) => {
                if !game {
                    return Err(self.fail(error));
                }
                let message = format!("{error:#}");
                if let Err(note) = self.scenes.note_game_stop(message) {
                    return Err(self.fail(note));
                }
                self.draw_blocked(host)?;
                Ok(VmYield::WaitUntil(host.now_ms() + FRAME_MS))
            }
        }
    }

    /// One `Title` tick: the rewritten menu eats the input (the machine stays
    /// suspended). 开始 enters the Game scene at `prologue` and removes the
    /// title layers.
    fn tick_title(
        &mut self,
        host: &mut dyn HostServices,
        input: InputFrame,
    ) -> crysirror_core::Result<VmYield> {
        let event = match self.scenes.menu_mut().tick(self.client, input, host) {
            Ok(event) => event,
            Err(error) => return Err(self.fail(error)),
        };
        if event == TitleEvent::Start {
            if let Err(error) = self.scenes.start_game(&mut self.machine) {
                return Err(self.fail(error));
            }
            if let Err(error) = self.scenes.menu_mut().hide(self.client, host) {
                return Err(self.fail(error));
            }
        }
        if event == TitleEvent::Load {
            // The menu listed the slot on the previous confirm; the adapter
            // loads it through the script helper and the rewritten store. A
            // corrupt/absent slot stays a visible Title diagnostic and the
            // session lives (design §02.10.10.3).
            let slot = self.scenes.menu_mut().take_pending_load();
            let result = match slot {
                Some(slot) => self.load_session(host, slot),
                None => Err(anyhow!(
                    "Bishop title 读取 reported a load without a listed slot (SATD-bishop-save)"
                )),
            };
            match result {
                Ok(()) => {
                    if let Err(error) = self.scenes.menu_mut().hide(self.client, host) {
                        return Err(self.fail(error));
                    }
                }
                Err(error) => self
                    .scenes
                    .menu_mut()
                    .set_diagnostic(format!("读取: {error:#}")),
            }
        }
        Ok(VmYield::WaitUntil(host.now_ms() + FRAME_MS))
    }

    /// One `Blocked` tick: confirming starts the declared game text
    /// (`SATD-bishop-game-scene`), anything else is a frame wait and the
    /// session stays alive.
    fn tick_blocked(
        &mut self,
        host: &mut dyn HostServices,
        input: InputFrame,
        instruction_budget: u32,
    ) -> crysirror_core::Result<VmYield> {
        if input.buttons_pressed & buttons::ENTER == 0 || self.machine.text_started() {
            return Ok(VmYield::WaitUntil(host.now_ms() + FRAME_MS));
        }
        if let Err(error) = self.scenes.begin_game_text(&mut self.machine) {
            return Err(self.fail(error));
        }
        // The same tick displays the first line: the machine executes the
        // program's first `0x1d` with an empty frame so the confirm that opened
        // the text does not immediately dismiss the line it produced.
        self.tick_machine(host, InputFrame::default(), instruction_budget, true)
    }

    /// Draws the `Blocked` message through the shared text surface.
    fn draw_blocked(&mut self, host: &mut dyn HostServices) -> crysirror_core::Result<()> {
        let Scene::Blocked { message } = self.scenes.scene() else {
            return Ok(());
        };
        let text = message.clone();
        let command = Command::PutVisual {
            id: DIAGNOSTIC_VISUAL_ID,
            node: VisualNode {
                z: 0x3000,
                visual: Visual::Text(TextRun {
                    text,
                    font: TEXT_FACE.to_owned(),
                    size_px: 24,
                    bounds: Rect {
                        x: 64,
                        y: 640,
                        width: 896,
                        height: 60,
                    },
                    color: Color([0xFF, 0x80, 0x60, 0xFF]),
                    layout_profile: SIMPLE_TEXT_LAYOUT.to_owned(),
                }),
            },
        };
        if let Err(error) = host.submit(self.client, &[command]) {
            return Err(self.fail(anyhow!("Bishop Blocked diagnostic draw: {error}")));
        }
        Ok(())
    }
}

impl VmAdapter for BishopVm {
    fn engine_id(&self) -> &'static str {
        ENGINE_ID
    }

    fn snapshot_schema(&self) -> u32 {
        SNAPSHOT_SCHEMA
    }

    /// The boot script seeds helpers and requests six `LoadExScript` units
    /// before its first stop; the 1024-instruction default would stretch that
    /// over minutes at one step per frame. The host clamps this to 100_000.
    fn instruction_budget(&self) -> u32 {
        100_000
    }

    /// One owner tick: the scene decides who consumes it (design §02.10.8.2).
    ///
    /// In the `Title` scene the rewritten menu eats the input and the machine
    /// stays suspended; in `Game` the machine gets every input; while
    /// `Blocked`, the tick is a frame wait and the session stays alive.
    fn step(
        &mut self,
        host: &mut dyn HostServices,
        input: InputFrame,
        instruction_budget: u32,
    ) -> crysirror_core::Result<VmYield> {
        match self.scenes.scene() {
            Scene::Title => self.tick_title(host, input),
            Scene::Blocked { .. } => self.tick_blocked(host, input, instruction_budget),
            Scene::Boot | Scene::Game => {
                let game = matches!(self.scenes.scene(), Scene::Game);
                self.tick_machine(host, input, instruction_budget, game)
            }
        }
    }

    /// Refused by name: the shared Lua VM has no state serialisation, so a
    /// snapshot could not restore the script state it claims to carry.
    fn snapshot(&self) -> crysirror_core::Result<Vec<u8>> {
        Err(Error::Unsupported(
            "Bishop snapshot: the shared Lua VM exposes no state serialisation, so a \
             snapshot could not restore the script state (SATD-bishop-snapshot)",
        ))
    }

    fn restore(&mut self, _bytes: &[u8]) -> crysirror_core::Result<()> {
        Err(Error::Unsupported(
            "Bishop restore: the shared Lua VM exposes no state serialisation \
             (SATD-bishop-snapshot)",
        ))
    }

    /// The **original** native container is still unrecovered: its body layout
    /// is not established (`SATD-bishop-save-body`), so nothing is exported
    /// rather than writing a guessed container into the user's Save mount. The
    /// rewritten session save (design §02.10.10) is the adapter's own format
    /// and is not offered as the original file.
    fn export_original_save(&mut self) -> crysirror_core::Result<Vec<u8>> {
        Err(Error::Unsupported(
            "Bishop original save export: the native container's field layout is not recovered \
             (SATD-bishop-save-body); the rewritten session save is a different format",
        ))
    }

    fn import_original_save(&mut self, _bytes: &[u8]) -> crysirror_core::Result<()> {
        Err(Error::Unsupported(
            "Bishop original save import: the native container's field layout is not recovered \
             (SATD-bishop-save-body); the rewritten session save is a different format",
        ))
    }

    fn diagnostics(&self) -> Vec<u8> {
        let machine = &self.machine;
        let scenes = &self.scenes;
        let value = serde_json::json!({
            "engine": ENGINE_ID,
            "profile": PROFILE,
            "canvas": CANVAS,
            "dialect": format!("{:?}", machine.dialect()),
            "boot_volume": BOOT_ARCHIVE,
            "script_pack": SCRIPT_PACK,
            "archives": machine.config().archives.len(),
            "boot_chain": machine.boot_chain(),
            "pc": machine.pc(),
            "halted": machine.halted(),
            "script_end": machine
                .script_end()
                .map(|end| serde_json::json!({ "label": end.label, "pc": end.pc })),
            "suspended": machine.suspended(),
            "scene": match scenes.scene() {
                crate::entry::Scene::Boot => "boot",
                crate::entry::Scene::Title => "title",
                crate::entry::Scene::Game => "game",
                crate::entry::Scene::Blocked { .. } => "blocked",
            },
            "scene_handoffs": scenes.handoffs().len(),
            "scene_diagnostics": scenes.diagnostics(),
            // The delivery's title face, named with the body it was measured
            // from: the retail `title` body carries no player surface, so the
            // mode is the rewritten fallback (`SATD-bishop-title-scene`).
            "title_menu": scenes.title_body().map(|body| serde_json::json!({
                "mode": "rewritten-fallback",
                "label": body.label,
                "entry": body.entry,
                "end": body.end,
                "instructions": body.instructions,
                "options": body.options,
                "messages": body.messages,
            })),
            "text_started": machine.text_started(),
            "game_execution": machine.game_execution(),
            "game_execution_notes": machine.execution_notes(),
            "message": machine.message().map(|line| serde_json::json!({
                "index": line.index,
                "key": line.translation_key(),
                "variant": line.variant,
                "speaker": line.character,
                "speaker_name": line.character_name,
                "pc": line.pc,
                "waiting": machine.message_wait(),
            })),
            "title_menu_cursor": scenes.menu().cursor(),
            "title_menu_diagnostic": scenes.menu().diagnostic(),
            "title_menu_assets": scenes.menu().asset_diagnostics(),
            "error": self.error,
        });
        serde_json::to_vec(&value).unwrap_or_default()
    }
}

/// Creates one [`BishopVm`] per client from a project's client spec.
pub struct Factory;

impl VmFactory for Factory {
    fn create(&self, client: ClientId, spec: &ClientSpec) -> Result<Box<dyn VmAdapter>> {
        ensure!(
            spec.program.is_empty(),
            "Bishop executes its native BSXScript flow; a data-VM program has nothing to run"
        );
        let config: Config = serde_json::from_value(spec.config.clone()).context("Bishop config")?;
        Ok(Box::new(BishopVm::new(client, config)?))
    }
}

/// Registers the Bishop factory. Called once per process by the launch host.
pub fn register(registry: &mut AdapterRegistry) -> Result<()> {
    registry.register(ENGINE_ID, Arc::new(Factory))?;
    Ok(())
}
