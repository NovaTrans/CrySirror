//! The native task layer above the scripts: `GameStart`, `Title` and `Office`.
//!
//! `0x409d32` calls `_AgsTaskAllocChild@20(work, "Title", 0x60, 0x409d74, &out)`
//! and the title images live in that routine's literal pool (`0x469b4`–`0x46b44`),
//! which no script string heap references. This module reproduces the native
//! tasks that a boot needs, in the order the binary starts them:
//!
//! 1. `GameStart` — `0x422ce0` allocates the task and `0x422d72` calls
//!    `0x402334(work, "pro.box", 0, 0)`, so [`game_start`] opens
//!    `pro.box/pro00.txt` through the same mount a script call uses;
//! 2. `Title` — `0x409d51` allocates it and `_AgsTaskChangeNext@4` rewrites the
//!    per-frame entry through four segments (03.11 design gate, §1):
//!    scroll `0x409d92`, background `0x409eaf`, assembly `0x409f11` and poll
//!    `0x40a1a9`. [`TitleTask`] is that chain: one segment step per host frame,
//!    the scroll repainting the same `PutVisual` id with `PointAdjust(0, n*10)`
//!    until `PointGetY >= 0x1e0` (480 px, 48 frames);
//! 3. `Office` — `0x41f175` allocates it after `GameStart`'s third frame; the
//!    init `0x41f1ac` draws the 640×480 territory with `ofc_a00.iph` and binds
//!    the `ofc_b00..b09` panel, and `0x41f74d` opens the numeric slot script
//!    (`pro00`'s `0x4a 0 "ev0000.box"` -> `ev0000.txt`). [`OfficeTask`] is
//!    that task through its second frame.
//!
//! The assembly creates `tit_a01`..`a04`, adds `tit_a02` only when
//! `ground+0x19e == 0` and `tit_a05` only when `ground+0x1a1 != 0`, and skips
//! the seven `<k0s4>*` debug entries because `_AgsDebugIs()` is false in the
//! retail build. Each created sprite becomes a panel entry bound to one poll
//! slot, in the design gate's frozen order (`+0x04`..`+0x14`). The poll
//! segment dispatches the hit entry's action; only `GameStart` and
//! `_AgsexSystemEnd` have a host meaning here, the other three fail by name.

use anyhow::{Context, Result, bail, ensure};
use crysirror_core::path::{Mount as Capability, VfsPath};
use crysirror_core::service::{HostServices, SIMPLE_TEXT_LAYOUT};
use crysirror_core::state::{
    AudioVoice, ClientId, Color, Command, Rect, Sprite, TextRun, Visual, VisualNode,
};

use crate::archive::Mount;
use crate::ui::{Ground, MenuAction, UiPanel};
use crate::vm::{InputState, WAIT_TRG_MASK};

/// Title-task entries, in literal-pool order (`0x469b4`–`0x46b44`).
pub const TITLE_ENTRIES: [&str; 29] = [
    "tit_a00.iph",
    "tit_a01.iph",
    "tit_a02.iph",
    "tit_a03.iph",
    "tit_a04.iph",
    "tit_a05.iph",
    "tit_b00.iph",
    "tit_b01.iph",
    "tit_b02.iph",
    "tit_b03.iph",
    "tit_b04.iph",
    "tit_b05.iph",
    "tit_b06.iph",
    "tit_b07.iph",
    "tit_b08.iph",
    "tit_b09.iph",
    "tit_b10.iph",
    "tit_b11.iph",
    "tit_b12.iph",
    "tit_b13.iph",
    "tit_b14.iph",
    "tit_b15.iph",
    "tit_b16.iph",
    "tit_b17.iph",
    "tit_b18.iph",
    "tit_b19.iph",
    "tit_b20.iph",
    "tit_b21.iph",
    "logoani.iph",
];

/// Container and entry the `GameStart` task opens (`0x422d72`).
pub const BOOT_CONTAINER: &str = "pro.box";
pub const BOOT_ENTRY: &str = "pro00.txt";

/// The territory the scroll segment creates (`_AgsTerritoryCreat(640,1440)`).
pub const TERRITORY_WIDTH: u32 = 640;
pub const TERRITORY_HEIGHT: u32 = 1440;

/// One `_AgsTerritoryPointAdjust(0, n * 10)` per scroll frame.
pub const SCROLL_STEP: i32 = 10;

/// `_AgsTerritoryPointGetY(territory) >= 0x1e0` ends the scroll: 480 px in
/// 48 frames of 10 px.
pub const SCROLL_LIMIT: i32 = 0x1e0;

/// The title buttons the assembly creates, in `0x409f11` call order.
///
/// The five poll slots `+0x04`..`+0x14` are bound in this order: the first
/// entry is `GameStart` (the leaf's positive anchor), and the conditional
/// fifth entry is the omake menu, which only a save flag opens. The order of
/// the binding is the adapter's reading of the frozen dispatch table; the
/// native `0x4211c0(entry, i)` jump table itself is not decoded.
pub const TITLE_BUTTONS: [(&str, MenuAction); 5] = [
    ("tit_a01.iph", MenuAction::GameStart),
    ("tit_a02.iph", MenuAction::GameSave),
    ("tit_a03.iph", MenuAction::SystemWnd),
    ("tit_a04.iph", MenuAction::SystemEnd),
    ("tit_a05.iph", MenuAction::OmkMain),
];

/// AGS bit rows the port reads on the title on top of the engine's own poll.
///
/// The title poll `0x40a1a9` reads the pointer and `_AgsKeyTrg & 0x1403` and
/// nothing else, and no script or window in this title reads the direction
/// rows: the 352 script bodies carry no key name and no opcode that returns
/// `_AgsKeyTrg` (the one script-level key read is opcode `0x07`, whose handler
/// bakes in the masks `0x1403`/`0x2000`), and the retail `LogWnd` is the only
/// window that turns arrows. So the delivery frame's D-pad had **no consumer
/// on the title at all**. The port binds those AGS rows itself instead of
/// leaving the phone's only directional keys dead:
///
/// * [`PORT_TITLE_BACK`]/[`PORT_TITLE_FORWARD`] step
///   [`TitleTask::navigate`], the panel's bound rows in slot order;
/// * [`PORT_TITLE_CONFIRM`] dispatches the selected row through the same
///   `_MTaskAgsexButtonRun` action the pointer would have dispatched;
/// * [`PORT_TITLE_CANCEL`] dispatches the panel's own `SystemEnd` entry
///   (`+0x10`, `_AgsexSystemEnd`), the title's one exit entry.
///
/// Each of these is a port extension, not engine behaviour; the engine reaches
/// every one of those entries only through a pointer hit (see
/// `docs/native-api/aoi.md` §Input bit table and the script key census).
pub const PORT_TITLE_BACK: u64 = 0x10 | 0x40;
/// `VK_DOWN`/`VK_RIGHT` rows (`_AgsKeyRun` bits 5/7).
pub const PORT_TITLE_FORWARD: u64 = 0x20 | 0x80;
/// The left-press/Enter rows (`VK_LBUTTON`+`VK_RETURN`), the pair `0x408484`
/// accepts as the normal confirm.
pub const PORT_TITLE_CONFIRM: u64 = 0x401;
/// The cancel row (`VK_ESCAPE`, bit 12; the template's `CTRL` carries it too).
pub const PORT_TITLE_CANCEL: u64 = 0x1000;

/// One drawn title frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TitleFrame {
    pub entry: String,
    pub width: u32,
    pub height: u32,
}

/// Which of the four title segments runs next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TitlePhase {
    /// `0x409d92` → `0x409e59`: the 640x1440 territory scrolls 48 frames.
    Scroll,
    /// `0x409eaf`: the `tit_b*0.iph` scenery pair.
    Background,
    /// `0x409f11`: `tit_b*1.iph`, the five title buttons and the panel.
    Assemble,
    /// `0x40a1a9`: `_MTaskAgsexButtonRun` and the dispatch table.
    Poll,
}

impl TitlePhase {
    pub fn code(self) -> u8 {
        match self {
            Self::Scroll => 0,
            Self::Background => 1,
            Self::Assemble => 2,
            Self::Poll => 3,
        }
    }

    pub fn from_code(code: u8) -> Option<Self> {
        match code {
            0 => Some(Self::Scroll),
            1 => Some(Self::Background),
            2 => Some(Self::Assemble),
            3 => Some(Self::Poll),
            _ => None,
        }
    }
}

/// One title task frame's outcome.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TitleTick {
    /// The segment advanced or is waiting; the session stays up.
    Waiting,
    /// The poll segment hit an entry whose confirm trigger fired.
    Dispatched(MenuAction),
}

/// The scrolling territory: one scene node re-published under a stable id.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Territory {
    /// Scene id the scroll repaints (`SceneState` replaces by id).
    pub id: u32,
    /// Bare archive entry `_AgsTerritoryPaint` named.
    pub entry: String,
    /// Capability path the node publishes (`__aoi/<stem>/<entry>`).
    pub asset: VfsPath,
    pub width: u32,
    pub height: u32,
    /// `_AgsTerritoryPointGetY`: n * 10 after n adjustments, drawn as `-y`.
    pub offset: i32,
}

/// `GameStart`: the script `0x422ce0` allocates the task for.
pub fn game_start(mount: &Mount) -> Result<crate::archive::Script> {
    mount.script(BOOT_CONTAINER, BOOT_ENTRY)
}

/// Scroll segment start: draw the first present title entry.
///
/// The paint call names `tit_a00.iph`; a copy missing it falls back to the
/// next literal-pool entry because the full native draw order inside
/// `0x409d74` is not established. Fails by name when the copy carries none of
/// the literal-pool entries, so a missing title is never reported as drawn.
pub fn boot_title(
    mount: &Mount,
    host: &mut dyn HostServices,
    client: ClientId,
    id: u32,
) -> Result<TitleFrame> {
    let mut missing = Vec::new();
    for entry in TITLE_ENTRIES {
        let bytes = match mount.read(entry) {
            Ok(bytes) => bytes,
            Err(_) => {
                missing.push(entry);
                continue;
            }
        };
        let asset = mount
            .asset_path(entry)
            .with_context(|| format!("title asset path {entry}"))?;
        let surface = crate::media::load_image(entry, &bytes)
            .with_context(|| format!("title entry {entry}"))?;
        let node = VisualNode {
            z: 0,
            visual: Visual::Sprite(Sprite {
                asset,
                bounds: Rect {
                    x: 0,
                    y: 0,
                    width: surface.width,
                    height: surface.height,
                },
                tint: Color([255, 255, 255, 255]),
            }),
        };
        host.submit(client, &[Command::PutVisual { id, node }])?;
        return Ok(TitleFrame {
            entry: entry.to_string(),
            width: surface.width,
            height: surface.height,
        });
    }
    bail!(
        "the title task found none of its {} literal-pool entries (first: {})",
        TITLE_ENTRIES.len(),
        missing.first().copied().unwrap_or("none")
    )
}

/// The `Title` task's four-segment chain, one segment step per host frame.
pub struct TitleTask {
    phase: TitlePhase,
    panel: UiPanel,
    territory: Territory,
    /// `PointAdjust` frames executed, 48 when the scroll ends.
    scroll_frames: u32,
    /// Port-declared: the bound panel entry a direction edge selected, as an
    /// index into [`UiPanel::actions`]. `None` until the first direction edge,
    /// so a tap outside every entry still dispatches nothing (the engine's
    /// pointer-only poll is unchanged).
    selection: Option<usize>,
    dispatched: Option<MenuAction>,
    /// `0x421b10(0)`: the load window the poll's `+0x08` entry opened, the
    /// same task the Office `ofc_c03` key opens. While one is open it owns
    /// the frame; the poll reads no second hit.
    save: Option<SaveTask>,
    /// `0x409d92`: `_AgsTerritoryChangeEffect(0xb, 0xffff)` after the paint.
    transition: Transition,
    /// Scene ids this task published: the territory the scroll repaints and
    /// every one-shot layer (background pair, assembly backdrop, buttons).
    /// [`TitleTask::close`] removes them when the task is freed.
    visuals: Vec<u32>,
}

impl TitleTask {
    /// `0x409d92`: BGM, territory, paint, transition and panel init, then the
    /// scroll segment is ready for its first adjustment.
    pub fn start(
        mount: &Mount,
        host: &mut dyn HostServices,
        client: ClientId,
        id: u32,
    ) -> Result<Self> {
        let frame = boot_title(mount, host, client, id)?;
        // `_AgsSoundBgmPlay(2)`, `_AgsTerritoryChangeEffect(0xb,0xffff)` and
        // `_MTaskAgsexButtonInit("se003.wav","se004a.wav",0x80000002)` are
        // recorded; the transition runs as [`Transition`] over the scroll
        // frames, a BGM track has no derivable asset path and which entry
        // event plays which panel sound is not established.
        let transition = Transition::from_effect(0xb, 0xffff)
            .context("title init 0x409d92 territory change effect")?;
        log::warn!(
            "aoi title: BGM track 2 and panel sounds se003.wav/se004a.wav are recorded \
             without a dispatch"
        );
        let asset = mount.asset_path(&frame.entry)?;
        Ok(Self {
            phase: TitlePhase::Scroll,
            panel: UiPanel::default(),
            territory: Territory {
                id,
                entry: frame.entry,
                asset,
                width: frame.width,
                height: frame.height,
                offset: 0,
            },
            scroll_frames: 0,
            selection: None,
            dispatched: None,
            save: None,
            transition,
            visuals: vec![id],
        })
    }

