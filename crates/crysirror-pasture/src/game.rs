// Copyright (c) 2026 CrySirror contributors. MIT; see LICENSE.
//! The game-mode screens: the six-slot command bar and the screen-state word
//! (`0x42a0d0` update, `0x42bf10` draw, object `0xc4bdf58`).
//!
//! Evidence (static read of the installed binary; the program is never
//! executed). The game body `0x42b200` reads the shared script/game object
//! `0xc4bdf58`: `+0` script state, `+4` game screen state (`0xc4bdf5c`),
//! `+0x20` command-bar gate (`0xc4bdf78`) and `+0x30` command-bar hover
//! (`0xc4bdf88`, 1-based). The update dispatch `0x42b50a` routes state `0x14`
//! to `0x423890` (the DATA screen, with `ecx = 0xc4bde84`) and state `0x15` to
//! the settings body `0x42ec50` (design 08.19, [`crate::settings`]).
//!
//! * The command bar's update `0x42a0d0` runs while the gate word is 1 and the
//!   script state is not 1–3 (`0x42b2f9`, `0x42b2a3`); the draw `0x42bf10`
//!   tests the same gate and a zero script state (`0x42e230`, `0x42e23d`,
//!   `0x42e244`). The port's delivery bridge relaxes both gates so the save
//!   step can reach the DATA screen after the intro's first line; the README
//!   records that as a known difference until `dialogue-sequencing` lands.
//! * Hit strip: `x in [1168, 1246]` (`0x477088`/`0x4770b4`), `y` within
//!   `+/-39` (`0x476b70`) of `135 + 82i` (`0x476c74`, `0x476bf8`), both bounds
//!   inclusive (`comiss`/`jb`), for the six slots (`cmp edi, 6` @ `0x42a337`).
//!   A hit stores `i + 1` in `0xc4bdf88` (`0x42a152`).
//! * Art: `pic\menu\map.tad` (literal RVA `0x76398`, object `0x4aae40`, loaded
//!   at `0x44518e`/`0x445193`). The hovered slot gets the highlight segment 6
//!   (`push 6` @ `0x42bfef`, drawn @ `0x42c056`) at the quad x `1012..1192`
//!   (NDC `0x3f14cccd`/`0x3f5ccccd`) and `135 + 82i +/- 27.5`
//!   (`0x476b4c`); the slot icons are segments `7 + i`
//!   (`mov eax,7; add eax,esi` @ `0x42c2d8`) at x `1168..1246` (NDC
//!   `0x3f533333`/`0x3f726666`) and `135 + 82i +/- 39`. The native body
//!   substitutes the hovered icon with segment `13 + i` (`0x42c27d`), draws the
//!   per-slot alert badge segment `0x2b` (`0x42c2ea`–`0x42c40a`) and a hovered
//!   tooltip from the label table at `0x4a348c`; those three are art variants
//!   without a behaviour of their own and stay deferred (README).
//! * Click dispatch `0x42a18c`–`0x42a2c2` by hover value 1..5: slot 0 stores
//!   screen state 4, slot 1 state 5, slot 2 state 6, slot 3 state 7, slot 4
//!   **state `0x14`** (the DATA save/load screen, store @ `0x42a2b8`) with the
//!   DATA object reset to save direction 0 (`0x42a2c2`–`0x42a324`). The sixth
//!   slot's arm sits after the six-slot loop (`cmp [esi+0x30], 6` @ `0x42a340`):
//!   a left press with hover word 6 stores **state `0x15`** (the settings
//!   screen) at `0x42a3aa` and clears the settings object's 0x4c-byte blocks
//!   (`0x42a38d`–`0x42a3d0`; design 08.19).
//! * No quick save/load exists: the window procedure polls only the three
//!   modifiers (`0x444a1a`–`0x444b9d`) and the three mouse buttons
//!   (`0x425bc1`/`0x425bf9`/`0x425c2a`); the image imports no other key-state
//!   source, so the port binds no F5/F9 key (README delivery bridge).
//! * Slot 1 stores screen state 5 (`0x42a1d1`) and the game body dispatches it
//!   to the item box body `0x415280` (`jmp 0x415280` @ `0x42b51b`). That body
//!   holds the whole screen: the twelve-cell grid hit test
//!   (`0xc4bce64`–`0xc4bcef4`), the close box, the two action buttons and the
//!   draws of the panel, the cells, the per-cell `x%d` count and the selected
//!   record's name plus its two description lines. [`ItemScreen`] ports the
//!   grid, the close paths and the draws the translation face needs.

