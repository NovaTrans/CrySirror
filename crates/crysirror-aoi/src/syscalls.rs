//! The script-reachable syscall inventory and the shared image draw path.
//!
//! `AGS.dll` exports 198 names. 63 of them are reached from the instruction
//! handlers in `Dragon.exe` (or from the helpers those handlers call), which is
//! the syscall surface a script can actually reach; the other 135 are not
//! reachable from the interpreter. Each entry below carries the import name, the
//! call-site address that proves the handler reaches it, the opcodes that reach
//! it and what CrySirror does with the request.
//!
//! Three contract statuses, so a gap is never mistaken for an implementation:
//!
//! * [`Status::Handled`] — dispatched to a shared service or to modelled
//!   interpreter state;
//! * [`Status::Open`] — a capability gap with no host mapping; the call fails
//!   by name or, when the instruction has an established advance, is captured
//!   as [`Status::Recorded`]: the request and its handler address land in
//!   [`crate::vm::Machine::unmapped`], the instruction advances, and the
//!   machine warns once per opcode — no effect is invented. No inventory entry
//!   keeps the fail-by-name form today: `0xe1` degrades (the movie ends
//!   instantly, [`crate::vm::Machine::degraded`]) and every other gap is
//!   captured;
//! * [`Status::OriginalNoop`] — the retail build itself does nothing here
//!   (debug-only output), so "no effect" is the native behaviour.
//!
//! [`Status::Recorded`] is the captured form of `Open`; it publishes through
//! [`Status::code`] as `Open`, because a capture is not an implementation.
//!
//! The adapter owns no decoder: [`crate::media::load_image`] dispatches to the
//! shared `aoi/iph`/`aoi/agf` decoders in `crysirror-formats-arc`, and this
//! module only resolves the asset through the mount and reports what the shared
//! decoder produced, so a draw syscall can be checked without a GPU.
//!
//! Native position/size operands are *not* interpreted yet: `0x52` passes three
//! integers whose meaning is not established (see `docs/native-api/aoi.md`), so
//! they are recorded verbatim and the surface extent comes from the decoder.

use anyhow::Result;
use crysirror_core::path::VfsPath;
use crysirror_core::state::{Color, Rect, Sprite, Visual, VisualNode};

use crate::archive::Mount;

/// What CrySirror does with one native call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// Dispatched to a shared service or to modelled interpreter state.
    Handled,
    /// Captured form of [`Self::Open`]: the instruction advances and the
    /// request is recorded, but nothing is implemented; publishes as `Open`.
    Recorded,
    /// No host mapping exists; the call fails by name.
    Open,
    /// The retail build itself performs no observable action.
    OriginalNoop,
}

impl Status {
    pub fn code(self) -> &'static str {
        match self {
            Self::Handled => "Handled",
            Self::Recorded => "Open",
            Self::Open => "Open",
            Self::OriginalNoop => "OriginalNoop",
        }
    }
}

/// One `AGS.dll` export the script layer reaches.
#[derive(Clone, Copy, Debug)]
pub struct Call {
    /// Inventory id: the export name without its `@N` decoration.
    pub id: &'static str,
    /// Export name as `AGS.dll` spells it, `@N` arity included.
    pub native: &'static str,
    /// `Dragon.exe` address of a `call [AGS.dll!…]` site proving the reach.
    pub at: u32,
    /// What the native call does.
    pub purpose: &'static str,
    pub status: Status,
    /// CrySirror side, or why there is none.
    pub host: &'static str,
    /// Opcodes that reach it (empty when only a helper outside the instruction
    /// table calls it).
    pub reached: &'static str,
}

const fn call(
    id: &'static str,
    native: &'static str,
    at: u32,
    purpose: &'static str,
    status: Status,
    host: &'static str,
    reached: &'static str,
) -> Call {
    Call {
        id,
        native,
        at,
        purpose,
        status,
        host,
        reached,
    }
}

use Status::{Handled, OriginalNoop, Recorded};