    pub fn phase(&self) -> TitlePhase {
        self.phase
    }

    pub fn scroll_frames(&self) -> u32 {
        self.scroll_frames
    }

    pub fn panel(&self) -> &UiPanel {
        &self.panel
    }

    pub fn territory(&self) -> &Territory {
        &self.territory
    }

    pub fn dispatched(&self) -> Option<MenuAction> {
        self.dispatched
    }

    /// Port-declared: the bound row a direction edge selected.
    pub fn selection(&self) -> Option<MenuAction> {
        self.selection
            .and_then(|index| self.panel.actions().get(index).copied())
    }

    /// Port-declared: the raw `UiPanel::actions` index behind
    /// [`Self::selection`], for the snapshot's validated form.
    pub(crate) fn selection_index(&self) -> Option<usize> {
        self.selection
    }

    /// Port-declared: move the panel selection one row (`0x40a1a9` has no
    /// direction row of its own; see [`PORT_TITLE_BACK`]).
    ///
    /// The first edge selects the first (forward) or last (backward) bound row
    /// and every later edge wraps, so each press is exactly one visible move
    /// and no press is a silent no-op. A title whose panel binds nothing keeps
    /// `None`.
    pub fn navigate(&mut self, forward: bool) {
        let rows = self.panel.actions().len();
        if rows == 0 {
            return;
        }
        self.selection = Some(match (self.selection, forward) {
            (None, true) => 0,
            (None, false) => rows - 1,
            (Some(index), true) => (index + 1) % rows,
            (Some(index), false) => (index + rows - 1) % rows,
        });
    }

    /// The load window while one is open (`0x421b10(0)`).
    pub fn save(&self) -> Option<&SaveTask> {
        self.save.as_ref()
    }

    pub(crate) fn save_mut(&mut self) -> Option<&mut SaveTask> {
        self.save.as_mut()
    }

    pub(crate) fn set_save(&mut self, save: SaveTask) {
        self.save = Some(save);
    }

    pub(crate) fn take_save(&mut self) -> Option<SaveTask> {
        self.save.take()
    }

    /// Scene ids this task published; [`TitleTask::close`] removes them.
    pub fn visuals(&self) -> &[u32] {
        &self.visuals
    }

    /// Teardown `0x409d74`: the task's territory leaves the scene with it.
    ///
    /// The teardown body is read as `_AgsTerritoryDelete` plus
    /// `_AgsTerritoryChangeEffect(0xb, 0xffff)` (`docs/native-api/aoi.md`,
    /// `Title` chain). Which entries that delete covers is not decoded: the
    /// membership of `tit_b*`/`tit_a*` is inferred from the segments that
    /// publish them, so the adapter removes every id the task published
    /// (`Self::visuals`). The adapter's minimal meaning: a scene switch removes
    /// the title's own layers instead of hiding them, so the two territories
    /// (the 640×1440 scroll and the Office's 640×480) never share a screen.
    pub fn close(self, host: &mut dyn HostServices, client: ClientId) -> Result<()> {
        if self.visuals.is_empty() {
            return Ok(());
        }
        let batch: Vec<Command> = self
            .visuals
            .iter()
            .map(|id| Command::RemoveVisual { id: *id })
            .collect();
        Ok(host.submit(client, &batch)?)
    }

    /// Rebuild a snapshot's title task; `vm::Machine::restore` validated it.
    pub(crate) fn from_parts(
        phase: TitlePhase,
        scroll_frames: u32,
        territory: Territory,
        panel: UiPanel,
        selection: Option<usize>,
        dispatched: Option<MenuAction>,
        save: Option<SaveTask>,
        visuals: Vec<u32>,
    ) -> Self {
        Self {
            phase,
            panel,
            territory,
            scroll_frames,
            selection,
            dispatched,
            save,
            transition: Transition::from_progress(scroll_frames),
            visuals,
        }
    }

    /// Run one frame of the segment the chain is in.
    ///
    /// The ground block is the session's (`vm::Machine`), not the task's:
    /// the assembly reads `ground+0x19e`/`+0x1a1` and the background
    /// `ground+0x58`, exactly as `0x409f11`/`0x409eaf` read the shared block.
    pub fn tick(
        &mut self,
        input: &InputState,
        host: &mut dyn HostServices,
        mount: &Mount,
        client: ClientId,
        next_id: &mut u32,
        ground: &mut Ground,
    ) -> Result<TitleTick> {
        match self.phase {
            TitlePhase::Scroll => {
                self.scroll_frames += 1;
                self.territory.offset = self.scroll_frames as i32 * SCROLL_STEP;
                // `0x10011fe9` family 0xa: the fade strength ramps over the
                // first frames of the paint; the territory tint carries it.
                let alpha = self.transition.alpha();
                self.transition.step();
                let node = VisualNode {
                    z: 0,
                    visual: Visual::Sprite(Sprite {
                        asset: self.territory.asset.clone(),
                        bounds: Rect {
                            x: 0,
                            y: -self.territory.offset,
                            width: self.territory.width,
                            height: self.territory.height,
                        },
                        tint: Color([255, 255, 255, alpha]),
                    }),
                };
                host.submit(
                    client,
                    &[Command::PutVisual {
                        id: self.territory.id,
                        node,
                    }],
                )?;
                if self.territory.offset >= SCROLL_LIMIT {
                    self.phase = TitlePhase::Background;
                }
                Ok(TitleTick::Waiting)
            }
            TitlePhase::Background => {
                // `0x409eaf`: the pair is selected by ground+0x58 (0/1/2).
                let entry = format!("tit_b{}0.iph", ground.scenery());
                let id = *next_id;
                submit_entry(host, mount, client, &entry, 0, 0, 1, id)?;
                *next_id += 1;
                self.visuals.push(id);
                self.phase = TitlePhase::Assemble;
                Ok(TitleTick::Waiting)
            }
            TitlePhase::Assemble => {
                // `0x409f11`: scene backdrop, the five buttons, the panel.
                let entry = format!("tit_b{}1.iph", ground.scenery());
                let id = *next_id;
                submit_entry(host, mount, client, &entry, 0, 0, 1, id)?;
                *next_id += 1;
                self.visuals.push(id);
                let mut cursor = 0i32;
                for (entry, action) in TITLE_BUTTONS {
                    let enabled = match action {
                        MenuAction::GameSave => ground.second_button_enabled(),
                        MenuAction::OmkMain => ground.omake_button_enabled(),
                        _ => true,
                    };
                    if !enabled {
                        continue;
                    }
                    let id = *next_id;
                    let (width, height) =
                        submit_entry(host, mount, client, entry, 0, cursor, 2, id)?;
                    *next_id += 1;
                    self.visuals.push(id);
                    self.panel.bind(
                        entry.to_string(),
                        action,
                        Rect {
                            x: 0,
                            y: cursor,
                            width,
                            height,
                        },
                    )?;
                    cursor += height as i32;
                }
                // `_AgsDebugIs()` is false in the retail build, so the seven
                // `<k0s4>*` debug entries are not added.
                self.panel.mark_assembled();
                self.phase = TitlePhase::Poll;
                Ok(TitleTick::Waiting)
            }
            TitlePhase::Poll => {
                // `_MTaskAgsexButtonRun(panel, &out)`: the entry under the
                // pointer. The confirm trigger is the wait predicate's trigger
                // mask; which key bit that is stays open (design gate §7).
                let (x, y) = input.mouse();
                if let Some(action) = self.panel.hit(x, y) {
                    if input.trg() & WAIT_TRG_MASK == 0 || self.dispatched.is_some() {
                        return Ok(TitleTick::Waiting);
                    }
                    self.dispatched = Some(action);
                    return Ok(TitleTick::Dispatched(action));
                }
                // The engine poll has no row beyond the pointer hit above, so
                // the delivery frame's keys are the port's (see
                // [`PORT_TITLE_BACK`]): a direction edge moves the selection
                // and the confirm/cancel rows dispatch it. Nothing is
                // dispatched while no row is selected, so a tap that misses
                // every entry still leaves the title alone.
                if self.dispatched.is_some() {
                    return Ok(TitleTick::Waiting);
                }
                if input.trg() & PORT_TITLE_BACK != 0 {
                    self.navigate(false);
                    return Ok(TitleTick::Waiting);
                }
                if input.trg() & PORT_TITLE_FORWARD != 0 {
                    self.navigate(true);
                    return Ok(TitleTick::Waiting);
                }
                let action = if input.trg() & PORT_TITLE_CANCEL != 0 {
                    Some(MenuAction::SystemEnd)
                } else if input.trg() & PORT_TITLE_CONFIRM != 0 {
                    self.selection()
                } else {
                    None
                };
                let Some(action) = action else {
                    return Ok(TitleTick::Waiting);
                };
                self.dispatched = Some(action);
                Ok(TitleTick::Dispatched(action))
            }
        }
    }
}

/// The `Office` task: the in-game main screen `0x41f175` allocates.
///
/// `0x41f175` calls `_AgsTaskAllocChild(init=0x41f1ac, teardown=0x41f19b,
/// 0x240, "Office", &out)`. `0x41f1ac` creates the 640×480 territory, paints
/// `ofc_a00.iph` into it, adds the `ofc_b00..b09` button sprites to the panel
/// (`ofc_b%02d.iph`, `0x448438`) and chains to `0x41f74d`.
///
/// The second frame `0x41f74d` opens `0x402334(..., 0xffff0000, 0, 0)`, the
/// numeric slot name resolved through `0x402472`; `pro00`'s `0x4a 0
/// "ev0000.box"` therefore makes it open `ev0000.box/ev0000.txt`. The HUD and
/// button-poll segments after it stay open (design gate §7): they are named
/// once in the log, not faked.
pub const OFFICE_WIDTH: u32 = 0x280;
pub const OFFICE_HEIGHT: u32 = 0x1e0;
/// Entry the init paints (`_AgsTerritoryPaint(..., "ofc_a00.iph")`).
pub const OFFICE_BACKGROUND: &str = "ofc_a00.iph";
/// `ofc_b%02d.iph` for `i` in `0..=9` (`0x448438`).
pub const OFFICE_PANEL: [&str; 10] = [
    "ofc_b00.iph",
    "ofc_b01.iph",
    "ofc_b02.iph",
    "ofc_b03.iph",
    "ofc_b04.iph",
    "ofc_b05.iph",
    "ofc_b06.iph",
    "ofc_b07.iph",
    "ofc_b08.iph",
    "ofc_b09.iph",
];
/// `_AgsSpritePossoffsetSet(sprite, 0, 0x1e0)` applied to every panel sprite.
pub const OFFICE_PANEL_OFFSET_Y: i32 = 0x1e0;
/// `0x4211c0(sprite, i + 0x28)` binds panel slot `i`.
pub const OFFICE_PANEL_SLOT_BASE: u8 = 0x28;

/// The `ofc_b` bar rows the `0x41fc80` poll compares with `work+4+i*4`
/// (`i < 9`); the same sprites the init binds as `ofc_b00..b08`.
pub const OFFICE_BAR_ROWS: usize = 9;
/// `_AgsSpritePossSet(sprite, 0xe, 0xf + i*0x31)` (`0x41f8ba`).
pub const OFFICE_BAR_X: i32 = 0xe;
pub const OFFICE_BAR_Y: i32 = 0xf;
pub const OFFICE_BAR_STEP: i32 = 0x31;

/// The three c-bar keys the `0x41fc80` poll dispatches.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OfficeKey {
    /// `work+0x2c`, `ofc_c00` → `0x424013(1)` SystemWnd (sound settings).
    SystemWnd,
    /// `work+0x34`, `ofc_c02` → `0x421b10(1)` GameSave save window.
    Save,
    /// `work+0x38`, `ofc_c03` → `0x421b10(0)` GameSave load window.
    Load,
}

impl OfficeKey {
    /// Design-gate entry spelling (`0x41f330`): the gate text spells the c
    /// family like `ofc_b{i}` without the `.iph` suffix. The retail `chip.vfs`
    /// carries `ofc_c00.iph`/`ofc_c02.iph`/`ofc_c03.iph` (03.16 measurement,
    /// see `docs/native-api/aoi.md` §03.15), so this spelling is the first
    /// candidate of [`OFFICE_ENTRY_SUFFIXES`], not the only one.
    pub fn entry(self) -> &'static str {
        match self {
            Self::SystemWnd => "ofc_c00",
            Self::Save => "ofc_c02",
            Self::Load => "ofc_c03",
        }
    }

    /// `false` for the two keys `0x41f330` creates only when
    /// `ground+0x19e == 0`.
    pub fn conditional(self) -> bool {
        !matches!(self, Self::SystemWnd)
    }

    pub fn native(self) -> &'static str {
        match self {
            Self::SystemWnd => "SystemWnd 0x424013(1)",
            Self::Save => "GameSave 0x421b10(1)",
            Self::Load => "GameSave 0x421b10(0)",
        }
    }

    /// Snapshot code (1..=3).
    pub fn code(self) -> u8 {
        match self {
            Self::SystemWnd => 1,
            Self::Save => 2,
            Self::Load => 3,
        }
    }

    pub fn from_code(code: u8) -> Option<Self> {
        match code {
            1 => Some(Self::SystemWnd),
            2 => Some(Self::Save),
            3 => Some(Self::Load),
            _ => None,
        }
    }
}