use anyhow::{Result, bail};
use crysirror_core::{service::HostServices, state::{Color, Rect}};

use crate::render::{DATA_TEXT_COLOR, NativeDraw, Scene, TextStyle};
use crate::text::TextTable;
use crate::title::DataPointer;

/// RVA of the `pic\menu\map.tad` literal the command bar loads (`0x44518e`).
pub const SITE: u32 = 0x76398;

/// Slots on the command bar (`cmp edi,6` @ `0x42a337`; draw `cmp esi,6` @
/// `0x42c441`).
pub const ITEMS: usize = 6;
/// Left edge of the hit strip (`0x477088` = 1168.0).
pub const HIT_LEFT: i32 = 1168;
/// Right edge of the hit strip (`0x4770b4` = 1246.0).
pub const HIT_RIGHT: i32 = 1246;
/// First slot centre (`0x476c74` = 135.0). The design prose writes 115; the
/// cited constant and the drawn quads both measure 135.
pub const HIT_Y: i32 = 135;
/// Distance between two slot centres (`0x476bf8` = 82.0).
pub const STEP: i32 = 82;
/// Half-height of the hit strip and of an icon quad (`0x476b70` = 39.0).
pub const HALF_HEIGHT: i32 = 39;
/// Segment of the hovered-slot highlight (`push 6` @ `0x42bfef`).
pub const HIGHLIGHT_SEGMENT: usize = 6;
/// First slot icon segment (`7 + i` @ `0x42c2d8`).
pub const ICON_SEGMENT: usize = 7;
/// The hovered slot's icon variant segment (`13 + i` @ `0x42c27d`); deferred.
pub const HOVER_ICON_SEGMENT: usize = 0xD;
/// The per-slot alert badge segment (`push 0x2b` @ `0x42c3b4`); deferred.
pub const BADGE_SEGMENT: usize = 0x2B;

/// The highlight quad's left edge (`0x3f14cccd` NDC = 0.58125 = 1012 px).
pub const HIGHLIGHT_LEFT: i32 = 1012;
/// The highlight quad's right edge (`0x3f5ccccd` NDC = 0.8625 = 1192 px).
pub const HIGHLIGHT_RIGHT: i32 = 1192;
/// Half-height of the highlight quad (`0x476b4c` = 27.5).
pub const HIGHLIGHT_HALF: f32 = 27.5;

/// The pixel shader's colour factor: the recovered bar draws set no tint.
pub const TINT: Color = Color([255, 255, 255, 255]);

/// The game screen-state word (`0xc4bdf5c`), in the values the native
/// dispatch (`0x42b50a`) switches on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GameScreen {
    /// 0: the map default screen; the command bar is the default UI.
    #[default]
    Map,
    /// 5: the item box (`0x415280`; [`ItemScreen`]).
    Item,
    /// `0x14`: the DATA save/load screen (`0x423890` update, `0x424270` draw).
    Data,
    /// `0x15`: the settings screen (`0x42ec50`; [`crate::settings`]).
    Settings,
}

impl GameScreen {
    /// The word the native state global holds.
    pub const fn native(self) -> u32 {
        match self {
            GameScreen::Map => 0,
            GameScreen::Item => 5,
            GameScreen::Data => 0x14,
            GameScreen::Settings => 0x15,
        }
    }

    /// The state's name, for diagnostics.
    pub const fn name(self) -> &'static str {
        match self {
            GameScreen::Map => "map",
            GameScreen::Item => "item",
            GameScreen::Data => "data",
            GameScreen::Settings => "settings",
        }
    }
}

/// One of the six command-bar slots, in native order.
///
/// The slot's meaning is only its dispatch: the labels are pool segments and
/// the icons are `map.tad` art, so a variant names the click route, not a
/// screen the port has recovered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CommandItem(usize);

