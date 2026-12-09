// SPDX-License-Identifier: MIT
//! The engine entry: the `0x37` entry-body handoff and the scene manager
//! (design §02.10.8, 02.10g).
//!
//! ## What is declared, not observed
//!
//! `0x37`'s engine effect is not in the readable image (design §02.10.7): the
//! command table and the name registry behind it are unreadable, so nothing
//! here is an observed engine behaviour. Four of the 26 `0x37` sites end an
//! **engine-entry body** — `title`@0xf47, `opening`@0x118f,
//! `staffroll`@0x2555, `map_main`@0x514a — and those four hand off to this
//! adapter-owned scene manager under a declared mapping
//! (`SATD-bishop-entry-rewrite`). The other 22 sites stage expression strings
//! inside `eyecatch_*` blocks and keep their named refusal in the VM
//! (`SATD-bishop-bsx-semantics`).
//!
//! The handoff key is the **current label name**, the same label-name seam
//! [`Machine::enter`] uses for engine entries; the staged name operand is
//! copied into the record as evidence but does not drive the transition.
//!
//! | Entry body | Site shape | Scene-manager action |
//! |---|---|---|
//! | `title` | last instruction of the body | machine suspended at the site → [`Scene::Title`] |
//! | `opening` | followed by `0x03 goto prologue(17)` | named skip, [`Machine::advance_past_handoff`], the machine continues |
//! | `staffroll` | last instruction of the body | named `Open` (the staff-roll scene is not in the minimal rewrite); the machine stays suspended |
//! | `map_main` | followed by an 18-byte operator and a branch | named `Open`; the machine stays suspended |
//!
//! ## Scene state machine
//!
//! `Boot` → (a `title` handoff) `Title` → (confirming 开始) `Game` → (a VM
//! stop) `Blocked { message }`. `Blocked` keeps the session alive and records
//! the stop for the adapter to draw through the shared text surface; it never
//! kills the session and never returns nothing. The scene manager is an engine
//! entry controller, not a script-side unit: it adds no `LoadExScript`
//! registry entry and changes neither `boot_chain` nor `units()`.

use crate::save::{SNAPSHOT_SCHEMA, SavedScene, SessionSnapshot};
use crate::title_scene::TitleMenu;
use crate::vm::Machine;
use anyhow::{Result, ensure};

/// The four engine-entry bodies `0x37` may hand off, by current label name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryKind {
    Title,
    Opening,
    Staffroll,
    MapMain,
}

impl EntryKind {
    /// The entry kind a current label name belongs to, if any.
    pub fn from_label(label: &str) -> Option<Self> {
        match label {
            "title" => Some(Self::Title),
            "opening" => Some(Self::Opening),
            "staffroll" => Some(Self::Staffroll),
            "map_main" => Some(Self::MapMain),
            _ => None,
        }
    }
}

/// One recorded entry-body handoff.
///
/// `pc` is the `0x37` site the machine suspended at; `name_id`/`name` are the
/// staged operand copied verbatim (evidence, not the entry key).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EntryHandoff {
    pub label: String,
    pub kind: EntryKind,
    pub name_id: u32,
    pub name: String,
    pub pc: usize,
}

/// The scene manager's state (design §02.10.8.2).
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub enum Scene {
    #[default]
    Boot,
    Title,
    Game,
    /// A VM stop in the Game scene: the message is drawn through the shared
    /// text surface and kept for diagnostics; the session stays alive.
    Blocked { message: String },
}

/// The adapter-owned scene manager.
#[derive(Debug, Default)]
pub struct SceneManager {
    scene: Scene,
    /// The rewritten title menu (design §02.10.8.2): the `Title` scene's UI.
    menu: TitleMenu,
    handoffs: Vec<EntryHandoff>,
    diagnostics: Vec<String>,
}

impl SceneManager {
    pub fn new() -> Self {
        Self::default()
    }

    /// Applies one entry-body handoff to the machine and the scene state.
    ///
    /// `title` moves the scene to [`Scene::Title`] and leaves the machine
    /// suspended (`take_entry_handoff` only consumed the record). `opening`
    /// records the named skip and resumes the machine past the one-byte site.
    /// `staffroll`/`map_main` record the named `Open` and leave the machine
    /// suspended: those scenes are not in the minimal rewrite, and resuming
    /// would fall into an unrelated label body.
    pub fn on_handoff(&mut self, machine: &mut Machine, handoff: EntryHandoff) -> Result<()> {
        match handoff.kind {
            EntryKind::Title => {
                self.scene = Scene::Title;
            }
            EntryKind::Opening => {
                self.diagnostics.push(format!(
                    "entry handoff `opening`@0x{:x}: named skip, the machine resumes after the \
                     site (SATD-bishop-entry-rewrite)",
                    handoff.pc
                ));
                machine.advance_past_handoff()?;
            }
            EntryKind::Staffroll | EntryKind::MapMain => {
                let label = handoff.label.clone();
                self.diagnostics.push(format!(
                    "entry handoff `{label}`@0x{:x}: the {label} scene stays Open in the minimal \
                     rewrite; the machine stays suspended at the site \
                     (SATD-bishop-entry-rewrite)",
                    handoff.pc
                ));
            }
        }
        self.handoffs.push(handoff);
        Ok(())
    }