/// The design gate's c-bar call sites, in creation order.
pub const OFFICE_KEYS: [OfficeKey; 3] = [
    OfficeKey::SystemWnd,
    OfficeKey::Save,
    OfficeKey::Load,
];

/// Suffix spellings tried, in order, for one Office or window asset entry:
/// the design-gate spelling itself, then the same name with `.iph`.
///
/// The retail `chip.vfs` spells its entries with the suffix — the 27 `ofc_*`
/// rows (03.16) and the 28 `sav_*` plus 33 `sys_*` rows (03.17; measurements
/// in `docs/native-api/aoi.md` §03.15). The lookup stays bounded to these two
/// forms: no extension guessing beyond them and no directory scan, so a name
/// that only matches under another spelling is a named omission rather than
/// a hit.
pub const OFFICE_ENTRY_SUFFIXES: [&str; 2] = ["", ".iph"];

/// Read one asset entry through [`OFFICE_ENTRY_SUFFIXES`].
///
/// Shared by the Office panel/c-bar sprites and the `GameSave`/`SystemWnd`
/// window entries, whose retail spellings carry the same suffix. Returns the
/// resolved spelling (what the caller publishes as the asset entry) and the
/// bytes of the first candidate the mount carries. Any lookup error counts
/// as a miss, as before; when no candidate resolves the caller keeps its
/// named failure or missing list under the design-gate name.
fn read_entry_candidates(mount: &Mount, name: &str) -> Option<(String, Vec<u8>)> {
    OFFICE_ENTRY_SUFFIXES.iter().find_map(|suffix| {
        let candidate = format!("{name}{suffix}");
        mount.read(&candidate).ok().map(|bytes| (candidate, bytes))
    })
}

/// One created c-bar key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OfficeBarEntry {
    pub key: OfficeKey,
    /// Entry spelling that resolved (`ofc_c02` or `ofc_c02.iph`).
    pub sprite: String,
    /// The decoded surface placed at the model position (native rectangle ❓,
    /// so the keys stack in creation order like the title panel).
    pub extent: Rect,
}

/// Which `0x41fc80` dispatch a poll frame produces.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OfficeHit {
    /// A c-bar key: the window it opens.
    Key(OfficeKey),
    /// A visible b-bar row (`work+4+i*4`): the native hit records
    /// `work+0x1e4 = i` and chains the expand segment `0x41fe50`, whose
    /// `DirectionB` slide curve is not decoded.
    Bar(usize),
}

/// One `ofc_b*` panel entry the init bound.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OfficeEntry {
    /// Panel slot `0x4211c0` bound (`i + 0x28`).
    pub slot: u8,
    /// Entry spelling that resolved (`ofc_b09.iph`).
    pub sprite: String,
    /// Decoded surface extent; the only geometry the shared decoder provides.
    pub extent: Rect,
}

/// Which Office frame runs next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OfficePhase {
    /// `0x41f1ac`: territory, background and panel.
    Init,
    /// `0x41f74d`: economy clamps, the numeric slot script, HUD and poll.
    Second,
    /// The button-poll chain (`0x41fbf9`...) stays open; the session idles.
    Waiting,
}

impl OfficePhase {
    pub fn code(self) -> u8 {
        match self {
            Self::Init => 0,
            Self::Second => 1,
            Self::Waiting => 2,
        }
    }

    pub fn from_code(code: u8) -> Option<Self> {
        match code {
            0 => Some(Self::Init),
            1 => Some(Self::Second),
            2 => Some(Self::Waiting),
            _ => None,
        }
    }
}

/// The `Office` task's model: what its init drew and bound.
pub struct OfficeTask {
    phase: OfficePhase,
    /// Scene id of the 640×480 territory the init created.
    territory: u32,
    entries: Vec<OfficeEntry>,
    /// Panel entries the copy does not carry. The retail `chip.vfs` holds
    /// `ofc_b00..b08` but no `ofc_b09`, so a missing `ofc_b*` is a named
    /// omission, not a failure.
    missing: Vec<String>,
    /// The c-bar keys the init created (`0x41f330`); save/load only when
    /// `ground+0x19e == 0`.
    bar: Vec<OfficeBarEntry>,
    /// c-bar entries the copy does not carry (named omission, like `ofc_b09`).
    bar_missing: Vec<String>,
    /// The `GameSave` window a `+0x34`/`+0x38` hit opened.
    save: Option<SaveTask>,
    /// The `SystemWnd` window a `+0x2c` hit opened (entry and first frame).
    system: Option<SystemWndTask>,
    /// Whether the second frame's numeric slot script opened.
    opened: bool,
}

impl OfficeTask {
    /// `0x41f1ac`: draw the territory and bind the present `ofc_b*` sprites.
    ///
    /// Fails by name when `ofc_a00.iph` is missing or undecodable: the frame
    /// the game opens with must never be an empty session. `ofc_b*` entries
    /// are optional (the retail copy lacks `ofc_b09`). Panel and c-bar reads
    /// go through `read_entry_candidates`: the design-gate spelling, then the
    /// `.iph` spelling the retail archive carries.
    pub fn start(
        host: &mut dyn HostServices,
        client: ClientId,
        mount: &Mount,
        ground: &Ground,
        next_id: &mut u32,
    ) -> Result<Self> {
        let bytes = mount
            .read(OFFICE_BACKGROUND)
            .with_context(|| format!("Office territory entry {OFFICE_BACKGROUND}"))?;
        let asset = mount
            .asset_path(OFFICE_BACKGROUND)
            .with_context(|| format!("Office territory asset {OFFICE_BACKGROUND}"))?;
        let surface = crate::media::load_image(OFFICE_BACKGROUND, &bytes)
            .with_context(|| format!("Office territory entry {OFFICE_BACKGROUND}"))?;
        ensure!(
            surface.width > 0 && surface.height > 0,
            "Office territory entry {OFFICE_BACKGROUND} decoded to an empty surface"
        );
        let territory = *next_id;
        *next_id += 1;
        let node = VisualNode {
            z: 0,
            visual: Visual::Sprite(Sprite {
                asset,
                bounds: Rect {
                    x: 0,
                    y: 0,
                    width: OFFICE_WIDTH,
                    height: OFFICE_HEIGHT,
                },
                tint: Color([255, 255, 255, 255]),
            }),
        };
        host.submit(
            client,
            &[Command::PutVisual {
                id: territory,
                node,
            }],
        )?;
        // `_MTaskAgsexButtonInit("se003.wav","se004a.wav",0x80000002)`,
        // `_AgsTerritoryChangeEffect(0xb,0xffff)` and the conditional
        // `ofc_a01..a03`/`ofc_c00..c08` status sprites are not modelled here;
        // the first game frame does not depend on them (design gate §6).
        log::warn!(
            "aoi office: panel sounds se003.wav/se004a.wav, transition 0xb and the \
             ofc_a*/ofc_c* status sprites are recorded without a dispatch"
        );
        let mut entries = Vec::new();
        let mut missing = Vec::new();
        for (index, entry) in OFFICE_PANEL.iter().enumerate() {
            let Some((resolved, bytes)) = read_entry_candidates(mount, entry) else {
                missing.push(entry.to_string());
                continue;
            };
            let asset = mount
                .asset_path(&resolved)
                .with_context(|| format!("Office panel asset {resolved}"))?;
            let surface = crate::media::load_image(&resolved, &bytes)
                .with_context(|| format!("Office panel entry {resolved}"))?;
            let id = *next_id;
            *next_id += 1;
            let node = VisualNode {
                z: 1,
                visual: Visual::Sprite(Sprite {
                    asset,
                    bounds: Rect {
                        x: 0,
                        y: OFFICE_PANEL_OFFSET_Y,
                        width: surface.width,
                        height: surface.height,
                    },
                    tint: Color([255, 255, 255, 255]),
                }),
            };
            host.submit(client, &[Command::PutVisual { id, node }])?;
            entries.push(OfficeEntry {
                slot: OFFICE_PANEL_SLOT_BASE.saturating_add(index as u8),
                sprite: resolved,
                extent: Rect {
                    x: 0,
                    y: OFFICE_PANEL_OFFSET_Y,
                    width: surface.width,
                    height: surface.height,
                },
            });
        }
        if !missing.is_empty() {
            log::warn!(
                "aoi office: the copy does not carry panel entr{} {}; the panel holds {}/{}",
                if missing.len() == 1 { "y" } else { "ies" },
                missing.join(", "),
                entries.len(),
                OFFICE_PANEL.len()
            );
        }
        // `0x41f330`: `ofc_c00` unconditionally, `ofc_c02`/`ofc_c03` only when
        // `ground+0x19e == 0`. Every c sprite also starts with possoffset
        // `(0, 0x1e0)`; the poll's hit model stacks the decoded extents in
        // creation order (native rectangle ❓), so the keys stay reachable.
        let mut bar = Vec::new();
        let mut bar_missing = Vec::new();
        let mut cursor = 0i32;
        for key in OFFICE_KEYS {
            if key.conditional() && !ground.second_button_enabled() {
                log::warn!(
                    "aoi office: ground+0x19e != 0; the {} key ({}) is not created (0x41f330)",
                    key.native(),
                    key.entry()
                );
                continue;
            }
            let entry = key.entry();
            let Some((resolved, bytes)) = read_entry_candidates(mount, entry) else {
                bar_missing.push(entry.to_string());
                continue;
            };
            let asset = mount
                .asset_path(&resolved)
                .with_context(|| format!("Office bar asset {resolved}"))?;
            let surface = crate::media::load_image(&resolved, &bytes)
                .with_context(|| format!("Office bar entry {resolved}"))?;
            let id = *next_id;
            *next_id += 1;
            let node = VisualNode {
                z: 2,
                visual: Visual::Sprite(Sprite {
                    asset,
                    bounds: Rect {
                        x: 0,
                        y: cursor,
                        width: surface.width,
                        height: surface.height,
                    },
                    tint: Color([255, 255, 255, 255]),
                }),
            };
            host.submit(client, &[Command::PutVisual { id, node }])?;
            bar.push(OfficeBarEntry {
                key,
                sprite: resolved,
                extent: Rect {
                    x: 0,
                    y: cursor,
                    width: surface.width,
                    height: surface.height,
                },
            });
            cursor = cursor.saturating_add(surface.height as i32);
        }
        if !bar_missing.is_empty() {
            log::warn!(
                "aoi office: the copy does not carry bar entr{} {}; the bar holds {}/{}",
                if bar_missing.len() == 1 { "y" } else { "ies" },
                bar_missing.join(", "),
                bar.len(),
                OFFICE_KEYS.len()
            );
        }
        Ok(Self {
            phase: OfficePhase::Second,
            territory,
            entries,
            missing,
            bar,
            bar_missing,
            save: None,
            system: None,
            opened: false,
        })
    }

    pub fn phase(&self) -> OfficePhase {
        self.phase
    }

    pub fn territory(&self) -> u32 {
        self.territory
    }

    pub fn entries(&self) -> &[OfficeEntry] {
        &self.entries
    }

    pub fn missing(&self) -> &[String] {
        &self.missing
    }

    /// The c-bar keys the init created.
    pub fn bar(&self) -> &[OfficeBarEntry] {
        &self.bar
    }

    /// c-bar entries the copy does not carry.
    pub fn bar_missing(&self) -> &[String] {
        &self.bar_missing
    }

    /// The `GameSave` window while one is open.
    pub fn save(&self) -> Option<&SaveTask> {
        self.save.as_ref()
    }

    pub(crate) fn save_mut(&mut self) -> Option<&mut SaveTask> {
        self.save.as_mut()
    }

    pub(crate) fn set_save(&mut self, save: SaveTask) {
        self.save = Some(save);
    }

    pub(crate) fn take_save(&mut self) -> Option<SaveTask> {
        self.save.take()
    }

    /// The `SystemWnd` window while one is open.
    pub fn system(&self) -> Option<&SystemWndTask> {
        self.system.as_ref()
    }

    pub(crate) fn system_mut(&mut self) -> Option<&mut SystemWndTask> {
        self.system.as_mut()
    }

    pub(crate) fn set_system(&mut self, system: SystemWndTask) {
        self.system = Some(system);
    }

    pub(crate) fn take_system(&mut self) -> Option<SystemWndTask> {
        self.system.take()
    }