impl CommandItem {
    /// Slots in native order.
    pub const ALL: [CommandItem; ITEMS] = [
        CommandItem(0),
        CommandItem(1),
        CommandItem(2),
        CommandItem(3),
        CommandItem(4),
        CommandItem(5),
    ];

    /// Native 0-based slot index.
    pub const fn index(self) -> usize {
        self.0
    }

    /// Resolve one dispatcher index; an index the six-slot loop never produces
    /// fails by name instead of mapping to an invented slot.
    pub fn from_index(index: usize) -> Result<Self> {
        Self::ALL.get(index).copied().ok_or_else(|| {
            anyhow::anyhow!(
                "Pasture command-bar item {index} has no dispatch: the loop at \
                 0x42a0d0 runs slots 0..{ITEMS} (`cmp edi,6` @ 0x42a337) and the \
                 draw loop repeats the same count (`cmp esi,6` @ 0x42c441)"
            )
        })
    }

    /// What a click on this slot does (`0x42a18c`–`0x42a2c2`, plus the sixth
    /// slot's arm at `0x42a340`–`0x42a3d0`).
    ///
    /// Slot 1 stores screen state 5 (`0x42a1d1`), the item box `0x415280`;
    /// slots 0, 2 and 3 store states 4, 6 and 7 whose screens
    /// (`0x42a0d0`'s item branches) are unrecovered; slot 4 stores screen state
    /// `0x14` (the DATA save/load screen) and resets the DATA object to the
    /// save direction; slot 5 stores screen state `0x15` (the settings screen,
    /// design 08.19).
    pub fn dispatch(self) -> Result<Option<CommandDispatch>> {
        match self.0 {
            1 => Ok(Some(CommandDispatch::Item)),
            4 => Ok(Some(CommandDispatch::Data)),
            5 => Ok(Some(CommandDispatch::Settings)),
            0 | 2 | 3 => bail!(
                "Open: the screen behind command-bar item {} is not recovered \
                 (update 0x42a0d0 stores game screen state {} @ 0x42a18c..0x42a281; \
                 the object initialisation of item records stays open)",
                self.0,
                self.0 + 4
            ),
            // The six-slot loop runs slots 0..6 (`cmp edi,6` @ 0x42a337), so no
            // other index is produced.
            _ => bail!(
                "Pasture command-bar item {} has no dispatch: the loop stores hover \
                 words 1..=6 and the sixth arm tests 6 (`0x42a340`)",
                self.0
            ),
        }
    }
}

/// What a command-bar click carries out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandDispatch {
    /// Slot 1: open the item box (`0x42a1d1` stores state 5).
    Item,
    /// Slot 4: open the DATA screen in the save direction (`0x42a2b8`).
    Data,
    /// Slot 5: open the settings screen (`0x42a3aa` stores state `0x15`).
    Settings,
}

/// The command-bar object: the 1-based hover word (`0xc4bdf88`).
///
/// The native object's only field the port keeps is the hover slot; the gate
/// word `0xc4bdf78` and the script state are the delivery bridge's inputs and
/// are not carried here (README).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CommandBar {
    hover: u32,
}

impl CommandBar {
    /// Nothing hovered: the state the update body writes before its loop
    /// (`mov dword ptr [esi+0x30],0` @ `0x42a0e5`).
    pub const fn new() -> Self {
        Self { hover: 0 }
    }

    /// The 1-based hover slot (`0xc4bdf88`), 0 when the pointer is off the bar.
    pub const fn hover(&self) -> u32 {
        self.hover
    }

    /// Clear the hover word (the DATA close path, `0x42424d`).
    pub fn clear(&mut self) {
        self.hover = 0;
    }

    /// The slot under a client point, 0-based; bounds are inclusive because the
    /// native loop compares with `comiss`/`jb` only.
    pub const fn hit(&self, x: i32, y: i32) -> Option<usize> {
        command_hit(x, y)
    }

    /// The hover arm: a hit stores `i + 1` (`0x42a152`), a miss keeps the
    /// previous hover word.
    pub fn pointer(&mut self, x: i32, y: i32) -> Option<usize> {
        let index = self.hit(x, y)?;
        self.hover = index as u32 + 1;
        Some(index)
    }