/// Every `AGS.dll` export the instruction handlers reach, in export order.
pub const INVENTORY: &[Call] = &[
    call(
        "AgsDebugWindowPrintf",
        "AgsDebugWindowPrintf",
        0x4040dc,
        "Debug-window message",
        OriginalNoop,
        "debug-only output in the retail build",
        "0x03 0x0a 0x38",
    ),
    call(
        "_AgsDebugIs",
        "_AgsDebugIs@0",
        0x40562d,
        "Debug build query",
        OriginalNoop,
        "the retail build is not a debug build",
        "value dispatcher",
    ),
    call(
        "_AgsDebugWindowCreate",
        "_AgsDebugWindowCreate@16",
        0x401f90,
        "Open the debug window",
        OriginalNoop,
        "debug-only window",
        "",
    ),
    call(
        "_AgsDebugWindowWorkGet",
        "_AgsDebugWindowWorkGet@4",
        0x402c9f,
        "Read the debug window work block",
        OriginalNoop,
        "debug-only state",
        "0x50 0x51",
    ),
    call(
        "_AgsDebugWindowWorkSet",
        "_AgsDebugWindowWorkSet@8",
        0x4028a0,
        "Store the debug window work block",
        OriginalNoop,
        "debug-only state",
        "",
    ),
    call(
        "_AgsFileSystemCreateFile",
        "_AgsFileSystemCreateFile@8",
        0x4024b7,
        "Open a game file",
        Handled,
        "`archive::Mount` over the shared `aoi/vfs` reader",
        "0x38",
    ),
    call(
        "_AgsFileSystemFullPathGet",
        "_AgsFileSystemFullPathGet@12",
        0x407af0,
        "Resolve a game-relative path",
        Recorded,
        "path is recorded with the 0x31 asset task",
        "0x31",
    ),
    call(
        "_AgsFreamCountGet",
        "_AgsFreamCountGet@0",
        0x4051f5,
        "Frame counter",
        Recorded,
        "no host clock tie-in for 0xe3 yet",
        "0xe3",
    ),
    call(
        "_AgsHinstGet",
        "_AgsHinstGet@0",
        0x405fec,
        "Instance handle",
        Recorded,
        "window handle has no VM meaning",
        "0x52 0x53",
    ),
    call(
        "_AgsHwndGet",
        "_AgsHwndGet@0",
        0x405fec,
        "Window handle",
        Recorded,
        "window handle has no VM meaning",
        "0x52 0x53",
    ),
    call(
        "_AgsKeyCnt",
        "_AgsKeyCnt@0",
        0x407af0,
        "Key hold count",
        Handled,
        "`vm::Machine` input block `+0x2c`; the `0x407dd0` MessageWnd confirm and the `+0x14` \
         gate lock read the same word",
        "0x31",
    ),
    call(
        "_AgsKeyTrg",
        "_AgsKeyTrg@0",
        0x41ed84,
        "Key trigger state",
        Handled,
        "`vm::Machine` input block `+0x28`; the `0x407dd0` MessageWnd confirm and the `+0x14` \
         gate lock read the same word",
        "0x31 0x75",
    ),
    call(
        "_AgsKeyWheel",
        "_AgsKeyWheel@0",
        0x407af0,
        "Wheel delta",
        Recorded,
        "`InputFrame` carries no wheel channel; recorded",
        "0x31",
    ),
    call(
        "_AgsSoundBgmPlay",
        "_AgsSoundBgmPlay@4",
        0x40428f,
        "Play a BGM track by number",
        Recorded,
        "track number has no derivable asset path; recorded",
        "0x40",
    ),
    call(
        "_AgsSoundBgmSet",
        "_AgsSoundBgmSet@4",
        0x423a1c,
        "Set the BGM track",
        Recorded,
        "track number has no derivable asset path",
        "0x81",
    ),
    call(
        "_AgsSoundBgmStop",
        "_AgsSoundBgmStop@0",
        0x4042be,
        "Stop BGM",
        Handled,
        "`Command::StopAudio` channel 0",
        "0x41",
    ),
    call(
        "_AgsSoundBgmVolumeGet",
        "_AgsSoundBgmVolumeGet@4",
        0x423a1c,
        "Read BGM volume",
        Recorded,
        "volume state not modelled",
        "0x81",
    ),
    call(
        "_AgsSoundBgmVolumeSet",
        "_AgsSoundBgmVolumeSet@8",
        0x423a1c,
        "Set BGM volume",
        Recorded,
        "`Command::SetAudioGain` exists but the operand meaning is open",
        "0x81",
    ),
    call(
        "_AgsSoundWavePlayFile",
        "_AgsSoundWavePlayFile@8",
        0x4042c9,
        "Play a wave file",
        Handled,
        "`Command::PlayAudio` channel 1 with `se%03d.wav`; the `0x31` MessageWnd plays the \
         `0x32` voice (`!stem` -> `<stem>.aog`) on the same channel",
        "0x31 0x42",
    ),
    call(
        "_AgsSoundWavePlayPermitOff",
        "_AgsSoundWavePlayPermitOff@4",
        0x423a1c,
        "Close the wave play gate",
        Recorded,
        "gate state not modelled",
        "0x81",
    ),
    call(
        "_AgsSoundWavePlayPermitOn",
        "_AgsSoundWavePlayPermitOn@4",
        0x423a1c,
        "Open the wave play gate",
        Recorded,
        "gate state not modelled",
        "0x81",
    ),
    call(
        "_AgsSoundWaveStop",
        "_AgsSoundWaveStop@4",
        0x407af0,
        "Stop a wave channel",
        Recorded,
        "channel ids of the native mixer are not mapped",
        "0x31",
    ),
    call(
        "_AgsSoundWaveVolumeSet",
        "_AgsSoundWaveVolumeSet@8",
        0x423a1c,
        "Set wave volume",
        Recorded,
        "volume state not modelled",
        "0x81",
    ),
    call(
        "_AgsSpriteCreatFile",
        "_AgsSpriteCreatFile@16",
        0x405fec,
        "Create a sprite from a file",
        Handled,
        "shared `aoi/iph` decode through `media::load_image`",
        "0x30 0x31 0x32 0x33 0x52 0x53 0x62 0x66 0x70 0x72 0x73 0x74 0x75 0x76 0x77 0x80 0x81 0xe2",
    ),
    call(
        "_AgsSpriteCreatText",
        "_AgsSpriteCreatText@24",
        0x405fec,
        "Create a sprite from text",
        Recorded,
        "the `0x31` message window publishes shared `Visual::Text` nodes; the native GDI sprite \
         call itself and its dialogue-window caller stay open",
        "0x52 0x53",
    ),
    call(
        "_AgsSpriteDelete",
        "_AgsSpriteDelete@4",
        0x405fec,
        "Delete a sprite",
        Recorded,
        "no retained scene node to remove yet",
        "0x52 0x53",
    ),
    call(
        "_AgsSpriteDeleteLump",
        "_AgsSpriteDeleteLump@8",
        0x405fec,
        "Delete a sprite range",
        Recorded,
        "no retained scene node to remove yet",
        "0x52 0x53",
    ),
    call(
        "_AgsSpriteFullScreen",
        "_AgsSpriteFullScreen@4",
        0x423a1c,
        "Full-screen sprite flag",
        Recorded,
        "flag state not modelled",
        "0x81",
    ),
    call(
        "_AgsSpriteGetInfo",
        "_AgsSpriteGetInfo@8",
        0x405fec,
        "Read sprite bounds",
        Handled,
        "the shared decoder's `ImageSurface` extent",
        "0x52 0x53 0x62 0x74 0x75 0x76 0x77 0xe2",
    ),
    call(
        "_AgsSpritePause",
        "_AgsSpritePause@0",
        0x404608,
        "Pause sprite updates",
        Recorded,
        "no sprite scheduler in this profile",
        "0x55",
    ),
    call(
        "_AgsSpritePossSet",
        "_AgsSpritePossSet@12",
        0x405fec,
        "Set sprite position",
        Recorded,
        "the three 0x52 operands are not interpreted; the node carries the decoded extent",
        "0x52 0x53",
    ),
    call(
        "_AgsSpriteRectangulChange",
        "_AgsSpriteRectangulChange@16",
        0x407af0,
        "Change a sprite rectangle",
        Recorded,
        "rectangle operands open",
        "0x31",
    ),
    call(
        "_AgsSpriteRectangulSet",
        "_AgsSpriteRectangulSet@8",
        0x408859,
        "Set a sprite rectangle",
        Recorded,
        "rectangle operands open",
        "0x31",
    ),
    call(
        "_AgsSpriteViewOff",
        "_AgsSpriteViewOff@4",
        0x408859,
        "Hide a sprite",
        Recorded,
        "no retained scene node to hide yet",
        "0x31",
    ),
    call(
        "_AgsSpriteViewOn",
        "_AgsSpriteViewOn@4",
        0x422def,
        "Show a sprite",
        Recorded,
        "no retained scene node to show yet",
        "0x07 0x31",
    ),
    call(
        "_AgsTaskAllocChild",
        "_AgsTaskAllocChild@20",
        0x402334,
        "Allocate a child task",
        Handled,
        "`vm::Machine` script frame stack",
        "0x38 0x39",
    ),
    call(
        "_AgsTaskCchildMsg",
        "_AgsTaskCchildMsg@0",
        0x402c9f,
        "Child task message",
        Recorded,
        "task messages not modelled",
        "0x50 0x51",
    ),
    call(
        "_AgsTaskChangeNext",
        "_AgsTaskChangeNext@4",
        0x402c9f,
        "Chain the next task",
        Recorded,
        "task chaining not modelled",
        "0x50 0x51",
    ),
    call(
        "_AgsTaskChangeRetrace",
        "_AgsTaskChangeRetrace@4",
        0x402c9f,
        "Retrace the task chain",
        Recorded,
        "task chaining not modelled",
        "0x50 0x51",
    ),
    call(
        "_AgsTaskDiscipleFree",
        "_AgsTaskDiscipleFree@4",
        0x41ed84,
        "Free subordinate tasks",
        Recorded,
        "task tree not modelled",
        "0x75",
    ),
    call(
        "_AgsTaskFree",
        "_AgsTaskFree@0",
        0x405fec,
        "Free the current task",
        Recorded,
        "task tree not modelled",
        "0x52 0x53",
    ),
    call(
        "_AgsTaskFreeChildAll",
        "_AgsTaskFreeChildAll@4",
        0x40513b,
        "Free every child task",
        Handled,
        "`vm::Machine` drops its nested script frames",
        "0xe0",
    ),
    call(
        "_AgsTaskGroundWorkGet",
        "_AgsTaskGroundWorkGet@0",
        0x406c34,
        "Read the ground work block",
        Handled,
        "`archive::Mount` and `vm::Machine` state replace the work block",
        "0x02 0x03 0x0a 0x0b 0x38 0x39",
    ),
    call(
        "_AgsTaskPearentMsg",
        "_AgsTaskPearentMsg@4",
        0x420630,
        "Parent task message",
        Recorded,
        "task messages not modelled",
        "",
    ),
    call(
        "_AgsTerritoryActiveGet",
        "_AgsTerritoryActiveGet@0",
        0x405fec,
        "Read the territory flag",
        Recorded,
        "territory state not modelled",
        "0x50 0x51 0x52 0x53",
    ),
    call(
        "_AgsTerritoryActiveSet",
        "_AgsTerritoryActiveSet@4",
        0x402c9f,
        "Set the territory flag",
        Recorded,
        "territory state not modelled",
        "0x50 0x51",
    ),
    call(
        "_AgsTerritoryChangeBasic",
        "_AgsTerritoryChangeBasic@16",
        0x402c9f,
        "Change a basic territory",
        Recorded,
        "operand meaning open (0x50/0x51)",
        "0x50 0x51",
    ),
    call(
        "_AgsTerritoryChangeEffect",
        "_AgsTerritoryChangeEffect@8",
        0x402c9f,
        "Change with a transition effect",
        Recorded,
        "transition catalogue not modelled",
        "0x50 0x51 0x52 0x53",
    ),
    call(
        "_AgsTerritoryCreat",
        "_AgsTerritoryCreat@8",
        0x413440,
        "Create a territory",
        Recorded,
        "operand meaning open (0x50/0x51)",
        "0x50 0x51 0xe2",
    ),
    call(
        "_AgsTerritoryCreatBasic",
        "_AgsTerritoryCreatBasic@0",
        0x402c9f,
        "Create the basic territory",
        Recorded,
        "operand meaning open",
        "0x50 0x51",
    ),
    call(
        "_AgsTerritoryDelete",
        "_AgsTerritoryDelete@4",
        0x402c9f,
        "Delete a territory",
        Recorded,
        "territory state not modelled",
        "0x50 0x51",
    ),
    call(
        "_AgsTerritoryPaint",
        "_AgsTerritoryPaint@16",
        0x405fec,
        "Paint into a territory",
        Recorded,
        "territory state not modelled",
        "0x50 0x51",
    ),
    call(
        "_CTaskMoviePlay",
        "_CTaskMoviePlay@16",
        0x40514f,
        "Play a movie",
        Handled,
        "movie-ended degradation: `vm::Machine` records the name once in `degraded()` and the \
         script continues; Indeo 5 frames stay a decoder gap (SATD #1)",
        "0xe1",
    ),
    call(
        "_CTaskWait",
        "_CTaskWait@16",
        0x422def,
        "Wait on the task clock",
        Handled,
        "`vm::Machine` tick predicate: `WaitForInput` until the frame budget or a key mask",
        "0x07",
    ),
    call(
        "_DTaskSpriteDirectionA",
        "_DTaskSpriteDirectionA@20",
        0x41ed84,
        "Directional sprite step A",
        Recorded,
        "animation state not modelled",
        "0x75",
    ),
    call(
        "_DTaskSpriteDirectionB",
        "_DTaskSpriteDirectionB@20",
        0x41ed84,
        "Directional sprite step B",
        Recorded,
        "animation state not modelled",
        "0x75",
    ),
    call(
        "_MTaskAgsexButtonEntrySp",
        "_MTaskAgsexButtonEntrySp@8",
        0x407af0,
        "Button entry spacing",
        Handled,
        "title menu panel (`ui::UiPanel`) in `vm::Machine`",
        "0x31",
    ),
    call(
        "_MTaskAgsexButtonGet",
        "_MTaskAgsexButtonGet@12",
        0x407af0,
        "Read a button",
        Recorded,
        "UI menu state not modelled",
        "0x31",
    ),
    call(
        "_MTaskAgsexButtonInit",
        "_MTaskAgsexButtonInit@12",
        0x407af0,
        "Create a button",
        Handled,
        "title menu panel (`ui::UiPanel`) in `vm::Machine`",
        "0x31 0x60 0x70",
    ),
    call(
        "_MTaskAgsexButtonRun",
        "_MTaskAgsexButtonRun@8",
        0x41ed84,
        "Run a button",
        Handled,
        "title menu panel (`ui::UiPanel`) hit test in `vm::Machine`",
        "0x75",
    ),
    call(
        "_MTaskAgsexButtonRunHit",
        "_MTaskAgsexButtonRunHit@8",
        0x41ed84,
        "Run a button hit test",
        Recorded,
        "cursor movement and the native hit rectangle stay open",
        "0x75",
    ),
    call(
        "_MTaskAgsexButtonWaitOff",
        "_MTaskAgsexButtonWaitOff@8",
        0x407af0,
        "Close the button wait",
        Recorded,
        "`entry+0x30` wait flag stays open",
        "0x31",
    ),
    call(
        "_MTaskAgsexButtonWaitOn",
        "_MTaskAgsexButtonWaitOn@8",
        0x407af0,
        "Open the button wait",
        Recorded,
        "`entry+0x30` wait flag stays open",
        "0x31",
    ),
];