    /// Whether `0x41f74d` opened its numeric slot script.
    pub fn opened(&self) -> bool {
        self.opened
    }

    /// `0x41f74d` chained to the tail `0x41f8ba` and the poll `0x41fc80`.
    ///
    /// The tail's established effects run in [`Self::tail`]; the segments
    /// whose bodies are not decoded are named once here: the HUD numbers
    /// (`0x422e0a`), the `work+0x4c` hotspot (`0x41fd99`, gate
    /// `ground+0x47601`) and the expand/collapse slide
    /// (`0x41fe50`/`0x41fa9f`, `_DTaskSpriteDirectionB/A`).
    pub(crate) fn enter_waiting(&mut self, opened: bool) {
        self.opened = opened;
        self.phase = OfficePhase::Waiting;
        log::warn!(
            "aoi office: the HUD numbers (0x422e0a), the work+0x4c hotspot (0x41fd99) and \
             the expand/collapse segments (0x41fe50/0x41fa9f) are not modelled; the bar \
             polls 0x41fbf9 -> 0x41fc80"
        );
    }

    /// The `0x41f8ba` tail: clear `ground+0x47602`. The visible `ofc_b{i}`
    /// rows (`ground+0x47606+i`) are placed by the poll model, and the
    /// collapse segment `0x41fa9f` is named by [`Self::enter_waiting`].
    pub(crate) fn tail(&self, ground: &mut Ground) {
        let cleared = ground.at_47602() != 0;
        ground.clear_47602();
        if cleared {
            log::info!("aoi office: 0x41f8ba cleared ground+0x47602");
        }
    }

    /// One `0x41fc80` poll frame: the hit entry under the pointer plus the
    /// `0x1403` confirm trigger, exactly like the title panel's `0x409f11`
    /// model. The c-bar keys are tested over the stacked decoded extents; the
    /// b rows over their native `(0xe, 0xf + i*0x31)` positions and only
    /// while `ground+0x47606+i` shows them.
    pub fn poll(&self, ground: &Ground, input: &InputState) -> Option<OfficeHit> {
        if input.trg() & WAIT_TRG_MASK == 0 {
            return None;
        }
        let (x, y) = input.mouse();
        for entry in &self.bar {
            let inside = x >= entry.extent.x
                && y >= entry.extent.y
                && x < entry.extent.x.saturating_add(entry.extent.width as i32)
                && y < entry.extent.y.saturating_add(entry.extent.height as i32);
            if inside {
                return Some(OfficeHit::Key(entry.key));
            }
        }
        for (index, entry) in self.entries.iter().take(OFFICE_BAR_ROWS).enumerate() {
            if !ground.bar_visible(index) {
                continue;
            }
            let rect = Rect {
                x: OFFICE_BAR_X,
                y: OFFICE_BAR_Y.saturating_add((index as i32).saturating_mul(OFFICE_BAR_STEP)),
                width: entry.extent.width,
                height: entry.extent.height,
            };
            let inside = x >= rect.x
                && y >= rect.y
                && x < rect.x.saturating_add(rect.width as i32)
                && y < rect.y.saturating_add(rect.height as i32);
            if inside {
                return Some(OfficeHit::Bar(index));
            }
        }
        None
    }

    /// Rebuild a snapshot's Office task; `vm::Machine::restore` validated it.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn from_parts(
        phase: OfficePhase,
        territory: u32,
        entries: Vec<OfficeEntry>,
        missing: Vec<String>,
        bar: Vec<OfficeBarEntry>,
        bar_missing: Vec<String>,
        save: Option<SaveTask>,
        system: Option<SystemWndTask>,
        opened: bool,
    ) -> Self {
        Self {
            phase,
            territory,
            entries,
            missing,
            bar,
            bar_missing,
            save,
            system,
            opened,
        }
    }
}

/// Which `0x421b10` window a slot key opens (`arg != 0` the save window reading
/// `'c'`, `arg == 0` the load window reading `'b'`, `0x421be2`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SaveMode {
    /// `sav_c*`: the save window.
    Save,
    /// `sav_b*`: the load window.
    Load,
}

impl SaveMode {
    /// The `%c` half of `sav_%c%02d`.
    pub fn letter(self) -> char {
        match self {
            Self::Save => 'c',
            Self::Load => 'b',
        }
    }

    pub fn native(self) -> &'static str {
        match self {
            Self::Save => "GameSave 0x421b10(1)",
            Self::Load => "GameSave 0x421b10(0)",
        }
    }

    /// Snapshot code (1..=2).
    pub fn code(self) -> u8 {
        match self {
            Self::Save => 1,
            Self::Load => 2,
        }
    }

    pub fn from_code(code: u8) -> Option<Self> {
        match code {
            1 => Some(Self::Save),
            2 => Some(Self::Load),
            _ => None,
        }
    }
}

/// `_AgsKeyTrg & 0x1002` (`0x42275f`): the right button or Esc returns the
/// `GameSave` window (`0x4244b2` is the same mask for `SystemWnd`). Touch
/// delivers neither key, so the adapter keeps the native mask only and names
/// the gap when a window opens (03.15 gate: the trade-off is named in-leaf).
pub const SAVE_RETURN_MASK: u64 = 0x1002;

/// `_AgsSpritePossSet(sav_%c11)` (`0x421e59`): the ten row sprites sit at
/// `(0x142, i*0x2b + 0x2a)`. The frames are 312×132, so they overlap and the
/// row stride is the only decoded row geometry: the adapter's touch band is
/// one stride tall and as wide as the decoded frame.
pub const SAVE_SLOT_X: i32 = 0x142;
pub const SAVE_SLOT_Y: i32 = 0x2a;
pub const SAVE_SLOT_STEP: i32 = 0x2b;
/// Model positions of the window's remaining sprites (native `EntrySp`
/// auto-placement ❓): the `sav_a00`/`sav_a01` title pair, the `sav_%c12`
/// confirm key and the `sav_%c00` background.
pub const SAVE_TITLE_A: (i32, i32) = (0, 0);
pub const SAVE_TITLE_B: (i32, i32) = (120, 0);
pub const SAVE_FOOTER: (i32, i32) = (500, 390);

/// Where one decoded `GameSave` sprite is published.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SaveSpot {
    Title(i32),
    Background,
    /// `sav_%c12` (`0x444d4`, button id 0x14 save / 0x15 load).
    Confirm,
    /// `sav_%c01..c10` (`work+0x444f4`): the ten page tabs; a hit stores its
    /// index in `ground+0x34` (`0x4227c6`).
    Tab(usize),
    /// The ten `sav_%c11` row frames (`work+0x4451c`), at `(0x142, 0x2a + i*0x2b)`.
    Row(usize),
}

impl SaveSpot {
    fn model_position(self) -> (i32, i32) {
        match self {
            Self::Title(0) => SAVE_TITLE_A,
            Self::Title(_) => SAVE_TITLE_B,
            Self::Background => (0, 0),
            Self::Confirm => SAVE_FOOTER,
            // The tab and row positions are computed in the publishing loop:
            // tabs stack along the top edge, rows use the static `0x421e59`
            // positions.
            Self::Tab(_) | Self::Row(_) => (0, 0),
        }
    }

    fn z(self) -> i32 {
        match self {
            Self::Background => 20,
            Self::Tab(_) | Self::Row(_) => 21,
            Self::Title(_) | Self::Confirm => 22,
        }
    }
}

/// One frame's outcome of the `GameSave` window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SaveTick {
    /// The window keeps the frame.
    Waiting,
    /// `_AgsKeyTrg & 0x1002`: the window returns.
    Return,
    /// A save confirm wrote a slot (`0x4228ec`).
    Saved { slot: u8 },
    /// A load confirm: `0x4228af` copies this block back into
    /// `ground+0x33a0`, frees the script tasks and runs `GameStart(0)`.
    Load { block: Vec<u8> },
}

/// The `0x421b10` `GameSave` window.
///
/// The window decodes its sprites through the shared `aoi/iph` decoder (a
/// missing entry fails by name before any node is published, so a window is
/// never half drawn), keeps the `0x421f23` page/row/selected state and drives
/// the slot files through [`crate::save::SlotContainer`] over
/// `HostServices::storage(client)`.
///
/// The ten `sav_%c01..c10` tabs page the hundred slots: a tab hit stores its
/// index in `ground+0x34` (`0x4227c6`) and a row press selects
/// `page*10 + row` (`0x422354`), which is the `dragon%02d.dat` number
/// `0x4228ec` writes. A pointer press on a row selects it, a second press
/// confirms; the `+0x444d4`/`+0x444d0` key bindings (ids `0x14`/`0x15`/`0x16`)
/// are not mapped beyond that.
pub struct SaveTask {
    mode: SaveMode,
    /// `work+4`: the page cache; `0x421f23` reloads it from `ground+0x34`.
    page: u8,
    /// `work+8`: the page-local row the last press hit, -1 before any.
    slot: Option<u8>,
    /// `work+0xc`: the selected slot, `page*10 + row` (`0x422321`), -2 before
    /// any selection.
    selected: i8,
    /// `work+0x10 .. work+0x74`: one byte per slot (`0` unprobed, the native
    /// file probe leaves `1`/`-1`; the adapter keeps existence only).
    occupancy: [bool; crate::save::SLOT_TOTAL],
    /// `work+0x78`: the `0x44450`-byte block a load confirm copies back. The
    /// page -1 step seeds it with the live ground block; selecting an occupied
    /// slot in the load window replaces it with the file's block.
    snapshot: Vec<u8>,
    /// The ten row touch bands: the static `0x421e59` positions, the stride
    /// tall and as wide as the decoded `sav_%c11` frame.
    slots: Vec<Rect>,
    /// The ten page tabs `sav_%c01..c10` (`work+0x444f4`), stacked in creation
    /// order along the top edge. The native `EntrySp` placement is not
    /// decoded; this is the adapter's model (`0x4227c6` fixes the hit target,
    /// not the geometry).
    tabs: Vec<Rect>,
    /// Scene ids of the published sprites, removed at teardown.
    visuals: Vec<u32>,
}

impl SaveTask {
    /// `0x421b10`: decode every required sprite, publish the window and probe
    /// the hundred occupancy bytes.
    ///
    /// `sav_a00`/`sav_a01` (the close and delete keys), the background, the
    /// `sav_%c12` confirm key, the ten page tabs `sav_%c01..c10` and ten
    /// copies of the `sav_%c11` row frame are required: the copy must carry
    /// them or the window fails by name (never an empty window). Each read
    /// goes through `read_entry_candidates`, so both the gate text's bare
    /// spelling and the retail archive's `.iph` spelling resolve; only when
    /// neither exists does the failure name the design-gate entry. The
    /// `ground.save_page()` value is the `work+4` page (`0x421f23` reads
    /// `ground+0x34`); a page outside the ten-page table fails by name.
    pub fn open(
        host: &mut dyn HostServices,
        client: ClientId,
        mount: &Mount,
        mode: SaveMode,
        page: u32,
        live_block: Vec<u8>,
        next_visual: &mut u32,
    ) -> Result<Self> {
        ensure!(
            (page as usize) < crate::save::SLOT_PAGES,
            "0x421f23: ground+0x34 carries page {page}; the window holds {} pages",
            crate::save::SLOT_PAGES
        );
        ensure!(
            live_block.len() == crate::save::GROUND_BLOCK_LEN,
            "the page -1 snapshot takes the 0x44450 ground block, not {} bytes",
            live_block.len()
        );
        let letter = mode.letter();
        let mut wanted: Vec<(String, SaveSpot)> = vec![
            ("sav_a00".to_string(), SaveSpot::Title(0)),
            ("sav_a01".to_string(), SaveSpot::Title(1)),
            (format!("sav_{letter}00"), SaveSpot::Background),
            (format!("sav_{letter}12"), SaveSpot::Confirm),
        ];
        for tab in 0..crate::save::SLOT_PAGES {
            wanted.push((format!("sav_{letter}{:02}", tab + 1), SaveSpot::Tab(tab)));
        }
        for row in 0..crate::save::SLOT_SLOTS {
            wanted.push((format!("sav_{letter}11"), SaveSpot::Row(row)));
        }
        // Decode before publishing anything: a missing or undecodable entry
        // fails the whole window by name, never a half-drawn frame.
        let mut decoded = Vec::with_capacity(wanted.len());
        for (entry, spot) in wanted {
            let Some((resolved, bytes)) = read_entry_candidates(mount, &entry) else {
                bail!("{} window entry {entry}", mode.native());
            };
            let asset = mount
                .asset_path(&resolved)
                .with_context(|| format!("{} window asset {resolved}", mode.native()))?;
            let surface = crate::media::load_image(&resolved, &bytes)
                .with_context(|| format!("{} window entry {resolved}", mode.native()))?;
            ensure!(
                surface.width > 0 && surface.height > 0,
                "{} window entry {resolved} decoded to an empty surface",
                mode.native()
            );
            decoded.push((resolved, asset, surface.width, surface.height, spot));
        }
        let mut visuals = Vec::with_capacity(decoded.len());
        let mut slots = Vec::with_capacity(crate::save::SLOT_SLOTS);
        let mut tabs = Vec::with_capacity(crate::save::SLOT_PAGES);
        let mut tab_x = 0i32;
        for (_, asset, width, height, spot) in decoded {
            let (x, y) = match spot {
                // The tabs stack in creation order along the top edge.
                SaveSpot::Tab(_) => {
                    let x = tab_x;
                    tab_x = tab_x.saturating_add(width as i32);
                    (x, 0)
                }
                SaveSpot::Row(row) => (
                    SAVE_SLOT_X,
                    SAVE_SLOT_Y.saturating_add((row as i32).saturating_mul(SAVE_SLOT_STEP)),
                ),
                _ => spot.model_position(),
            };
            let id = *next_visual;
            *next_visual += 1;
            let node = VisualNode {
                z: spot.z(),
                visual: Visual::Sprite(Sprite {
                    asset,
                    bounds: Rect {
                        x,
                        y,
                        width,
                        height,
                    },
                    tint: Color([255, 255, 255, 255]),
                }),
            };
            host.submit(client, &[Command::PutVisual { id, node }])?;
            visuals.push(id);
            match spot {
                SaveSpot::Tab(_) => tabs.push(Rect {
                    x,
                    y,
                    width,
                    height,
                }),
                SaveSpot::Row(_) => slots.push(Rect {
                    x,
                    y,
                    width,
                    // The 312×132 frames overlap; one stride is the touch band.
                    height: SAVE_SLOT_STEP.unsigned_abs(),
                }),
                _ => {}
            }
        }
        // `0x4228ec`/`0x408f3f` address `dragon.sav\dragon%02d.dat` with
        // `work+0xc = page*10 + row`; the occupancy bytes are the file
        // existence in the save namespace with the read-only mount as
        // fallback (`work+0x10+i2`).
        let storage = host.storage(client).ok();
        let mut occupancy = [false; crate::save::SLOT_TOTAL];
        for (slot, occupied) in occupancy.iter_mut().enumerate() {
            let path = crate::save::slot_path(slot)?;
            let in_storage = storage
                .as_ref()
                .is_some_and(|storage| storage.read(&path).is_ok());
            *occupied = in_storage || mount.read(path.relative()).is_ok();
        }
        host.append_log(
            client,
            "aoi save: the window returns on _AgsKeyTrg & 0x1002 (right button/Esc); the host \
             maps ESC and the touch back gesture (MOUSE_RIGHT) onto those AGS bits",
        )?;
        Ok(Self {
            mode,
            page: page as u8,
            slot: None,
            selected: -2,
            occupancy,
            snapshot: live_block,
            slots,
            tabs,
            visuals,
        })
    }