    /// The click arm (`0x42a158`–`0x42a2c2`): a hit dispatches its slot, an
    /// outside click does nothing.
    pub fn click(&self, x: i32, y: i32) -> Result<Option<CommandItem>> {
        match self.hit(x, y) {
            Some(index) => Ok(Some(CommandItem::from_index(index)?)),
            None => Ok(None),
        }
    }

    /// Queue the bar: each slot's icon `7 + i` (`0x42c2d8`), and the hovered
    /// slot's highlight segment 6 under it (`0x42bfef`/`0x42c056`).
    pub fn draw(&self, scene: &mut Scene, host: &mut dyn HostServices) -> Result<()> {
        for index in 0..ITEMS {
            if self.hover == index as u32 + 1 {
                draw_segment(scene, host, HIGHLIGHT_SEGMENT, highlight(index))?;
            }
            draw_segment(scene, host, ICON_SEGMENT + index, icon(index))?;
        }
        Ok(())
    }
}

/// One slot's icon destination: the native quad x `1168..1246`, centred at
/// `135 + 82i` (`+/-39`).
pub fn icon(index: usize) -> Rect {
    let center = HIT_Y + STEP * index as i32;
    Rect {
        x: HIT_LEFT,
        y: center - HALF_HEIGHT,
        width: (HIT_RIGHT - HIT_LEFT) as u32,
        height: (HALF_HEIGHT * 2) as u32,
    }
}

/// The hovered slot's highlight destination: x `1012..1192`, centred at
/// `135 + 82i` (`+/-27.5`). The native quad corners are floats; the port
/// rounds the half-pixel edge to the client pixel grid.
pub fn highlight(index: usize) -> Rect {
    let center = (HIT_Y + STEP * index as i32) as f32;
    let top = (center - HIGHLIGHT_HALF).round();
    Rect {
        x: HIGHLIGHT_LEFT,
        y: top as i32,
        width: (HIGHLIGHT_RIGHT - HIGHLIGHT_LEFT) as u32,
        height: (HIGHLIGHT_HALF * 2.0).round() as u32,
    }
}

/// The slot index under a client point (`0x42a0f0`–`0x42a14c`), bounds
/// inclusive.
pub const fn command_hit(x: i32, y: i32) -> Option<usize> {
    if x < HIT_LEFT || x > HIT_RIGHT {
        return None;
    }
    let mut index = 0;
    while index < ITEMS {
        let center = HIT_Y + STEP * index as i32;
        if y >= center - HALF_HEIGHT && y <= center + HALF_HEIGHT {
            return Some(index);
        }
        index += 1;
    }
    None
}

fn draw_segment(
    scene: &mut Scene,
    host: &mut dyn HostServices,
    segment: usize,
    dest: Rect,
) -> Result<()> {
    scene.draw(
        host,
        &NativeDraw::Frame {
            site: SITE,
            segment,
            dest,
            tint: TINT,
        },
    )
}

// -- the item box (screen state 5, body `0x415280`) ---------------------------

/// RVA of the `pic\menu\item.tad` literal the item object `0x4aa9a8` is loaded
/// from (`0x4519d`); the item body `0x415790` writes its quads into that same
/// object.
pub const ITEM_SITE: u32 = 0x763BC;
/// The panel frame segment the screen draws first (`push 0` @ `0x1582c`).
pub const PANEL_SEGMENT: usize = 0;
/// A cell's frame segment (`push 1` @ `0x15a7e`).
pub const CELL_SEGMENT: usize = 1;
/// The hovered or selected cell's frame segment (`push 2` @ `0x15a7e`).
pub const ACTIVE_CELL_SEGMENT: usize = 2;

/// Cells in the grid: the slot array runs `0xc4bce64`–`0xc4bcef4` in 12-byte
/// records (`cmp esi,0xc4bcef4` @ `0x15477`).
pub const SLOTS: usize = 12;
/// Cells per row (`cmp ebx,6` @ `0x1546a`).
pub const COLUMNS: usize = 6;