    /// Confirms 开始 on the title menu: enters the Game scene at `prologue`
    /// and turns on the Game-scene execution policy (design §02.10.9).
    ///
    /// The start label is the label-name seam: `opening` ends in
    /// `0x03 goto prologue(17)`, and `prologue` runs implemented operations up
    /// to `0x03 goto main(18)`, so `prologue` is the minimal game entry
    /// (`SATD-bishop-entry-rewrite`). From there the operators of the game
    /// flow run their recovered runtime semantics
    /// (`SATD-bishop-game-execution`) — the execution layer is a rewrite, not
    /// a restoration.
    pub fn start_game(&mut self, machine: &mut Machine) -> Result<()> {
        ensure!(
            matches!(self.scene, Scene::Title),
            "Bishop scene manager cannot start the game from {:?}; the start item belongs to the \
             Title scene (SATD-bishop-entry-rewrite)",
            self.scene
        );
        machine.enter("prologue")?;
        machine.begin_game_execution()?;
        self.scene = Scene::Game;
        Ok(())
    }

    /// Converts a VM stop in the Game scene into a visible `Blocked` state.
    pub fn note_game_stop(&mut self, message: String) -> Result<()> {
        ensure!(
            matches!(self.scene, Scene::Game),
            "Bishop scene manager notes a game stop only in the Game scene, not {:?} \
             (SATD-bishop-title-scene)",
            self.scene
        );
        self.diagnostics.push(message.clone());
        self.scene = Scene::Blocked { message };
        Ok(())
    }

    /// Starts the declared game text from the `Blocked` Game state.
    ///
    /// **Declared rewrite, not an observed engine behaviour**
    /// (`SATD-bishop-game-scene`): the retail flow out of `prologue` reaches
    /// `main`, whose first instruction is the 12-byte unary `0x1B` (effect not in
    /// the shipped data) and whose `morning`/`map`/`night` selection is the
    /// undecoded 18-byte operator family, so the machine stops by name instead of
    /// showing text. Confirming at that stop opens the program's first
    /// display-message instruction through
    /// [`Machine::begin_declared_game_text`] — a measured anchor (sample: pc
    /// 0x37b35, `bishop:bsxx.dat#msg:0`) rather than a guessed flow. The scene
    /// returns to `Game`, where the machine executes `0x1D` lines and waits for
    /// input.
    pub fn begin_game_text(&mut self, machine: &mut Machine) -> Result<u32> {
        ensure!(
            matches!(self.scene, Scene::Blocked { .. } | Scene::Game),
            "Bishop scene manager starts the declared game text only in the Game or Blocked scene, \
             not {:?} (SATD-bishop-game-scene)",
            self.scene
        );
        let site = machine.begin_declared_game_text()?;
        self.diagnostics.push(format!(
            "declared game text starts at the program's first 0x1d site 0x{site:x}; the retail \
             flow selection out of `main` is undecoded (SATD-bishop-game-scene)"
        ));
        self.scene = Scene::Game;
        Ok(site)
    }

    /// Applies one rewritten save (design §02.10.10): the machine session is
    /// validated and restored by [`Machine::restore_session_state`], then the
    /// scene becomes `Game`.
    ///
    /// The save face is **not a restoration** of the retail save: schema v1 is
    /// produced only in the Game scene, and the snapshot's own scene tag must
    /// say so. A title/blocked save and a Game snapshot without the
    /// Game-scene execution policy fail by name before any live state changes.
    pub fn load_session(
        &mut self,
        machine: &mut Machine,
        snapshot: &SessionSnapshot,
    ) -> Result<()> {
        ensure!(
            snapshot.schema == SNAPSHOT_SCHEMA,
            "Bishop rewritten save schema {} != {SNAPSHOT_SCHEMA} (SATD-bishop-save)",
            snapshot.schema
        );
        ensure!(
            snapshot.scene == SavedScene::Game,
            "Bishop rewritten save scene is {:?}; schema {SNAPSHOT_SCHEMA} carries Game saves \
             only (SATD-bishop-save)",
            snapshot.scene
        );
        ensure!(
            snapshot.machine.game_execution,
            "Bishop rewritten save carries a Game scene without the Game-scene execution policy; \
             the snapshot is inconsistent (SATD-bishop-save)"
        );
        // The title selection is validated here, before the machine restore:
        // `TitleMenu::set_cursor` would otherwise be the first fallible step
        // after the session was already replaced (fail-closed: a refused save
        // changes nothing).
        ensure!(
            snapshot.title_cursor < crate::title_scene::MENU.len(),
            "Bishop rewritten save title selection {} is outside the {}-item title menu \
             (SATD-bishop-save)",
            snapshot.title_cursor,
            crate::title_scene::MENU.len()
        );
        machine.restore_session_state(&snapshot.machine)?;
        self.menu.set_cursor(snapshot.title_cursor)?;
        self.scene = Scene::Game;
        self.diagnostics.push(format!(
            "loaded rewritten save: pc 0x{:x}, label {:?}, {} script variables \
             (SATD-bishop-save)",
            snapshot.machine.pc,
            snapshot.machine.label_name.as_deref(),
            snapshot.machine.variables.len()
        ));
        Ok(())
    }

    pub fn scene(&self) -> &Scene {
        &self.scene
    }

    /// The rewritten title menu's state.
    pub fn menu(&self) -> &TitleMenu {
        &self.menu
    }

    pub fn menu_mut(&mut self) -> &mut TitleMenu {
        &mut self.menu
    }

    /// The recorded entry-body handoffs, in execution order.
    pub fn handoffs(&self) -> &[EntryHandoff] {
        &self.handoffs
    }

    /// The scene-level diagnostics, in order.
    pub fn diagnostics(&self) -> &[String] {
        &self.diagnostics
    }
}