    pub fn mode(&self) -> SaveMode {
        self.mode
    }

    /// `work+4`: the page the refresh reads from `ground+0x34`.
    pub fn page(&self) -> u8 {
        self.page
    }

    /// `work+8`: the page-local row the last press hit.
    pub fn slot(&self) -> Option<u8> {
        self.slot
    }

    /// `work+0xc`: the selected slot, `page*10 + row`, -2 before a selection.
    pub fn selected(&self) -> i8 {
        self.selected
    }

    /// `work+0x10+i2`: whether slot `page*10 + row` exists.
    pub fn occupancy(&self) -> &[bool; crate::save::SLOT_TOTAL] {
        &self.occupancy
    }

    /// `work+0x78`: the staged `0x44450` block.
    pub fn snapshot(&self) -> &[u8] {
        &self.snapshot
    }

    /// The ten row touch bands (`0x142`, `0x2a + i*0x2b`).
    pub fn slots(&self) -> &[Rect] {
        &self.slots
    }

    /// The ten page tabs `sav_%c01..c10` (`work+0x444f4`).
    pub fn tabs(&self) -> &[Rect] {
        &self.tabs
    }

    pub(crate) fn visuals(&self) -> &[u32] {
        &self.visuals
    }

    /// A rectangle hit (`_AoiRectHitPoss`: boundaries included).
    fn hit(rects: &[Rect], x: i32, y: i32) -> Option<usize> {
        rects.iter().position(|rect| {
            x >= rect.x
                && y >= rect.y
                && x < rect.x.saturating_add(rect.width as i32)
                && y < rect.y.saturating_add(rect.height as i32)
        })
    }

    /// One frame of the window: return on `0x1002`; a press on a page tab
    /// selects the page (`0x4227c6` stores it in `ground+0x34`), a press on a
    /// row selects `page*10 + row` (`work+8`, recomputing `work+0xc`), and a
    /// second press confirms that slot.
    ///
    /// A save confirm serialises the live ground block (`0x4228ec` passes
    /// `ground+0x33a0`, not `work+0x78`) and writes the container to the
    /// client save namespace; a load confirm hands the staged block back to
    /// the caller (`0x4228af`).
    pub fn tick(
        &mut self,
        host: &mut dyn HostServices,
        client: ClientId,
        mount: &Mount,
        ground: &mut Ground,
        input: &InputState,
    ) -> Result<SaveTick> {
        if input.trg() & SAVE_RETURN_MASK != 0 {
            return Ok(SaveTick::Return);
        }
        if input.trg() & WAIT_TRG_MASK == 0 {
            return Ok(SaveTick::Waiting);
        }
        let (x, y) = input.mouse();
        if let Some(tab) = Self::hit(&self.tabs, x, y) {
            self.page = tab as u8;
            ground.set_save_page(tab as u32);
            if let Some(row) = self.slot {
                let index = tab * crate::save::SLOT_SLOTS + row as usize;
                self.selected = index as i8;
                if self.mode == SaveMode::Load && self.occupancy[index] {
                    self.snapshot = Self::read_slot(host, client, mount, index)?;
                }
            }
            return Ok(SaveTick::Waiting);
        }
        let Some(row) = Self::hit(&self.slots, x, y) else {
            return Ok(SaveTick::Waiting);
        };
        let index = (self.page as usize) * crate::save::SLOT_SLOTS + row;
        ensure!(
            index < crate::save::SLOT_TOTAL,
            "0x422354: page {} row {row} addresses slot {index}; the ten-page table holds {}",
            self.page,
            crate::save::SLOT_TOTAL
        );
        self.slot = Some(row as u8);
        if usize::try_from(self.selected).ok() != Some(index) {
            self.selected = index as i8;
            if self.mode == SaveMode::Load && self.occupancy[index] {
                self.snapshot = Self::read_slot(host, client, mount, index)?;
            }
            return Ok(SaveTick::Waiting);
        }
        if self.mode == SaveMode::Load {
            ensure!(
                self.occupancy[index],
                "0x422405: slot {index} is empty; nothing is staged for 0x4228af"
            );
            return Ok(SaveTick::Load {
                block: self.snapshot.clone(),
            });
        }
        let block = ground
            .to_block()
            .context("0x4228ec: serialise the 0x44450 ground block")?;
        let file = crate::save::SlotContainer::encode(&block)
            .context("0x408d60: encode the slot container")?;
        let storage = host.storage(client).map_err(|error| {
            anyhow::anyhow!("0x408d60 needs the client save namespace: {error}")
        })?;
        // The native writes into `dragon.sav`; an existing directory is fine.
        let _ = storage.create_directory(&crate::save::slot_directory()?);
        let path = crate::save::slot_path(index)?;
        storage
            .write_atomic(&path, &file)
            .with_context(|| format!("0x408d60: write slot {index} ({})", path.relative()))?;
        self.occupancy[index] = true;
        Ok(SaveTick::Saved { slot: index as u8 })
    }

    /// `0x422405`: the selected slot's file, the save namespace first and the
    /// read-only mount as fallback; the container must decode to the ground
    /// block.
    fn read_slot(
        host: &mut dyn HostServices,
        client: ClientId,
        mount: &Mount,
        index: usize,
    ) -> Result<Vec<u8>> {
        let path = crate::save::slot_path(index)?;
        let stored = host
            .storage(client)
            .ok()
            .and_then(|storage| storage.read(&path).ok());
        let file = match stored {
            Some(bytes) => bytes,
            None => mount.read(path.relative()).with_context(|| {
                format!(
                    "0x408f3f: slot {index} ({}) is in neither the save namespace nor the \
                     read-only mount",
                    path.relative()
                )
            })?,
        };
        let slot = crate::save::SlotContainer::decode(&file)
            .with_context(|| format!("0x408f3f: slot {index}"))?;
        Ok(slot.ground().to_vec())
    }

    /// Teardown: the window's sprites leave the scene.
    pub fn close(self, host: &mut dyn HostServices, client: ClientId) -> Result<()> {
        if self.visuals.is_empty() {
            return Ok(());
        }
        let batch: Vec<Command> = self
            .visuals
            .iter()
            .map(|id| Command::RemoveVisual { id: *id })
            .collect();
        Ok(host.submit(client, &batch)?)
    }

    /// Rebuild a snapshot's window; `vm::Machine::restore` validated it.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn from_parts(
        mode: SaveMode,
        page: u8,
        slot: Option<u8>,
        selected: i8,
        occupancy: [bool; crate::save::SLOT_TOTAL],
        snapshot: Vec<u8>,
        slots: Vec<Rect>,
        tabs: Vec<Rect>,
        visuals: Vec<u32>,
    ) -> Self {
        Self {
            mode,
            page,
            slot,
            selected,
            occupancy,
            snapshot,
            slots,
            tabs,
            visuals,
        }
    }
}

/// `0x424013` `SystemWnd`: the sound-settings window the `ofc_c00` key opens.
///
/// This leaf implements the entry, the first frame and the decoded per-item
/// poll: the init `0x424066` creates `sys_a00` (640×480, required),
/// `sys_b00..b25`, `sys_c00..c02` (222×135) and `sys_d00..d02` (58×464).
/// Entries resolve through `read_entry_candidates`: the bare gate spelling,
/// then the retail `.iph` spelling; the optional `sys_b/c/d` entries stay
/// named omissions when neither exists. Its return is `_AgsKeyTrg & 0x1002`
/// (`0x4244b2`; the same handler frees the three exit sprites).
///
/// The poll `0x424794`..`0x424dd9` carries:
///
/// * the three exit sprites `sys_c00`/`sys_c01`/`sys_c02` (`work+0x80`/
///   `+0x84`/`+0x88`): a plain close, the `0x44958c` return-to-title confirmation
///   question (Office-opened windows only; a title-opened one closes at
///   `0x424fbd`) and the `0x4495a4` end-game confirmation question whose answer
///   runs `_AgsexSystemEnd`;
/// * the sound items: `_AgsSoundBgmGet/Set(0..2)` source tabs
///   (`0x424794`..`0x424912`), `_AgsSoundBgmVolumeGet/Set(-1, v)`
///   (`0x42493c`..`0x424aab`, the `0x42498a` clamp is `0..=0xf`),
///   `_AgsSoundWavePlayPermitOn/Off` SE/voice switches
///   (`0x424aab`..`0x424ddf`) and `_AgsSoundWaveVolumeGet/Set` on the
///   `0x80000002` (SE) and `0x80000001` (voice) groups, all rendered through
///   the `sys_d00..d02` slider handles.
pub const SYSTEM_BACKGROUND: &str = "sys_a00";
pub const SYSTEM_B_SIZE: usize = 26;
pub const SYSTEM_C_SIZE: usize = 3;
pub const SYSTEM_D_SIZE: usize = 3;

/// Which `0x424013(arg)` entry opened the window: `arg != 0` is the Office
/// (`work+0x2c`, `0x41fcf6`) and message-window (`0x40801e`) key; `arg == 0`
/// the title poll's `+0x0c` entry (`0x40a209`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SystemMode {
    Title,
    Office,
}

impl SystemMode {
    pub fn native(self) -> &'static str {
        match self {
            Self::Title => "SystemWnd 0x424013(0)",
            Self::Office => "SystemWnd 0x424013(1)",
        }
    }

    pub fn code(self) -> u8 {
        match self {
            Self::Title => 0,
            Self::Office => 1,
        }
    }

    pub fn from_code(code: u8) -> Option<Self> {
        match code {
            0 => Some(Self::Title),
            1 => Some(Self::Office),
            _ => None,
        }
    }
}

/// The three exit sprites the `0x4241a0`..`0x424296` init binds
/// (`work+0x80`/`+0x84`/`+0x88`, button ids 0xe2/0xe3/0xe4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SystemExit {
    /// `sys_c00`: `_AgsTaskFree` (`0x424f81`).
    Close,
    /// `sys_c01`: title-opened windows close (`0x424fbd`); Office-opened
    /// windows ask the `0x44958c` question and the confirmed answer calls
    /// `_AgsTaskFreeChildAll(0)` (`0x425032`).
    TitleExit,
    /// `sys_c02`: the `0x4495a4` question; the confirmed answer calls
    /// `_AgsexSystemEnd` (`0x425006`).
    EndGame,
}

impl SystemExit {
    pub fn code(self) -> u8 {
        match self {
            Self::Close => 1,
            Self::TitleExit => 2,
            Self::EndGame => 3,
        }
    }