/// First cell centre x (`0x476da8` = 295.0).
pub const CELL_X: i32 = 295;
/// Cell pitch x (`0x476c7c` = 138.0).
pub const CELL_STEP_X: i32 = 138;
/// First cell centre y (`0x476d34` = 230.0).
pub const CELL_Y: i32 = 230;
/// Cell pitch y (`0x476c50` = 117.0).
pub const CELL_STEP_Y: i32 = 117;
/// Half-width of a cell's hit box (`0x476bb4` = 58.5).
pub const CELL_HALF_X: f32 = 58.5;
/// Half-height of a cell's hit box (`0x476bd4` = 69.0).
pub const CELL_HALF_Y: f32 = 69.0;
/// Half-width of a cell's frame quad (`0x476bbc` = 61.0).
pub const FRAME_HALF_X: i32 = 61;
/// Half-height of a cell's frame quad (`0x476b9c` = 51.0).
pub const FRAME_HALF_Y: i32 = 51;

/// The close box: x `1029`..`1067` (`0x477018`/`0x47704c`), y `102`..`140`
/// (`0x476c34`/`0x476c80`), bounds inclusive like the native `comiss`/`jb`
/// chain at `0x415485`–`0x4154b9`.
pub const CLOSE_BOX: Rect = Rect {
    x: 1029,
    y: 102,
    width: 38,
    height: 38,
};

/// The panel quad. The native builds it from the NDC pair (`0x477334` = -0.71,
/// `0x4769b4` = 0.75) .. (`0x476974` = 0.71, `0x477350` = -0.73) at
/// `0x157ae`–`0x15843`, which on the 1280x720 client is (185.6, 90.0) ..
/// (1094.4, 622.8); the port rounds to the pixel grid.
pub const PANEL: Rect = Rect {
    x: 186,
    y: 90,
    width: 908,
    height: 533,
};

/// The screen title box (`0x477820` = `float4(258, 102, 200, 40)`).
pub const TITLE_BOX: Rect = Rect {
    x: 258,
    y: 102,
    width: 200,
    height: 40,
};
/// The title's face size (`0x41c00000` = 24.0 @ `0x1591d`).
pub const TITLE_SIZE_PX: u16 = 24;
/// The selected record's name box (`0x477d20` = `float4(235, 415, 800, 40)`).
pub const NAME_BOX: Rect = Rect {
    x: 235,
    y: 415,
    width: 800,
    height: 40,
};
/// The first description box (`0x477d30` = `float4(235, 447, 800, 40)`).
pub const DESCRIPTION_BOX: Rect = Rect {
    x: 235,
    y: 447,
    width: 800,
    height: 40,
};
/// The second description box (`0x477d40` = `float4(235, 479, 800, 40)`).
pub const EFFECT_BOX: Rect = Rect {
    x: 235,
    y: 479,
    width: 800,
    height: 40,
};
/// Face size of the name and description draws (`0x41a80000` = 21.0 @
/// `0x15e75`, `0x15ec9`, `0x15f16`).
pub const RECORD_SIZE_PX: u16 = 21;
/// Face size of the per-cell count (`0x41a00000` = 20.0 @ `0x15d23`).
pub const COUNT_SIZE_PX: u16 = 20;
/// Side of the count's text box (`0x42200000` = 40.0 @ `0x15ca2`).
pub const COUNT_BOX: u32 = 40;
/// The count box's left edge from the cell centre: `+40.0` (`0x476b74`) then
/// `-100.0` (`0x476c30`) at `0x15cac`.
pub const COUNT_OFFSET_X: i32 = -60;
/// The count box's top edge from the cell centre: `+33.0` (`0x476b5c`) then
/// `-20.0` (`0x476b30`) at `0x15cc9`.
pub const COUNT_OFFSET_Y: i32 = 13;
/// The count's cap: `cmp eax,0x63` / `push 0x63` @ `0x15cd9`.
pub const COUNT_MAX: u32 = 99;

/// Pool id of the screen title: label table entry 1 (`0x4a348c` + 8), the run
/// the native pushes at `0x1592a`.
pub const TITLE_POOL_ID: u32 = 0x75178;