/// One observed image draw, with the decoded extent for evidence.
#[derive(Clone, Debug)]
pub struct DrawCall {
    /// Bare entry name the script asked for; bookkeeping stays in that spelling.
    pub asset: String,
    /// Host asset path `__aoi/<owning archive stem>/<entry>` the scene node
    /// publishes, because the host mounts each `*.vfs` under that prefix.
    pub asset_path: VfsPath,
    /// Raw native operands, meaning unestablished.
    pub args: [i32; 3],
    pub width: u32,
    pub height: u32,
    /// Distinct RGBA values in the decoded surface (bounded sample).
    pub colours: usize,
}

impl DrawCall {
    /// Shared scene command for this draw.
    pub fn command(&self, z: i32) -> VisualNode {
        VisualNode {
            z,
            visual: Visual::Sprite(Sprite {
                asset: self.asset_path.clone(),
                bounds: Rect {
                    x: 0,
                    y: 0,
                    width: self.width,
                    height: self.height,
                },
                tint: Color([255, 255, 255, 255]),
            }),
        }
    }
}

/// Decode `asset` through the shared image decoders behind [`crate::media`].
///
/// Fails visibly when the entry is missing, larger than the mount limit or not
/// an image this profile's shared decoders understand.
pub fn draw_image(mount: &Mount, asset: &str, args: [i32; 3]) -> Result<DrawCall> {
    let bytes = mount.read(asset)?;
    let asset_path = mount.asset_path(asset)?;
    let surface = crate::media::load_image(asset, &bytes)?;
    let colours = distinct_colours(&surface);
    Ok(DrawCall {
        asset: asset.to_string(),
        asset_path,
        args,
        width: surface.width,
        height: surface.height,
        colours,
    })
}

/// Number of distinct RGBA values, capped so a huge surface stays bounded.
fn distinct_colours(surface: &crysirror_image::ImageSurface) -> usize {
    let mut seen: Vec<u32> = Vec::new();
    for pixel in surface.rgba.chunks_exact(4) {
        let value = u32::from_le_bytes([pixel[0], pixel[1], pixel[2], pixel[3]]);
        if !seen.contains(&value) {
            seen.push(value);
            if seen.len() > 64 {
                break;
            }
        }
    }
    seen.len()
}