    pub fn from_code(code: u8) -> Option<Self> {
        match code {
            1 => Some(Self::Close),
            2 => Some(Self::TitleExit),
            3 => Some(Self::EndGame),
            _ => None,
        }
    }
}

/// The three exit sprites, in creation order (`0x4241a0`..).
pub const SYSTEM_EXITS: [(&str, SystemExit); 3] = [
    ("sys_c00", SystemExit::Close),
    ("sys_c01", SystemExit::TitleExit),
    ("sys_c02", SystemExit::EndGame),
];

/// One frame's outcome of the `SystemWnd` window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SystemTick {
    /// The window keeps the frame.
    Waiting,
    /// The close key or `_AgsKeyTrg & 0x1002`: the window returns.
    Close,
    /// `sys_c01` on an Office-opened window, question confirmed: the native
    /// runs `_AgsTaskFreeChildAll(0)`; the adapter ends the game session and
    /// re-enters the title chain (named model, see `Machine::return_to_title`).
    ReturnTitle,
    /// `sys_c02`, question confirmed: `_AgsexSystemEnd` ends the session.
    EndGame,
}

/// One opened `SystemWnd` frame.
pub struct SystemWndTask {
    mode: SystemMode,
    visuals: Vec<u32>,
    /// The three exit sprites, stacked in creation order from the origin (the
    /// native `EntrySp` placement is not decoded; this is the adapter's
    /// touch model).
    exits: Vec<(SystemExit, Rect)>,
    /// `_AgsSoundBgmVolumeGet(-1)` (`0x42493c`), 0..=0xf. The host exposes no
    /// volume getter, so a fresh window starts at the maximum and a save
    /// snapshot carries the value it applied.
    bgm_volume: u8,
    /// `_AgsSoundWaveVolumeGet(0x80000002)` (`0x424b82`), 0..=0xf.
    se_volume: u8,
}

/// The proven volume items of the `0x424794`..`0x424dd9` poll, as
/// `(code, native reader/writer, shared channel)`. The BGM track runs on
/// channel 0 and wave audio on channel 1 in this adapter (`0x41`/`0x42`), so
/// the BGM and SE sliders map onto the shared `Command::SetAudioGain`; the
/// voice group (`0x80000001`) has no second wave channel here and stays
/// named.
pub const SYSTEM_VOLUME_ITEMS: [(u32, &str, u32); 2] = [
    (
        0,
        "_AgsSoundBgmVolumeGet/Set(-1)",
        0,
    ),
    (
        1,
        "_AgsSoundWaveVolumeGet/Set(0x80000002)",
        1,
    ),
];

impl SystemWndTask {
    pub fn open(
        host: &mut dyn HostServices,
        client: ClientId,
        mount: &Mount,
        mode: SystemMode,
        next_visual: &mut u32,
    ) -> Result<Self> {
        let mut wanted: Vec<String> = vec![SYSTEM_BACKGROUND.to_string()];
        for index in 0..SYSTEM_B_SIZE {
            wanted.push(format!("sys_b{index:02}"));
        }
        for index in 0..SYSTEM_C_SIZE {
            wanted.push(format!("sys_c{index:02}"));
        }
        for index in 0..SYSTEM_D_SIZE {
            wanted.push(format!("sys_d{index:02}"));
        }
        let Some((resolved, bytes)) = read_entry_candidates(mount, SYSTEM_BACKGROUND) else {
            bail!("SystemWnd background {SYSTEM_BACKGROUND}");
        };
        let asset = mount
            .asset_path(&resolved)
            .with_context(|| format!("SystemWnd asset {resolved}"))?;
        let surface = crate::media::load_image(&resolved, &bytes)
            .with_context(|| format!("SystemWnd background {resolved}"))?;
        ensure!(
            surface.width > 0 && surface.height > 0,
            "SystemWnd background {resolved} decoded to an empty surface"
        );
        let id = *next_visual;
        *next_visual += 1;
        let node = VisualNode {
            z: 30,
            visual: Visual::Sprite(Sprite {
                asset,
                bounds: Rect {
                    x: 0,
                    y: 0,
                    width: surface.width,
                    height: surface.height,
                },
                tint: Color([255, 255, 255, 255]),
            }),
        };
        host.submit(client, &[Command::PutVisual { id, node }])?;
        let mut visuals = vec![id];
        let mut exits = Vec::with_capacity(SYSTEM_EXITS.len());
        let mut exit_y = 0i32;
        let mut missing = Vec::new();
        for entry in &wanted[1..] {
            let Some((resolved, bytes)) = read_entry_candidates(mount, entry) else {
                missing.push(entry.clone());
                continue;
            };
            let asset = mount
                .asset_path(&resolved)
                .with_context(|| format!("SystemWnd asset {resolved}"))?;
            let surface = crate::media::load_image(&resolved, &bytes)
                .with_context(|| format!("SystemWnd entry {resolved}"))?;
            let exit = SYSTEM_EXITS
                .iter()
                .find(|(stem, _)| **stem == *entry)
                .map(|(_, exit)| *exit);
            // The three c keys stack in creation order from the origin (the
            // native rectangles are the undecoded `EntrySp` placement); the
            // other entries keep the origin.
            let (x, y) = match exit {
                Some(_) => {
                    let y = exit_y;
                    exit_y = exit_y.saturating_add(surface.height as i32);
                    (0, y)
                }
                None => (0, 0),
            };
            let id = *next_visual;
            *next_visual += 1;
            let node = VisualNode {
                z: 31,
                visual: Visual::Sprite(Sprite {
                    asset,
                    bounds: Rect {
                        x,
                        y,
                        width: surface.width,
                        height: surface.height,
                    },
                    tint: Color([255, 255, 255, 255]),
                }),
            };
            host.submit(client, &[Command::PutVisual { id, node }])?;
            visuals.push(id);
            if let Some(exit) = exit {
                exits.push((
                    exit,
                    Rect {
                        x,
                        y,
                        width: surface.width,
                        height: surface.height,
                    },
                ));
            }
        }
        if !missing.is_empty() {
            log::warn!(
                "aoi system: the copy does not carry {} of the {} sys_b/c/d entries",
                missing.len(),
                wanted.len() - 1
            );
        }
        log::warn!(
            "aoi system: the sys_b00..b25 switches and the sys_d00..d02 sliders are decoded \
             (0x424794..0x424dd9) but only the BGM/SE volume items map onto shared channels; \
             the source tabs and the SE/voice permits stay named"
        );
        Ok(Self {
            mode,
            visuals,
            exits,
            bgm_volume: 0x0f,
            se_volume: 0x0f,
        })
    }

    pub fn mode(&self) -> SystemMode {
        self.mode
    }

    /// The exit sprites this copy carries, with their touch rectangles.
    pub fn exits(&self) -> &[(SystemExit, Rect)] {
        &self.exits
    }

    /// The applied BGM / SE volumes, each 0..=0xf.
    pub fn volumes(&self) -> (u8, u8) {
        (self.bgm_volume, self.se_volume)
    }

    /// Apply one proven volume item: `0x42498a` clamps to `0..=0xf` and the
    /// native `_AgsSoundBgmVolumeSet(-1, v)` / `_AgsSoundWaveVolumeSet(group,
    /// v)` set the mixer level. The adapter maps the level onto the shared
    /// `Command::SetAudioGain` of the item's channel with
    /// `gain_milli = v * 1000 / 0xf` (linear; the native mixer curve is not
    /// decoded). An unknown option code fails by name.
    pub fn set_sound_option(
        &mut self,
        host: &mut dyn HostServices,
        client: ClientId,
        code: u32,
        value: u32,
    ) -> Result<u16> {
        let Some((_, native, channel)) = SYSTEM_VOLUME_ITEMS
            .iter()
            .find(|(known, _, _)| *known == code)
        else {
            bail!(
                "0x424794: sound option code {code} is not modelled; the poll's volume items \
                 are {} ({}) and {} ({})",
                SYSTEM_VOLUME_ITEMS[0].0,
                SYSTEM_VOLUME_ITEMS[0].1,
                SYSTEM_VOLUME_ITEMS[1].0,
                SYSTEM_VOLUME_ITEMS[1].1
            );
        };
        let _ = native;
        // `0x42498a`: `_AoiMathLimit(0, 0xf, value)`.
        let level = value.min(0x0f) as u8;
        match code {
            0 => self.bgm_volume = level,
            _ => self.se_volume = level,
        }
        let gain_milli = u16::from(level) * 1000 / 0x0f;
        host.submit(
            client,
            &[Command::SetAudioGain {
                channel: *channel,
                gain_milli,
            }],
        )?;
        Ok(gain_milli)
    }

    /// One frame of the window: `_AgsKeyTrg & 0x1002` or the `sys_c00` close
    /// key closes it; `sys_c01`/`sys_c02` return their confirmed outcome.
    ///
    /// Both questions are native message-box tasks (`0x420630`; text
    /// `0x44958c`/`0x4495a4`, answer through `_AgsTaskCchildMsg`); the adapter
    /// takes the button press as the confirmed answer and names that model.
    pub fn tick(&self, input: &InputState) -> SystemTick {
        if input.trg() & SAVE_RETURN_MASK != 0 {
            return SystemTick::Close;
        }
        if input.trg() & WAIT_TRG_MASK == 0 {
            return SystemTick::Waiting;
        }
        let (x, y) = input.mouse();
        let Some(exit) = self
            .exits
            .iter()
            .find(|(_, rect)| {
                x >= rect.x
                    && y >= rect.y
                    && x < rect.x.saturating_add(rect.width as i32)
                    && y < rect.y.saturating_add(rect.height as i32)
            })
            .map(|(exit, _)| *exit)
        else {
            return SystemTick::Waiting;
        };
        match exit {
            SystemExit::Close => SystemTick::Close,
            // `0x424f95`: only an Office-opened window asks; `0x424fbd` frees
            // a title-opened one directly.
            SystemExit::TitleExit if self.mode == SystemMode::Office => SystemTick::ReturnTitle,
            SystemExit::TitleExit => SystemTick::Close,
            SystemExit::EndGame => SystemTick::EndGame,
        }
    }

    pub(crate) fn visuals(&self) -> &[u32] {
        &self.visuals
    }

    pub fn close(self, host: &mut dyn HostServices, client: ClientId) -> Result<()> {
        if self.visuals.is_empty() {
            return Ok(());
        }
        let batch: Vec<Command> = self
            .visuals
            .iter()
            .map(|id| Command::RemoveVisual { id: *id })
            .collect();
        Ok(host.submit(client, &batch)?)
    }

    pub(crate) fn from_parts(
        mode: SystemMode,
        exits: Vec<(SystemExit, Rect)>,
        bgm_volume: u8,
        se_volume: u8,
        visuals: Vec<u32>,
    ) -> Self {
        Self {
            mode,
            visuals,
            exits,
            bgm_volume,
            se_volume,
        }
    }
}

/// `MessageWnd` confirmation masks (`0x407dd0`): `_AgsKeyTrg & 0x1403` or
/// `_AgsKeyCnt & 0x1002` closes the window (03.13 design gate §5).
pub const MESSAGE_TRG_MASK: u64 = 0x1403;
pub const MESSAGE_CNT_MASK: u64 = 0x1002;
/// `0x408484`–`0x4084aa`: the normal close accepts `_AgsKeyTrg & 0x401`
/// (left/Enter) or a held skip key — `_AgsKeyCnt & 0x2000` (Ctrl) and
/// `_AgsKeyCnt & 0x2` (right button). This is the whole skip mechanism: no
/// separate skip state exists; a held key closes each window as it opens.
pub const MESSAGE_CLOSE_TRG_MASK: u64 = 0x401;
pub const MESSAGE_SKIP_CNT_MASK: u64 = 0x2000;
pub const MESSAGE_SKIP_RIGHT_MASK: u64 = 0x0002;
/// `interp+0x118 >= 0x0a` (`0x403ff1`): the choice table holds ten entries.
pub const CHOICE_LIMIT: usize = 10;

/// AGS rasterizes text through GDI (`CreateFontA`/`ExtTextOutA`) with the
/// the CJK face table at `AGS.dll:0x10027bf8/0x10027c08`; the game ships no
/// font asset. The adapter hands the native face name to the shared text
/// service, which resolves it against the host catalogue — no GDI port. An
/// unbound alias draws with the host default after a logged substitution
/// ([`resolve_message_face`]). Which of the two faces a draw picks is not
/// decoded (03.13 design gate §7).
pub const MESSAGE_FACE: &str = "SimHei";
pub const MESSAGE_FONT_SIZE: u16 = 16;

/// Model geometry for the undecoded `MessageWnd` rectangle (03.13 design gate
/// §7 leaves the five sprites and their extents open): a bottom strip of the
/// 640×480 screen, one 24 px row per buffered line. This is the adapter's
/// model, not the native rectangle.
pub const MESSAGE_LEFT: i32 = 16;
pub const MESSAGE_WIDTH: u32 = 608;
pub const MESSAGE_FIRST_LINE_Y: i32 = 336;
pub const MESSAGE_LINE_HEIGHT: i32 = 24;