/// Pool ids of the recovered item records, in table order starting at record 1
/// (the table base `0x47bb58` holds record 0 with an empty name, then one
/// 20-byte record per item: name `+0`, descriptions `+4`/`+8`, id `+0xc`,
/// price `+0x10`).
///
/// Every id is an `.rdata` run the delivery pool exports (`#seg:` keys of the
/// standard table), so the name is read at runtime and never embedded.
pub const ITEM_NAME_IDS: [u32; 11] = [
    0x4CF94, 0x4D014, 0x4D088, 0x4D0E0, 0x4D144, 0x4D1E0, 0x4D25C, 0x4D2C0, 0x4D328, 0x4D378,
    0x4D3F4,
];

/// The `wsprintfW` draw sites of the item body, in native order: the title
/// (`0x15930`), the per-cell count (`0x15d35`), the selected record's name
/// (`0x15e82`) and its two description lines (`0x15ed6`, `0x15f2a`).
pub const TITLE_TEXT_SITE: u32 = 0x15930;
/// Per-cell count draw site.
pub const COUNT_TEXT_SITE: u32 = 0x15D35;
/// Selected record name draw site.
pub const NAME_TEXT_SITE: u32 = 0x15E82;
/// First description draw site.
pub const DESCRIPTION_TEXT_SITE: u32 = 0x15ED6;
/// Second description draw site.
pub const EFFECT_TEXT_SITE: u32 = 0x15F2A;

/// The pool id of one item record's name; record `index` is 1-based like the
/// native table, and a record outside the recovered range fails by name.
pub fn item_name_id(index: usize) -> Result<u32> {
    match index.checked_sub(1).and_then(|at| ITEM_NAME_IDS.get(at)) {
        Some(id) => Ok(*id),
        None => bail!(
            "the item box requested item record {index}: the recovered table at \
             0x47bb58 runs records 1..={} and record 0 carries an empty name",
            ITEM_NAME_IDS.len()
        ),
    }
}

/// One grid cell: the item record it shows and the quantity its count prints.
///
/// The native cell record is 12 bytes (`[+0]` record index, `[+4]` quantity,
/// `[+8]` occupied word == 1); the writer of that array is the game object
/// `0xc4bce60` and is not recovered, so the screen carries the cells and the
/// caller seeds them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ItemSlot {
    item: Option<usize>,
    count: u32,
}

impl ItemSlot {
    /// The native record index this cell shows, `None` for an empty cell.
    pub const fn item(&self) -> Option<usize> {
        self.item
    }

    /// The quantity the cell's count prints.
    pub const fn count(&self) -> u32 {
        self.count
    }
}

/// What one item-screen tick hands the adapter.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ItemUpdate {
    /// The left press landed on the close box or a cell.
    pub hit: bool,
    /// The box closes: the close box, the native right-click fallback, or the
    /// port's back binding.
    pub close: bool,
}

/// The item box (`0xc4bdf5c` = 5, body `0x415280`).
///
/// The screen owns the grid cells, the hover word (`0xc4bd2ec`, 1-based) and
/// the selection word (`0xc4bd2f0`, 1-based); the entry arm `0x42a1d8` clears
/// both, which [`ItemScreen::new`] mirrors. The two action buttons
/// (`0x415601`/`0x415732`: use and cancel, both `0x476ce4`/`0x476fa8`) and the
/// alternate layout the mode word `0xc4bdf6c` != 3 selects are not part of the
/// translation face and stay deferred.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ItemScreen {
    slots: [ItemSlot; SLOTS],
    hover: u32,
    selected: u32,
    close_hover: bool,
}

impl Default for ItemScreen {
    fn default() -> Self {
        Self::new()
    }
}

impl ItemScreen {
    /// An empty box with both words cleared (`0xc4bd2ec`/`0xc4bd2f0` = 0 @
    /// `0x42a1d8`, `0x41529a`).
    pub const fn new() -> Self {
        Self {
            slots: [ItemSlot {
                item: None,
                count: 0,
            }; SLOTS],
            hover: 0,
            selected: 0,
            close_hover: false,
        }
    }

    /// The grid cells, row-major.
    pub const fn slots(&self) -> &[ItemSlot; SLOTS] {
        &self.slots
    }

    /// The 1-based hover word (`0xc4bd2ec`), 0 when the pointer is off a cell.
    pub const fn hover(&self) -> u32 {
        self.hover
    }