/// `OfficeTarget` status strip (`0x420259`/`0x420290`), modelled the same way:
/// the native `_AgsSpriteCreatText` rectangle is not decoded.
pub const STATUS_LEFT: i32 = 16;
pub const STATUS_TOP: i32 = 456;
pub const STATUS_WIDTH: u32 = 608;
pub const STATUS_HEIGHT: u32 = 24;

/// `0x4084cd`–`0x4087be`: the choice rows. The native panel builds
/// `mes_b00.iph` (0x44675c) as the menu sheet and one `mes_b02.iph`
/// (0x44676c) row sprite per label, stacked from a count-derived origin
/// (`0x408533`: `y - count*10`, clamped `0..=0x1e0`), and adds each row with
/// `_MTaskAgsexButtonEntrySp` (`0x408750`). A panel hit on row `i` sends
/// `i` to the parent task (`0x4087e5`: `_AgsTaskPearentMsg(i)`) and frees the
/// window. The adapter publishes the labels as shared-text rows under the
/// decoded-row model below; the native row rectangle is not decoded (the
/// panel hit body stays behind the vtable, 03.11 §7), so each row is
/// `MESSAGE_WIDTH` wide and one line high, stacked under the text.
pub const MESSAGE_LOG_BUTTON: Rect = Rect {
    x: 552,
    y: 312,
    width: 88,
    height: 24,
};

/// `0x401217`: the `LogWnd` task. Init `0x4012a3` slides two `log_a00.iph`
/// copies in over five frames, renders the 500-line ground history in five
/// 100-entry chunks, then polls `0x40191d`/`0x401b19`. Visible window: 20
/// lines (`+0x17b4 = 0x14`), one line per wheel/arrow step, one page per
/// `log_a03` hit (`0x401d7e`/`0x401dbf`: ±`0x14`); `log_a01` closes
/// (`0x401cdd`), and a right/Esc trigger (`0x1002`) forces the close button
/// hit (`0x401bc7`).
pub const LOG_LEFT: i32 = 16;
pub const LOG_TOP: i32 = 24;
pub const LOG_WIDTH: u32 = 608;
pub const LOG_LINE_HEIGHT: u32 = 24;
pub const LOG_VISIBLE_LINES: usize = 20;
/// `0x401d7e`/`0x401dbf`: the `log_a03` page keys scroll `0x14` lines.
pub const LOG_PAGE_STEP: usize = 0x14;

/// Resolve [`MESSAGE_FACE`] against the host catalogue. The game ships no
/// font asset, so an unbound face draws with the host default after a logged
/// substitution; every advance still comes from the shared layout.
fn resolve_message_face(host: &mut dyn HostServices, client: ClientId) -> Result<String> {
    let library = host.font_library(client)?;
    if let Some(alias) = library.resolve_alias(MESSAGE_FACE)? {
        return Ok(alias);
    }
    host.append_log(
        client,
        &format!(
            "Aoi face {MESSAGE_FACE} has no published alias; text draws with the host default face"
        ),
    )?;
    Ok("default".to_string())
}

/// One `0x33` option: the restore address and the two tagged values stored in
/// `interp+0xf0`/`+0x11c`/`+0x144` (three parallel arrays, bound 10).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choice {
    /// The u32 operand: the code address the option resumes at.
    pub address: u32,
    /// `interp+0x11c`, absent → 0.
    pub v2: i32,
    /// `interp+0x144`, absent → 1.
    pub v3: i32,
    /// Option text; `0x33` appends it to the shared buffer with `<u>` markers.
    pub text: String,
}

/// The `MessageWnd` task `0x31` allocates: `0x407af0` with init `0x407d14`,
/// teardown `0x407ca4`, size `0xe4`.
///
/// The window takes the accumulated text buffer, the speaker and voice
/// strings and the `0x33` choice table when it opens; the confirmation masks
/// close it and the script continues at the `0x31` instruction's follower.
pub struct MessageTask {
    /// `code_base + cursor - 1` (`0x403df3`): the interpreter cursor is
    /// already past the opcode, so this is the `0x31` offset. The retail
    /// `pro00` has the `0x31` at `0x18d`, the first option target at `0x18e`
    /// and the fall-through at `0x18e` too, so confirming without a row hit
    /// resumes at the follower — which the parent computes as the clamped
    /// default index 0 (`0x402ff1`).
    restore: u32,
    /// The script frame whose interpreter executed the `0x31`/`0x33`
    /// (`_AgsTaskAllocChild`'s parent link). Both addresses above are offsets
    /// in *that* script's code section, so the confirmation cursor write
    /// (`0x403006`) rewrites that frame. A script the `Office` second frame
    /// opens while the window waits (`0x41f74d`'s numeric slot) is pushed on
    /// top of it and must not receive the option address.
    owner: usize,
    /// `ground+0x47601`, "the text is displayed": the adapter renders the
    /// whole buffer at open (no typewriter timing is established until the
    /// `0x408816` speed table is applied), so the first skip/confirm closes
    /// the window.
    displayed: bool,
    /// Scene ids of the published rows (speaker, lines and option labels),
    /// removed at teardown.
    visuals: Vec<u32>,
    /// Buffer markup, `<u>`+line+`\n` segments in native order (`0x403d9d`:
    /// `<u>` then the line then `\n`; the closing `>` seen in the frozen
    /// 03.13 text is the neighbouring failure string, not a tag).
    markup: String,
    /// Display rows (the `<u>` wrappers stripped), for the shared text service.
    lines: Vec<String>,
    speaker: Option<String>,
    voice: Option<String>,
    choices: Vec<Choice>,
    /// Model row rectangles of the `0x33` labels (see `MESSAGE_LOG_BUTTON`
    /// block: native `mes_b02` row rectangles are not decoded).
    option_rows: Vec<Rect>,
}

impl MessageTask {
    /// `0x31`/`0x407af0`: publish the buffered rows through the shared text
    /// service and play the `0x32` voice.
    #[allow(clippy::too_many_arguments)]
    pub fn open(
        host: &mut dyn HostServices,
        client: ClientId,
        mount: &Mount,
        restore: u32,
        owner: usize,
        markup: String,
        lines: Vec<String>,
        speaker: Option<String>,
        voice: Option<String>,
        choices: Vec<Choice>,
        next_visual: &mut u32,
    ) -> Result<Self> {
        let mut rows: Vec<&str> = Vec::with_capacity(lines.len() + 1);
        if let Some(speaker) = &speaker {
            rows.push(speaker);
        }
        rows.extend(lines.iter().map(String::as_str));
        let face = resolve_message_face(host, client)?;
        let mut visuals = Vec::with_capacity(rows.len() + choices.len());
        for (index, row) in rows.iter().enumerate() {
            let id = *next_visual;
            *next_visual += 1;
            let y = MESSAGE_FIRST_LINE_Y
                .saturating_add((index as i32).saturating_mul(MESSAGE_LINE_HEIGHT));
            let node = VisualNode {
                z: 10,
                visual: Visual::Text(TextRun {
                    text: (*row).to_string(),
                    font: face.clone(),
                    size_px: MESSAGE_FONT_SIZE,
                    bounds: Rect {
                        x: MESSAGE_LEFT,
                        y,
                        width: MESSAGE_WIDTH,
                        height: MESSAGE_LINE_HEIGHT as u32,
                    },
                    color: Color([255, 255, 255, 255]),
                    layout_profile: SIMPLE_TEXT_LAYOUT.to_string(),
                }),
            };
            host.submit(client, &[Command::PutVisual { id, node }])?;
            visuals.push(id);
        }
        // `0x4084cd`: the option labels are their own rows, not part of the
        // line buffer (`0x33` appends to `interp`-adjacent buffer `[ebp-0x10]`,
        // `0x30` to `[ebp-0x14]`). The row stack starts under the text rows.
        let mut option_rows = Vec::with_capacity(choices.len());
        for (index, choice) in choices.iter().enumerate() {
            let row = rows.len() as i32 + index as i32;
            let rect = Rect {
                x: MESSAGE_LEFT,
                y: MESSAGE_FIRST_LINE_Y.saturating_add(row.saturating_mul(MESSAGE_LINE_HEIGHT)),
                width: MESSAGE_WIDTH,
                height: MESSAGE_LINE_HEIGHT as u32,
            };
            let id = *next_visual;
            *next_visual += 1;
            let node = VisualNode {
                z: 10,
                visual: Visual::Text(TextRun {
                    text: choice.text.clone(),
                    font: face.clone(),
                    size_px: MESSAGE_FONT_SIZE,
                    bounds: rect,
                    color: Color([255, 230, 120, 255]),
                    layout_profile: SIMPLE_TEXT_LAYOUT.to_string(),
                }),
            };
            host.submit(client, &[Command::PutVisual { id, node }])?;
            visuals.push(id);
            option_rows.push(rect);
        }
        if let Some(voice) = &voice {
            match mount.voice_path(voice) {
                Ok(asset) => host.submit(
                    client,
                    &[Command::PlayAudio {
                        channel: 1,
                        voice: AudioVoice {
                            asset,
                            looping: false,
                            gain_milli: 1000,
                        },
                    }],
                )?,
                Err(error) => log::warn!(
                    "aoi message: voice {voice} does not resolve ({error:#}); the window opens \
                     without it"
                ),
            }
        }
        Ok(Self {
            restore,
            owner,
            displayed: true,
            visuals,
            markup,
            lines,
            speaker,
            voice,
            choices,
            option_rows,
        })
    }

    /// The `0x31` instruction offset the window resumes from.
    pub fn restore(&self) -> u32 {
        self.restore
    }

    /// The script frame that executed the `0x31` (`0x403006`'s `interp`).
    pub fn owner(&self) -> usize {
        self.owner
    }

    /// `ground+0x47601`: the text is fully displayed.
    pub fn displayed(&self) -> bool {
        self.displayed
    }

    /// Buffer markup in native order (`<u>`+line+`</u>` per `0x30`/`0x33`).
    pub fn markup(&self) -> &str {
        &self.markup
    }

    /// Display rows the shared text service received.
    pub fn lines(&self) -> &[String] {
        &self.lines
    }

    pub fn speaker(&self) -> Option<&str> {
        self.speaker.as_deref()
    }

    pub fn voice(&self) -> Option<&str> {
        self.voice.as_deref()
    }

    /// The `0x33` table (three parallel native arrays, model in one row each).
    pub fn choices(&self) -> &[Choice] {
        &self.choices
    }

    /// The model row rectangles the `0x33` labels occupy.
    pub fn option_rows(&self) -> &[Rect] {
        &self.option_rows
    }

    /// `0x4087be`: `_MTaskAgsexButtonRun` returns the row under a left press,
    /// and the matching `work+0x7c[i]` sends the index to the parent.
    pub fn hit_option(&self, input: &InputState) -> Option<usize> {
        if input.trg() & 0x1 == 0 {
            return None;
        }
        let (x, y) = input.mouse();
        self.option_rows.iter().position(|row| {
            x >= row.x
                && y >= row.y
                && x < row.x.saturating_add(row.width as i32)
                && y < row.y.saturating_add(row.height as i32)
        })
    }

    /// The option the parent resumes at. `0x402fe7` clamps `_AgsTaskCchildMsg`
    /// (`0x100195e0` returns 0 when no child message was sent) into
    /// `0..count-1`, so a window closed by confirm/cancel selects index 0.
    pub fn choice(&self, index: usize) -> Option<&Choice> {
        self.choices.get(index)
    }

    /// `0x407f85`/`0x407fe2`: a `work+0x2c` (`mes_a05`) hit opens `LogWnd`
    /// (`0x401217`) on the ground history. The adapter's button extent is a
    /// model (see [`MESSAGE_LOG_BUTTON`]).
    pub fn log_requested(&self, input: &InputState) -> bool {
        if input.trg() & 0x1 == 0 {
            return false;
        }
        let (x, y) = input.mouse();
        x >= MESSAGE_LOG_BUTTON.x
            && y >= MESSAGE_LOG_BUTTON.y
            && x < MESSAGE_LOG_BUTTON
                .x
                .saturating_add(MESSAGE_LOG_BUTTON.width as i32)
            && y < MESSAGE_LOG_BUTTON
                .y
                .saturating_add(MESSAGE_LOG_BUTTON.height as i32)
    }

    pub(crate) fn visuals(&self) -> &[u32] {
        &self.visuals
    }

    /// `0x407dd0`/`0x408484`: a trigger mask (`0x1403`, `0x401`) or a held
    /// close key (`0x1002`, and the skip keys `0x2000` Ctrl / `0x2` right
    /// button) confirms; the `+0x14` gate lock swallows every reading through
    /// [`InputState`].
    pub fn confirmed(&self, input: &InputState) -> bool {
        self.displayed
            && (input.trg() & (MESSAGE_TRG_MASK | MESSAGE_CLOSE_TRG_MASK) != 0
                || input.cnt() & (MESSAGE_CNT_MASK | MESSAGE_SKIP_CNT_MASK
                    | MESSAGE_SKIP_RIGHT_MASK)
                    != 0)
    }