    /// The 1-based selection word (`0xc4bd2f0`), 0 before the first cell click.
    pub const fn selected(&self) -> u32 {
        self.selected
    }

    /// Whether the pointer is inside the close box (`0xc4bd2f8`).
    pub const fn close_hover(&self) -> bool {
        self.close_hover
    }

    /// Place one record in one cell. A cell or a record outside the recovered
    /// table fails by name instead of drawing a blank label.
    ///
    /// The native cell order is the game object's own; the port takes the cell
    /// index explicitly so the seeding code states where each record sits.
    pub fn place(&mut self, cell: usize, item: usize, count: u32) -> Result<()> {
        if cell >= SLOTS {
            bail!(
                "the item box has no cell {cell}: the native grid runs 0..{SLOTS} \
                 (0xc4bce64-0xc4bcef4, cmp esi,0xc4bcef4 @ 0x15477)"
            );
        }
        item_name_id(item)?;
        self.slots[cell] = ItemSlot {
            item: Some(item),
            count,
        };
        Ok(())
    }

    /// Empty one cell, the state the array holds before an item is placed.
    pub fn clear(&mut self, cell: usize) -> Result<()> {
        if cell >= SLOTS {
            bail!(
                "the item box has no cell {cell}: the native grid runs 0..{SLOTS} \
                 (0xc4bce64-0xc4bcef4, cmp esi,0xc4bcef4 @ 0x15477)"
            );
        }
        self.slots[cell] = ItemSlot {
            item: None,
            count: 0,
        };
        Ok(())
    }

    /// One update tick in the native order (`0x415280`): the cell grid, the
    /// close box, the close paths, then the cell click.
    ///
    /// `back` is the port's back binding (the ESC/back key the delivery frame
    /// carries): the native closes the box on the close box, on a right press
    /// with no selection (`0x4154db`), and on the DATA-style right fallback, so
    /// the back key mirrors the right-click path rather than inventing a
    /// second screen state.
    pub fn update(&mut self, pointer: &DataPointer, back: bool) -> ItemUpdate {
        let mut update = ItemUpdate::default();
        self.hover = 0;
        if let Some(cell) = item_hit(pointer.x, pointer.y) {
            if self.slots[cell].item.is_some() {
                self.hover = cell as u32 + 1;
            }
        }
        self.close_hover = in_box(&CLOSE_BOX, pointer.x, pointer.y);
        if back {
            update.hit = true;
            update.close = true;
            return update;
        }
        if self.close_hover && pointer.left_pressed {
            update.hit = true;
            update.close = true;
            return update;
        }
        if self.hover == 0 && pointer.right_pressed {
            update.close = true;
            return update;
        }
        if pointer.left_pressed && self.hover != 0 {
            self.selected = self.hover;
            update.hit = true;
        }
        update
    }

    /// Queue the screen's frame (body `0x415790`): the panel, one frame per
    /// cell, the per-cell count, the title and the selected record's name.
    ///
    /// The name comes from the rebuilt pool by record id, so a record whose run
    /// is missing fails by name instead of drawing nothing.
    pub fn draw(
        &self,
        scene: &mut Scene,
        host: &mut dyn HostServices,
        table: &TextTable,
    ) -> Result<()> {
        draw_item_frame(scene, host, PANEL_SEGMENT, PANEL)?;
        for cell in 0..SLOTS {
            let slot = self.slots[cell];
            let word = cell as u32 + 1;
            let segment = if slot.item.is_some() && (self.hover == word || self.selected == word) {
                ACTIVE_CELL_SEGMENT
            } else {
                CELL_SEGMENT
            };
            draw_item_frame(scene, host, segment, cell_frame(cell))?;
            if slot.item.is_some() && slot.count > 0 {
                let count = slot.count.min(COUNT_MAX).to_string();
                draw_item_text(
                    scene,
                    host,
                    COUNT_TEXT_SITE,
                    &format!("x{count}"),
                    count_box(cell),
                    COUNT_SIZE_PX,
                )?;
            }
        }
        let title = pool_text(table, TITLE_POOL_ID, "the item box title")?;
        draw_item_text(
            scene,
            host,
            TITLE_TEXT_SITE,
            title,
            TITLE_BOX,
            TITLE_SIZE_PX,
        )?;
        let word = if self.hover != 0 {
            self.hover
        } else {
            self.selected
        };
        if word == 0 {
            return Ok(());
        }
        let Some(item) = self.slots[(word - 1) as usize].item else {
            return Ok(());
        };
        let name = pool_text(table, item_name_id(item)?, "an item record name")?;
        draw_item_text(scene, host, NAME_TEXT_SITE, name, NAME_BOX, RECORD_SIZE_PX)
    }
}

/// The 1-based cell under a client point (`0x415382`–`0x4153f3`), bounds
/// inclusive on the half extents `58.5` x `69.0`.
pub fn item_hit(x: i32, y: i32) -> Option<usize> {
    let x = x as f32;
    let y = y as f32;
    let mut cell = 0;
    while cell < SLOTS {
        let (centre_x, centre_y) = cell_centre(cell);
        let dx = (x - centre_x).abs();
        let dy = (y - centre_y).abs();
        if dx <= CELL_HALF_X && dy <= CELL_HALF_Y {
            return Some(cell);
        }
        cell += 1;
    }
    None
}

/// The centre of one cell: `295 + 138 * column`, `230 + 117 * row`.
pub fn cell_centre(cell: usize) -> (f32, f32) {
    let column = (cell % COLUMNS) as i32;
    let row = (cell / COLUMNS) as i32;
    (
        (CELL_X + CELL_STEP_X * column) as f32,
        (CELL_Y + CELL_STEP_Y * row) as f32,
    )
}

/// One cell's frame quad: the centre `+/-61` x `+/-51` (`0x476bbc`/`0x476b9c`).
pub fn cell_frame(cell: usize) -> Rect {
    let (centre_x, centre_y) = cell_centre(cell);
    Rect {
        x: centre_x as i32 - FRAME_HALF_X,
        y: centre_y as i32 - FRAME_HALF_Y,
        width: (FRAME_HALF_X * 2) as u32,
        height: (FRAME_HALF_Y * 2) as u32,
    }
}

/// One cell's count box: the centre `-60` x `+13`, 40 x 40.
pub fn count_box(cell: usize) -> Rect {
    let (centre_x, centre_y) = cell_centre(cell);
    Rect {
        x: centre_x as i32 + COUNT_OFFSET_X,
        y: centre_y as i32 + COUNT_OFFSET_Y,
        width: COUNT_BOX,
        height: COUNT_BOX,
    }
}

/// Inclusive band test, the native `comiss`/`jb` pair.
fn in_box(box_: &Rect, x: i32, y: i32) -> bool {
    let left = box_.x;
    let top = box_.y;
    let right = box_.x + box_.width as i32;
    let bottom = box_.y + box_.height as i32;
    x >= left && x <= right && y >= top && y <= bottom
}

fn draw_item_frame(
    scene: &mut Scene,
    host: &mut dyn HostServices,
    segment: usize,
    dest: Rect,
) -> Result<()> {
    scene.draw(
        host,
        &NativeDraw::Frame {
            site: ITEM_SITE,
            segment,
            dest,
            tint: TINT,
        },
    )
}

fn draw_item_text(
    scene: &mut Scene,
    host: &mut dyn HostServices,
    site: u32,
    text: &str,
    bounds: Rect,
    size_px: u16,
) -> Result<()> {
    scene.draw(
        host,
        &NativeDraw::DataText {
            site,
            text,
            style: &TextStyle {
                bounds,
                size_px,
                color: DATA_TEXT_COLOR,
            },
        },
    )
}

/// Read one pool run by id. A missing id fails by name: the native reads the
/// pointer in place, so a run the rebuilt pool does not hold is a decode
/// defect, not an empty label.
fn pool_text<'a>(table: &'a TextTable, id: u32, what: &str) -> Result<&'a str> {
    table
        .get(id)
        .map(|segment| segment.text())
        .ok_or_else(|| {
            anyhow::anyhow!(
                "Pasture {what} segment {id:#010x} is not in the rebuilt pool: the item body \
                 reads the table word at 0x47bb58 in place"
            )
        })
}