    /// Teardown `0x407ca4`: the window's rows leave the scene.
    pub fn close(self, host: &mut dyn HostServices, client: ClientId) -> Result<()> {
        if self.visuals.is_empty() {
            return Ok(());
        }
        let batch: Vec<Command> = self
            .visuals
            .iter()
            .map(|id| Command::RemoveVisual { id: *id })
            .collect();
        Ok(host.submit(client, &batch)?)
    }

    /// Rebuild a snapshot's window; `vm::Machine::restore` validated it.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn from_parts(
        restore: u32,
        owner: usize,
        displayed: bool,
        visuals: Vec<u32>,
        markup: String,
        lines: Vec<String>,
        speaker: Option<String>,
        voice: Option<String>,
        choices: Vec<Choice>,
    ) -> Self {
        let text_rows = lines.len() + usize::from(speaker.is_some());
        let option_rows = (0..choices.len())
            .map(|index| {
                let row = text_rows as i32 + index as i32;
                Rect {
                    x: MESSAGE_LEFT,
                    y: MESSAGE_FIRST_LINE_Y.saturating_add(row.saturating_mul(MESSAGE_LINE_HEIGHT)),
                    width: MESSAGE_WIDTH,
                    height: MESSAGE_LINE_HEIGHT as u32,
                }
            })
            .collect();
        Self {
            restore,
            owner,
            displayed,
            visuals,
            markup,
            lines,
            speaker,
            voice,
            choices,
            option_rows,
        }
    }
}

/// One `LogWnd` frame's outcome.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogTick {
    /// The window stays up (scrolling or idle).
    Stay,
    /// `0x401bc7`/`0x401cdd`: right/Esc or the close key closed the window.
    Close,
}

/// The `LogWnd` task `0x401217` allocates: init `0x4012a3`, teardown
/// `0x401253`, size `0x17c4`.
///
/// The native window renders the session history (`ground+0x3f5ec`+`0x2fe4`
/// in five 100-entry chunks and polls `0x40191d`/`0x401b19`: wheel and the
/// `log_a05`/`log_a06` keys scroll one line, the `log_a03` keys scroll
/// [`LOG_PAGE_STEP`] lines, `log_a04` is the scrollbar handle, `log_a01`
/// closes and a right/Esc trigger forces that close (`0x401bc7`). The
/// `InputFrame` has no wheel channel, so the adapter maps the arrow bits to
/// the one-line keys (UP/DOWN reach them through `vm::ags_button_bits`) and
/// the host page keys to `log_a03`; every step is clamped by
/// `_AgsexScroolBarPoint` (`0x10002f50`: `0..=total-visible`).
pub struct LogWnd {
    lines: Vec<String>,
    top: usize,
    visuals: Vec<u32>,
}

impl LogWnd {
    /// `0x401217(ground+0x3f5ec)`: page the history, top line first.
    pub fn open(
        host: &mut dyn HostServices,
        client: ClientId,
        lines: Vec<String>,
        next_visual: &mut u32,
    ) -> Result<Self> {
        let mut task = Self {
            lines,
            top: 0,
            visuals: Vec::new(),
        };
        task.republish(host, client, next_visual)?;
        Ok(task)
    }

    /// The first visible line (`work+0x17c0`).
    pub fn top(&self) -> usize {
        self.top
    }

    /// The lines the current page shows.
    pub fn visible(&self) -> &[String] {
        let end = self.lines.len().min(self.top.saturating_add(LOG_VISIBLE_LINES));
        &self.lines[self.top.min(end)..end]
    }

    /// The scroll clamp: `_AgsexScroolBarPoint` keeps `0..=total-visible`.
    fn scroll(&mut self, delta: isize) {
        let max = self.lines.len().saturating_sub(LOG_VISIBLE_LINES);
        let top = self.top as isize + delta;
        self.top = top.clamp(0, max as isize) as usize;
    }

    fn republish(
        &mut self,
        host: &mut dyn HostServices,
        client: ClientId,
        next_visual: &mut u32,
    ) -> Result<()> {
        if !self.visuals.is_empty() {
            let batch: Vec<Command> = self
                .visuals
                .drain(..)
                .map(|id| Command::RemoveVisual { id })
                .collect();
            host.submit(client, &batch)?;
        }
        let face = resolve_message_face(host, client)?;
        let rows: Vec<String> = self.visible().to_vec();
        for (index, line) in rows.iter().enumerate() {
            let id = *next_visual;
            *next_visual += 1;
            let node = VisualNode {
                z: 12,
                visual: Visual::Text(TextRun {
                    text: line.clone(),
                    font: face.clone(),
                    size_px: MESSAGE_FONT_SIZE,
                    bounds: Rect {
                        x: LOG_LEFT,
                        y: LOG_TOP.saturating_add((index as i32).saturating_mul(LOG_LINE_HEIGHT as i32)),
                        width: LOG_WIDTH,
                        height: LOG_LINE_HEIGHT,
                    },
                    color: Color([230, 230, 230, 255]),
                    layout_profile: SIMPLE_TEXT_LAYOUT.to_string(),
                }),
            };
            host.submit(client, &[Command::PutVisual { id, node }])?;
            self.visuals.push(id);
        }
        Ok(())
    }

    /// One poll frame (`0x401b19`).
    ///
    /// The native poll reads only the AGS key word: the arrows at `0x10`/
    /// `0x20` are its one-line keys. The page keys are the adapter's mapping
    /// onto the `log_a03` buttons (`InputFrame` has no wheel channel and the
    /// AGS table has no page bits), so `host_pressed` carries the raw host
    /// press word beside the translated block.
    pub fn tick(
        &mut self,
        input: &InputState,
        host_pressed: u64,
        host: &mut dyn HostServices,
        client: ClientId,
        next_visual: &mut u32,
    ) -> Result<LogTick> {
        if input.trg() & MESSAGE_CNT_MASK != 0 {
            return Ok(LogTick::Close);
        }
        let mut delta = 0isize;
        if input.trg() & 0x10 != 0 {
            delta -= 1;
        }
        if input.trg() & 0x20 != 0 {
            delta += 1;
        }
        if host_pressed & crysirror_core::service::buttons::PAGE_UP != 0 {
            delta -= LOG_PAGE_STEP as isize;
        }
        if host_pressed & crysirror_core::service::buttons::PAGE_DOWN != 0 {
            delta += LOG_PAGE_STEP as isize;
        }
        if delta != 0 {
            self.scroll(delta);
            self.republish(host, client, next_visual)?;
        }
        Ok(LogTick::Stay)
    }

    /// `0x401253` teardown: the rows leave the scene.
    pub fn close(self, host: &mut dyn HostServices, client: ClientId) -> Result<()> {
        if self.visuals.is_empty() {
            return Ok(());
        }
        let batch: Vec<Command> = self
            .visuals
            .iter()
            .map(|id| Command::RemoveVisual { id: *id })
            .collect();
        Ok(host.submit(client, &batch)?)
    }

    /// Rebuild a snapshot's window; the caller supplies the stored rows.
    pub(crate) fn from_parts(top: usize, visuals: Vec<u32>, lines: Vec<String>) -> Self {
        let mut task = Self {
            lines,
            top,
            visuals,
        };
        let max = task.lines.len().saturating_sub(LOG_VISIBLE_LINES);
        task.top = task.top.min(max);
        task
    }

    pub(crate) fn visuals(&self) -> &[u32] {
        &self.visuals
    }
}

/// `_AgsTerritoryChangeEffect(0xb, 0xffff)` (`0x100101b8` writes the word pair
/// at `territory+0xd0`/`+0xd2`): the screen transition `0x409d92` and
/// `0x41f1ac` install after painting their territory.
///
/// `_AgsSpriteRun` (`0x1000f22a`) hands a non-zero effect to `0x10011ee0`,
/// which splits `effect` into `10*family + digit` (`0x10011ef4`) and
/// dispatches family `0xa` to `0x10011fe9`. That handler cross-fades the two
/// screens in up to `0xf` strength steps (`0x100120a3`), advancing by the
/// digit's rate — digit 1 (`0xb`) takes rate 2 from the table at
/// `0x10011ff1` — and sleeps the digit's delay between steps (`0x10012158`:
/// `_AgsSleep(0)` until 30 ms elapsed for digit 1). `param 0xffff` runs the
/// fade to completion (`0x10012119` only restarts the fill below 0xffff).
/// The adapter keeps the strength ramp per host frame and paints the
/// territory tint with [`Transition::alpha`]; it does not sleep.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Transition {
    strength: u8,
}

impl Transition {
    /// Decode an effect word. Only family `0xa` digit 1 (`0xb`) is measured;
    /// the other families (`0x14`, `0x1e`, … `0x82`, `0xa0`.., `0x208`..) have
    /// dispatcher targets but no decoded rate/delay rows, so they fail by
    /// name instead of guessing a fade.
    pub fn from_effect(effect: i32, param: u16) -> Result<Self> {
        ensure!(
            effect >= 0,
            "transition effect {effect} is negative; 0x10011ef4 splits the word as 10*family+digit"
        );
        let digit = effect % 10;
        let family = effect - digit;
        ensure!(
            family == 0xa,
            "transition effect {effect:#x} is family {family:#x}; the adapter models family 0xa \
             (0x10011f4f jump table) only"
        );
        ensure!(
            digit == 1,
            "transition effect {effect:#x} takes digit {digit}; only digit 1 (effect 0xb, rate 2, \
             delay 30 ms at 0x10011ff1/0x10012011) is measured"
        );
        let _ = param;
        Ok(Self { strength: 0 })
    }

    /// Restore the ramp position from the frames a title already ran.
    pub fn from_progress(frames: u32) -> Self {
        Self {
            strength: (frames.saturating_mul(u32::from(TRANSITION_RATE)) as u8)
                .min(TRANSITION_MAX_STRENGTH),
        }
    }

    /// `0x1001209a`–`0x100120a3`: strength += rate, stop at `0xf`.
    pub fn step(&mut self) -> bool {
        self.strength = self
            .strength
            .saturating_add(TRANSITION_RATE)
            .min(TRANSITION_MAX_STRENGTH);
        self.finished()
    }

    pub fn finished(&self) -> bool {
        self.strength >= TRANSITION_MAX_STRENGTH
    }

    /// The territory tint alpha for the current strength.
    pub fn alpha(&self) -> u8 {
        (u16::from(self.strength) * 255 / u16::from(TRANSITION_MAX_STRENGTH)) as u8
    }
}

/// `0x10011ff1` rate table row for digit 1.
pub const TRANSITION_RATE: u8 = 2;
/// `0x100120a3`: the strength cap.
pub const TRANSITION_MAX_STRENGTH: u8 = 0xf;


/// `0x420290` (`OfficeTarget`): the `0x81` status message becomes a text
/// sprite. AGS creates it through `_AgsSpriteCreatText` (GDI), which adopt
/// must not port; the adapter publishes a shared-text node under one scene id
/// instead, so a second `0x81` replaces the first.
pub fn publish_status(
    host: &mut dyn HostServices,
    client: ClientId,
    text: &str,
    id: u32,
) -> Result<()> {
    let face = resolve_message_face(host, client)?;
    let node = VisualNode {
        z: 11,
        visual: Visual::Text(TextRun {
            text: text.to_string(),
            font: face,
            size_px: MESSAGE_FONT_SIZE,
            bounds: Rect {
                x: STATUS_LEFT,
                y: STATUS_TOP,
                width: STATUS_WIDTH,
                height: STATUS_HEIGHT,
            },
            color: Color([255, 255, 255, 255]),
            layout_profile: SIMPLE_TEXT_LAYOUT.to_string(),
        }),
    };
    Ok(host.submit(client, &[Command::PutVisual { id, node }])?)
}

/// Decode one title entry through the shared decoder and submit its node.
fn submit_entry(
    host: &mut dyn HostServices,
    mount: &Mount,
    client: ClientId,
    entry: &str,
    x: i32,
    y: i32,
    z: i32,
    id: u32,
) -> Result<(u32, u32)> {
    let bytes = mount
        .read(entry)
        .with_context(|| format!("title entry {entry}"))?;
    let asset = mount
        .asset_path(entry)
        .with_context(|| format!("title asset path {entry}"))?;
    let surface =
        crate::media::load_image(entry, &bytes).with_context(|| format!("title entry {entry}"))?;
    let node = VisualNode {
        z,
        visual: Visual::Sprite(Sprite {
            asset,
            bounds: Rect {
                x,
                y,
                width: surface.width,
                height: surface.height,
            },
            tint: Color([255, 255, 255, 255]),
        }),
    };
    host.submit(client, &[Command::PutVisual { id, node }])?;
    Ok((surface.width, surface.height))
}

/// Capability path from a snapshot's relative spelling (`AOIVMS2` restore).
pub(crate) fn asset_from_relative(relative: &str) -> Result<VfsPath> {
    VfsPath::new(Capability::Asset, relative).with_context(|| format!("asset path {relative}"))
}
