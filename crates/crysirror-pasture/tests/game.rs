// Copyright (c) 2026 CrySirror contributors. MIT; see LICENSE.
//! Game-screen contracts of the implemented title archive: the six-slot
//! command bar (`0x42a0d0`/`0x42bf10`), the shared DATA save/load screen
//! (`0x423890`/`0x424270`) in its save direction, the commission board
//! (`0x41a370`/`0x41a720`), the network hub (`0x4191f0`/`0x419520`) and the
//! skills page (`0x41f5f0`/`0x41f910`).
//!
//! Every fixture is synthetic: the executable image carries the recovered
//! `pic\menu\map.tad` literal, the label-table segments are placeholder units
//! at the real RVAs, the containers hold generated PNGs, and the save slots
//! are written through a client Save double. The reference executable is never
//! run and no game file enters the repository.

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

use crysirror_core::{
    path::{Mount, VfsPath},
    service::{
        ClientStorage, FileSystem, FontHandle, FontInfo, FontJob, FontLibrary, FontLoadSpec,
        FontLoadState, HostServices, LogReceipt, SimpleTextPlacement, TextExtent, TextMeasurement,
    },
    state::{ClientId, Command, Rect, Visual},
    Error, Result,
};
use crysirror_image::{ImageSurface, encode_png};
use crysirror_pasture::{
    adapter::{Screen, Screens},
    data::{self, SystemTable},
    game::{
        self, CommandBar, CommandDispatch, CommandItem, CommissionAction, CommissionRow,
        CommissionScreen, GameScreen, HIGHLIGHT_SEGMENT, ICON_SEGMENT, ITEMS, ItemScreen,
        ItemSlot, NetworkScreen, SkillAction, SkillResources, SkillsScreen, SITE,
    },
    render::{NATIVE_FACE, PicTable, Scene},
    rules::{self, CountingHook, GameState},
    save::{self, SaveBlob, Slot},
    settings::{
        self, Settings, SettingsMode, SettingsOutcome, RADIO_SLOT, RESET_VALUE, SLIDER_MINUS_X,
        SLIDER_Y, TRACK_LEFT, TRACK_RIGHT, VOLUME_MAX, VOLUME_SLOT,
    },
    title::{
        self, DataDialog, DataDirection, DataOutcome, DataPointer, DataScreen, SlotList,
        NO_DATA, SCROLLBAR_BOX, TOP_MAX, VISIBLE_ROWS,
    },
};

const CLIENT: ClientId = ClientId(7);

// -- synthetic PE and container fixtures -------------------------------------

const IMAGE_BASE: u32 = 0x400000;
const RDATA_VA: u32 = 0x1000;
const RDATA_RAW: usize = 0x200;
/// RVA of the `pic\menu\map.tad` literal the command bar addresses
/// (`0x44518e`).
const MAP_RVA: u32 = 0x76398;
/// RVA of the `pic\menu\item.tad` literal the item box addresses
/// (`0x4519d`).
const ITEM_TAD_RVA: u32 = 0x763BC;
/// RVA of the `pic\menu\ward.tad` literal the DATA window's row icons address
/// (`0x4451d9`, `title::WARD_SITE`).
const WARD_TAD_RVA: u32 = 0x76450;
/// RVA of the `pic\menu\sys.tad` literal the DATA window frame addresses
/// (`0x4451f7`, `title::DATA_SITE`).
const SYS_TAD_RVA: u32 = 0x76498;
/// RVA of the `pic\icon\tech.tad` literal the skills page addresses
/// (`0x4452ab` pushes `0x47664c`).
const SKILL_ICON_RVA: u32 = 0x7664C;
const RDATA_SIZE: usize = (SKILL_ICON_RVA - RDATA_VA) as usize + 0x40;
/// The fan-patch section the pool scan expects (`text::POOL_SECTIONS`); the
/// fixture leaves it empty.
const TRSTR_VA: u32 = 0x77000;
const TRSTR_SIZE: usize = 0x100;
/// The relocation section the pool scan reads; a zero-size table terminates it.
const RELOC_VA: u32 = 0x78000;
const RELOC_SIZE: usize = 0x10;

/// The item box's pool ids in draw order: the screen title (`0x4a348c` entry 1)
/// then the eleven recovered record names.
const ITEM_POOL_IDS: [u32; 12] = [
    game::TITLE_POOL_ID,
    0x4CF94, 0x4D014, 0x4D088, 0x4D0E0, 0x4D144, 0x4D1E0, 0x4D25C, 0x4D2C0, 0x4D328, 0x4D378,
    0x4D3F4,
];

/// The commission board's own text ids: the title, the empty marker, the DAY
/// template, the fee label, the fee template and the execute label. Every id
/// is the RVA of the run the native body pushes; the fixture fills them with
/// placeholder units, never game text.
const COMMISSION_TITLE_RVA: u32 = 0x75170;
const COMMISSION_EMPTY_RVA: u32 = 0x75224;
const COMMISSION_DAY_RVA: u32 = 0x75230;
const COMMISSION_FEE_LABEL_RVA: u32 = 0x75248;
const COMMISSION_EXECUTE_RVA: u32 = 0x75250;
const COMMISSION_FEE_FORMAT_RVA: u32 = 0x50880;

/// The board title placeholder: two kana so the pool admits the run.
fn commission_title() -> String {
    "\u{3042}\u{3044}T".to_owned()
}

/// The empty-board marker placeholder; one unit, so the draw reads it in place.
fn commission_empty() -> String {
    "\u{25cb}".to_owned()
}

/// One row-label placeholder, by 0-based commission-table row.
fn commission_label(index: usize) -> String {
    format!("\u{3042}\u{3044}L{index}")
}

/// The DAY template placeholder: the test proves the `%d` substitution without
/// carrying the native template.
fn commission_day_template() -> String {
    "D%dZ".to_owned()
}

/// One fixture placeholder for `ITEM_POOL_IDS`; the units are escapes, never
/// game text.
fn item_placeholder(index: usize) -> String {
    format!("\u{3042}\u{3044}i{index}")
}

/// The label-table pool ids the DATA screen references (pointer VA minus the
/// image base; `0x4a2eac` table).
const LABEL_IDS: [u32; 10] = [
    title::LABEL_WINDOW,
    0x7_6028,
    0x7_6030,
    0x5_9580,
    0x7_6038,
    0x7_6054,
    0x7_6070,
    0x7_608c,
    0x7_5208,
    0x7_60a4,
];

/// Write one NUL-terminated UTF-16LE placeholder segment at `rva`.
fn put_segment(image: &mut [u8], rva: u32, text: &str) {
    let at = RDATA_RAW + (rva - RDATA_VA) as usize;
    let units: Vec<u16> = text.encode_utf16().collect();
    for (index, unit) in units.iter().enumerate() {
        let offset = at + index * 2;
        image[offset..offset + 2].copy_from_slice(&unit.to_le_bytes());
    }
    let end = at + units.len() * 2;
    image[end..end + 2].copy_from_slice(&[0, 0]);
}

/// Build a PE32 image whose `.rdata` carries the `map.tad` literal and one
/// placeholder pool segment per DATA label id.
fn pe_with_labels() -> Vec<u8> {
    let mut image = vec![0u8; RDATA_RAW + RDATA_SIZE + TRSTR_SIZE + RELOC_SIZE];
    image[..2].copy_from_slice(b"MZ");
    image[0x3c..0x40].copy_from_slice(&0x80u32.to_le_bytes());

    let pe = 0x80usize;
    image[pe..pe + 4].copy_from_slice(b"PE\0\0");
    image[pe + 4..pe + 6].copy_from_slice(&0x14cu16.to_le_bytes());
    image[pe + 6..pe + 8].copy_from_slice(&3u16.to_le_bytes());
    image[pe + 20..pe + 22].copy_from_slice(&0xe0u16.to_le_bytes());

    let optional = pe + 24;
    image[optional..optional + 2].copy_from_slice(&0x10bu16.to_le_bytes());
    image[optional + 28..optional + 32].copy_from_slice(&IMAGE_BASE.to_le_bytes());

    let table = optional + 0xe0;
    let header = &mut image[table..table + 40];
    header[..6].copy_from_slice(b".rdata");
    header[8..12].copy_from_slice(&(RDATA_SIZE as u32).to_le_bytes());
    header[12..16].copy_from_slice(&RDATA_VA.to_le_bytes());
    header[16..20].copy_from_slice(&(RDATA_SIZE as u32).to_le_bytes());
    header[20..24].copy_from_slice(&(RDATA_RAW as u32).to_le_bytes());
    header[36..40].copy_from_slice(&0x4000_0040u32.to_le_bytes());

    let trstr = &mut image[table + 40..table + 80];
    trstr[..6].copy_from_slice(b".trstr");
    trstr[8..12].copy_from_slice(&(TRSTR_SIZE as u32).to_le_bytes());
    trstr[12..16].copy_from_slice(&TRSTR_VA.to_le_bytes());
    trstr[16..20].copy_from_slice(&(TRSTR_SIZE as u32).to_le_bytes());
    trstr[20..24].copy_from_slice(&((RDATA_RAW + RDATA_SIZE) as u32).to_le_bytes());
    trstr[36..40].copy_from_slice(&0x4000_0040u32.to_le_bytes());

    let reloc = &mut image[table + 80..table + 120];
    reloc[..6].copy_from_slice(b".reloc");
    reloc[8..12].copy_from_slice(&(RELOC_SIZE as u32).to_le_bytes());
    reloc[12..16].copy_from_slice(&RELOC_VA.to_le_bytes());
    reloc[16..20].copy_from_slice(&(RELOC_SIZE as u32).to_le_bytes());
    reloc[20..24].copy_from_slice(&((RDATA_RAW + RDATA_SIZE + TRSTR_SIZE) as u32).to_le_bytes());
    reloc[36..40].copy_from_slice(&0x4000_0040u32.to_le_bytes());

    for (rva, literal) in [
        (MAP_RVA, "pic\\menu\\map.tad"),
        (ITEM_TAD_RVA, "pic\\menu\\item.tad"),
        (WARD_TAD_RVA, "pic\\menu\\ward.tad"),
        (SYS_TAD_RVA, "pic\\menu\\sys.tad"),
        (SKILL_ICON_RVA, "pic\\icon\\tech.tad"),
    ] {
        let mut cursor = RDATA_RAW + (rva - RDATA_VA) as usize;
        for unit in literal.encode_utf16() {
            image[cursor..cursor + 2].copy_from_slice(&unit.to_le_bytes());
            cursor += 2;
        }
        image[cursor..cursor + 2].copy_from_slice(&[0, 0]);
    }

    // One placeholder per label id. The units are escapes, never game text.
    for (index, id) in LABEL_IDS.iter().enumerate() {
        let text = format!("\u{3042}\u{3044}{index}");
        put_segment(&mut image, *id, &text);
    }
    for (index, id) in ITEM_POOL_IDS.iter().enumerate() {
        let text = item_placeholder(index);
        put_segment(&mut image, *id, &text);
    }
    image
}

/// [`pe_with_labels`] plus the commission board's text ids: the title and the
/// seven row labels as pooled runs, and the empty marker, DAY template, fee
/// label, fee template and execute label as short runs the pool leaves out.
fn pe_with_commission_labels() -> Vec<u8> {
    let mut image = pe_with_labels();
    put_segment(&mut image, COMMISSION_TITLE_RVA, &commission_title());
    put_segment(&mut image, COMMISSION_EMPTY_RVA, &commission_empty());
    put_segment(&mut image, COMMISSION_DAY_RVA, &commission_day_template());
    put_segment(&mut image, COMMISSION_FEE_LABEL_RVA, "FEE");
    put_segment(&mut image, COMMISSION_EXECUTE_RVA, "GO");
    put_segment(&mut image, COMMISSION_FEE_FORMAT_RVA, "%d P");
    for (index, id) in game::COMMISSION_LABEL_IDS.iter().enumerate() {
        put_segment(&mut image, *id, &commission_label(index));
    }
    image
}

fn surface(width: u32, height: u32, seed: u8) -> ImageSurface {
    let rgba = (0..width * height)
        .flat_map(|step| {
            let step = u8::try_from(step).unwrap();
            [seed.wrapping_add(step * 7), seed.wrapping_add(step * 13), seed, 255]
        })
        .collect();
    ImageSurface {
        width,
        height,
        rgba,
    }
}

/// Assemble a `.tad` container: the decimals with ` q` markers, then the PNGs.
fn tad(seed: u8, segments: usize) -> Vec<u8> {
    let pngs: Vec<Vec<u8>> = (0..segments)
        .map(|index| encode_png(&surface(2, 2, seed + index as u8)).unwrap())
        .collect();
    let mut out = pngs.len().to_string().into_bytes();
    out.extend_from_slice(b" q");
    for png in &pngs {
        out.extend_from_slice(png.len().to_string().as_bytes());
        out.extend_from_slice(b" q");
    }
    for png in &pngs {
        out.extend_from_slice(png);
    }
    out
}

// -- host doubles ------------------------------------------------------------

/// Client Save namespace contents, plus every write/remove the port performed.
#[derive(Default)]
struct SaveFiles {
    writes: Vec<(Mount, String, Vec<u8>)>,
    removes: Vec<String>,
    bytes: BTreeMap<String, Vec<u8>>,
}

struct Storage(Arc<Mutex<SaveFiles>>);

impl ClientStorage for Storage {
    fn read(&self, path: &VfsPath) -> Result<Vec<u8>> {
        assert_eq!(path.mount(), Mount::Save);
        self.0
            .lock()
            .unwrap()
            .bytes
            .get(path.relative())
            .cloned()
            .ok_or(Error::NotFound)
    }
    fn write_atomic(&self, path: &VfsPath, data: &[u8]) -> Result<()> {
        assert_eq!(path.mount(), Mount::Save);
        let mut files = self.0.lock().unwrap();
        files
            .writes
            .push((path.mount(), path.relative().to_owned(), data.to_vec()));
        files.bytes.insert(path.relative().to_owned(), data.to_vec());
        Ok(())
    }
    fn remove(&self, path: &VfsPath) -> Result<()> {
        assert_eq!(path.mount(), Mount::Save);
        let mut files = self.0.lock().unwrap();
        if files.bytes.remove(path.relative()).is_none() {
            return Err(Error::NotFound);
        }
        files.removes.push(path.relative().to_owned());
        Ok(())
    }
    fn list(&self, _: Mount, _: &str) -> Result<Vec<String>> {
        Ok(Vec::new())
    }
}

/// Host double: asset reads from a map, uploads/batches recorded, the Save
/// namespace writable, a uniform-cell font measurement for the text draws.
#[derive(Default)]
struct Host {
    files: BTreeMap<String, Vec<u8>>,
    uploads: Vec<(u32, u32, u32, Vec<u8>)>,
    batches: Vec<Vec<Command>>,
    logs: Vec<String>,
    save: Arc<Mutex<SaveFiles>>,
}

impl Host {
    fn with_assets() -> Self {
        let mut files = BTreeMap::new();
        files.insert("pic/menu/map.tad".to_owned(), tad(5, 44));
        // `pic\menu\item.tad` (literal RVA `0x763bc`): the panel plus the two
        // cell frames the item body draws, and the board's row band, hover
        // pair and close-button art (segments through `0xf`).
        files.insert("pic/menu/item.tad".to_owned(), tad(7, 37));
        // `pic\menu\sys.tad` (literal RVA `0x76498`): the DATA window's frame,
        // row bands, delete strip, confirmation buttons and scrollbar
        // (segments through `0xb`).
        files.insert("pic/menu/sys.tad".to_owned(), tad(11, 16));
        // `pic\menu\ward.tad` (literal RVA `0x76450`): the two row icons.
        files.insert("pic/menu/ward.tad".to_owned(), tad(13, 4));
        // `pic\icon\tech.tad` (literal RVA `0x7664c`): the nine skill icons
        // the page selects by segment 1..9.
        files.insert("pic/icon/tech.tad".to_owned(), tad(9, 10));
        Self {
            files,
            ..Self::default()
        }
    }
}

impl FileSystem for Host {
    fn read(&mut self, _: ClientId, path: &VfsPath) -> Result<Vec<u8>> {
        if path.mount() != Mount::Asset {
            return Err(Error::NotFound);
        }
        self.files
            .get(path.relative())
            .cloned()
            .ok_or(Error::NotFound)
    }
    fn write_atomic(&mut self, _: ClientId, _: &VfsPath, _: &[u8]) -> Result<()> {
        // The installation is never a destination.
        Err(Error::Unsupported("game test owner write"))
    }
}

/// Uniform-cell font measurement: one `size_px` advance per character.
struct Faces;

impl FontLibrary for Faces {
    fn begin(&self, _: FontLoadSpec) -> Result<FontJob> {
        Err(Error::Unsupported("game font double registration"))
    }
    fn status(&self, _: FontJob) -> Result<FontLoadState> {
        Err(Error::Unsupported("game font double status"))
    }
    fn is_loaded(&self, _: &str) -> Result<bool> {
        Ok(true)
    }
    fn release_job(&self, _: FontJob) -> Result<()> {
        Ok(())
    }
    fn release_font(&self, _: FontHandle) -> Result<()> {
        Ok(())
    }
    fn resolve(&self, _: &str) -> Result<Option<FontInfo>> {
        Ok(None)
    }
    fn resolve_alias(&self, name: &str) -> Result<Option<String>> {
        Ok((name == NATIVE_FACE).then(|| "simhei".to_owned()))
    }
}

impl TextMeasurement for Faces {
    fn measure_simple(&self, _: &str, size: f32, text: &str) -> Result<TextExtent> {
        let cells = text.chars().count() as f32;
        Ok(TextExtent {
            advance: cells * size,
            line_height: size * 1.25,
            ascent: size * 0.8,
            descent: size * 0.2,
        })
    }
    fn position_simple(&self, _: &str, size: u16, text: &str) -> Result<Vec<SimpleTextPlacement>> {
        Ok(text
            .chars()
            .enumerate()
            .map(|(index, character)| SimpleTextPlacement {
                character,
                baseline: [index as f32 * f32::from(size), 0.],
            })
            .collect())
    }
}

impl HostServices for Host {
    fn now_ms(&self) -> u64 {
        0
    }
    fn submit(&mut self, _: ClientId, commands: &[Command]) -> Result<()> {
        self.batches.push(commands.to_vec());
        Ok(())
    }
    fn upload_rgba(
        &mut self,
        _: ClientId,
        id: u32,
        width: u32,
        height: u32,
        rgba: &[u8],
    ) -> Result<VfsPath> {
        self.uploads.push((id, width, height, rgba.to_vec()));
        VfsPath::new(Mount::Cache, &format!("pasture/{id}.rgba"))
    }
    fn storage(&mut self, _: ClientId) -> Result<Arc<dyn ClientStorage>> {
        Ok(Arc::new(Storage(self.save.clone())))
    }
    fn font_library(&mut self, _: ClientId) -> Result<Arc<dyn FontLibrary>> {
        Ok(Arc::new(Faces))
    }
    fn text_measurement(&mut self, _: ClientId) -> Result<Arc<dyn TextMeasurement>> {
        Ok(Arc::new(Faces))
    }
    fn append_log(&mut self, _: ClientId, message: &str) -> Result<LogReceipt> {
        self.logs.push(message.to_owned());
        Ok(LogReceipt {
            client: CLIENT,
            sequence: self.logs.len() as u64,
        })
    }
}

fn sprite(command: &Command) -> (u32, &VfsPath, Rect) {
    match command {
        Command::PutVisual { id, node } => match &node.visual {
            Visual::Sprite(sprite) => (*id, &sprite.asset, sprite.bounds),
            other => panic!("expected a sprite, got {other:?}"),
        },
        other => panic!("expected a put-visual, got {other:?}"),
    }
}

fn text_visual(command: &Command) -> (u32, crysirror_core::state::TextRun) {
    match command {
        Command::PutVisual { id, node } => match &node.visual {
            Visual::Text(run) => (*id, run.clone()),
            other => panic!("expected a text visual, got {other:?}"),
        },
        other => panic!("expected a put-visual, got {other:?}"),
    }
}

/// Every text run of one command batch, in draw order.
fn text_runs(batch: &[Command]) -> Vec<String> {
    batch
        .iter()
        .filter_map(|command| match command {
            Command::PutVisual { node, .. } => match &node.visual {
                Visual::Text(run) => Some(run.text.clone()),
                _ => None,
            },
            _ => None,
        })
        .collect()
}

fn synthetic_system() -> Vec<u8> {
    vec![0u8; data::BLOB_BYTES]
}

fn game_state(day: u32) -> GameState<CountingHook> {
    let system = SystemTable::parse(&synthetic_system()).unwrap();
    let mut game = GameState::new(system, CountingHook::default());
    game.start_campaign();
    for _ in 1..day {
        game.advance_day(&mut Host::default(), CLIENT).unwrap();
    }
    game
}

fn pointer(x: i32, y: i32) -> DataPointer {
    DataPointer {
        x,
        y,
        ..DataPointer::default()
    }
}

fn press(x: i32, y: i32) -> DataPointer {
    DataPointer {
        x,
        y,
        left_down: true,
        left_pressed: true,
        ..DataPointer::default()
    }
}

// -- the leaf's anchors ------------------------------------------------------

#[test]
fn pasture_game_menu_opens_save_screen() {
    // The recovered geometry, one constant per native literal.
    assert_eq!(SITE, 0x76398, "the pic\\menu\\map.tad literal RVA");
    assert_eq!(ITEMS, 6, "cmp edi,6 @ 0x42a337");
    assert_eq!((game::HIT_LEFT, game::HIT_RIGHT), (1168, 1246), "0x477088/0x4770b4");
    assert_eq!((game::HIT_Y, game::STEP, game::HALF_HEIGHT), (135, 82, 39));
    assert_eq!(HIGHLIGHT_SEGMENT, 6, "push 6 @ 0x42bfef");
    assert_eq!(ICON_SEGMENT, 7, "mov eax,7 @ 0x42c2d8");
    assert_eq!(GameScreen::Map.native(), 0);
    assert_eq!(GameScreen::Data.native(), 0x14);
    assert_eq!(GameScreen::Settings.native(), 0x15);
    assert_eq!(Screen::Game.native(), 2);
    // The DATA screen's close button and action bar, measured.
    assert_eq!(
        title::CLOSE_BOX,
        Rect {
            x: 1029,
            y: 102,
            width: 38,
            height: 38
        }
    );
    assert_eq!(
        (title::ACTION_X, title::ACTION_STEP, title::ACTION_TOP),
        (563, 205, 570)
    );

    // Hit mapping: centres and both inclusive edges of each of the six slots.
    let mut bar = CommandBar::new();
    assert_eq!(bar.hover(), 0, "the update clears the hover word");
    for index in 0..ITEMS {
        let center = game::HIT_Y + game::STEP * index as i32;
        for (x, y) in [
            (1207, center),
            (game::HIT_LEFT, center - game::HALF_HEIGHT),
            (game::HIT_RIGHT, center + game::HALF_HEIGHT),
        ] {
            assert_eq!(bar.hit(x, y), Some(index), "({x},{y})");
            assert_eq!(bar.pointer(x, y), Some(index));
            assert_eq!(bar.hover(), index as u32 + 1, "0x42a152 stores i+1");
            assert_eq!(
                bar.click(x, y).unwrap().map(CommandItem::index),
                Some(index)
            );
        }
    }
    // The 4-px gaps between bands and the outside are misses that keep the
    // previous hover word.
    for (x, y) in [(1207, 175), (1207, 177), (1167, 135), (1247, 135), (640, 360)] {
        assert_eq!(bar.hit(x, y), None, "({x},{y})");
        assert_eq!(bar.pointer(x, y), None);
    }
    assert_eq!(bar.hover(), 6, "a miss keeps the hover");

    // The delivery tap (device 2263,664 = logical 1207,442.67) lands in slot
    // 4's band under either reading of the design prose.
    assert_eq!(bar.hit(1207, 443), Some(4));

    // Slot 4 is the DATA entry (`0x42a2b8`); slots 0–3 stay unrecovered and
    // the sixth arm after the loop opens the settings screen (08.19).
    let data_item = CommandItem::from_index(4).unwrap();
    assert_eq!(data_item.dispatch().unwrap(), Some(CommandDispatch::Data));
    assert_eq!(
        CommandItem::from_index(5).unwrap().dispatch().unwrap(),
        Some(CommandDispatch::Settings)
    );

    // The screen machine: entering the game starts on the map screen, the bar
    // click opens the DATA screen in the save direction.
    let mut host = Host::default();
    let mut screens = Screens::new();
    screens.enter_title();
    screens.enter_game();
    assert_eq!(screens.game_screen(), GameScreen::Map);
    assert!(screens.data().is_none());
    let list = SlotList::scan(&mut host, CLIENT).unwrap();
    screens.open_game_data(DataScreen::new(list, DataDirection::Save));
    assert_eq!(screens.game_screen(), GameScreen::Data);
    let data = screens.data().expect("the DATA screen is open");
    assert_eq!(data.direction(), DataDirection::Save, "0xc4bde84 = 0 @ 0x42a2c2");
    assert_eq!(data.direction().native(), 0);
    assert_eq!(data.top(), 0);
    assert_eq!(data.selected(), 0);
    assert_eq!(data.dialog(), DataDialog::None);
    assert_eq!(data.rows().len(), 21, "21 x 0xC18 @ 0xc4beca8");

    // The bar frame: each slot's icon `7 + i`, the hovered slot's highlight
    // segment 6 under it (`0x42bfef`/`0x42c056`); the icons sit on the hit
    // strip, the highlight on its own wider quad.
    assert_eq!(
        game::icon(4),
        Rect {
            x: 1168,
            y: 424,
            width: 78,
            height: 78
        }
    );
    assert_eq!(
        game::highlight(4),
        Rect {
            x: 1012,
            y: 436,
            width: 180,
            height: 55
        }
    );
    let mut host = Host::with_assets();
    let pics = PicTable::scan(&pe_with_labels()).unwrap();
    let mut scene = Scene::new(CLIENT, pics);
    let mut bar = CommandBar::new();
    assert_eq!(bar.pointer(1207, 463), Some(4), "slot 4 is hovered");
    bar.draw(&mut scene, &mut host).expect("the bar queues");
    scene.finish(&mut host).expect("the frame submits");
    assert_eq!(host.batches.len(), 1);
    let batch = &host.batches[0];
    assert_eq!(batch.len(), 7, "six icons plus the hovered highlight");
    let expected: [(usize, Rect); 7] = [
        (7, game::icon(0)),
        (8, game::icon(1)),
        (9, game::icon(2)),
        (10, game::icon(3)),
        (6, game::highlight(4)),
        (11, game::icon(4)),
        (12, game::icon(5)),
    ];
    for (order, (segment, dest)) in expected.iter().enumerate() {
        let (id, _, bounds) = sprite(&batch[order]);
        assert_eq!(id, order as u32, "the draw order is the slot order");
        assert_eq!(bounds, *dest, "segment {segment} destination");
    }
    // The container publishes each distinct segment once.
    assert_eq!(host.uploads.len(), 7);

    // The DATA frame follows the native order: the window, its corner icon and
    // the five row separators, then the texts (the window title from the label
    // table, then the five visible rows' `DATA  %d` / `-NO DATA-`), then the
    // scrollbar and the close button. The placeholders come from the fixture
    // pool, never from game data.
    let table = crysirror_pasture::text::scan_pool(&pe_with_labels()).unwrap();
    let mut scene = Scene::new(CLIENT, PicTable::scan(&pe_with_labels()).unwrap());
    data.draw(&mut scene, &mut host, &table).expect("the DATA frame queues");
    scene.finish(&mut host).unwrap();
    let batch = &host.batches[1];
    assert_eq!(
        batch.len(),
        DATA_HEAD_FRAMES + 11 + DATA_TAIL_FRAMES,
        "the head art, the title and five rows of label and marker/day, then the tail art"
    );
    let (_, first) = text_visual(&batch[DATA_HEAD_FRAMES]);
    // The box origin and wrap width are the measured ones; the row height is
    // the shared line step (24 px face, 1.25 line height in the double).
    assert_eq!(
        first.bounds,
        Rect {
            x: title::TITLE_BOX.x,
            y: title::TITLE_BOX.y,
            width: title::TITLE_BOX.width,
            height: 30
        }
    );
    assert_eq!(
        first.text,
        "\u{3042}\u{3044}0",
        "the window title is the pool segment at 0x75190"
    );
    let (_, autosave) = text_visual(&batch[DATA_HEAD_FRAMES + 1]);
    assert_eq!(autosave.text, "DATA  0  -AUTOSAVE-");
    assert_eq!(autosave.bounds, Rect { x: 240, y: 193 - 36, width: 400, height: 25 });
    let (_, marker) = text_visual(&batch[DATA_HEAD_FRAMES + 2]);
    assert_eq!(marker.text, NO_DATA);
    assert_eq!(marker.bounds, Rect { x: 485, y: 193 - 20, width: 400, height: 35 });
    // A label id outside the table fails by name instead of drawing nothing.
    let error = title::label_id(10).unwrap_err();
    assert!(format!("{error:#}").contains("0x4a2eac"), "{error}");
}

/// The art the DATA body `0x424270` queues before its title: the window, its
/// corner icon and one separator per visible row. The scrollbar, its arrows,
/// the thumb and the close button follow the rows (the native order).
const DATA_HEAD_FRAMES: usize = 1 + 1 + VISIBLE_ROWS;
/// The art the body queues after the rows: the scrollbar, the two arrows, the
/// thumb and the close button.
const DATA_TAIL_FRAMES: usize = 5;

/// Every sprite of one command batch, in draw order.
fn frame_rects(batch: &[Command]) -> Vec<Rect> {
    batch
        .iter()
        .filter_map(|command| match command {
            Command::PutVisual { node, .. } => match &node.visual {
                Visual::Sprite(sprite) => Some(sprite.bounds),
                _ => None,
            },
            _ => None,
        })
        .collect()
}

/// The DATA draw body `0x424270` queues the window's container art before its
/// texts: `sys.tad` segment 0 for the frame, 1 for the five row separators, 2
/// for the hovered row, 3 for the selected one, 4 for an occupied row's delete
/// strip, 5/6/7 for a confirmation button, 8/9/`0xa`/`0xb` for the scrollbar;
/// `map.tad` `0xb` for the corner icon; `ward.tad` 1 and 3 for the row icons;
/// `item.tad` `8 + hover` and `0xf`/`0xe` for the action and close buttons.
#[test]
fn pasture_data_screen_draws_the_window_art() {
    let image = pe_with_labels();
    let mut host = Host::with_assets();
    // One occupied record at slot 4 (row index 4), so the strip and the two
    // row icons appear.
    let mut old = SystemTable::parse(&synthetic_system()).unwrap();
    save::record_last_slot(&mut old, Slot::Numbered(4)).unwrap();
    let mut previous = GameState::new(old.clone(), CountingHook::default());
    previous.restore_port(&game_state(2).port_bytes()).unwrap();
    save::write_slot(
        &mut host,
        CLIENT,
        Slot::Numbered(4),
        &SaveBlob::new(old.clone(), previous.port_bytes()),
    )
    .unwrap();

    let pics = PicTable::scan(&image).unwrap();
    // The three containers the art reads, by the literal RVA the native loader
    // pushes (`0x4451f7`, `0x4451d9`, `0x44518e`).
    assert_eq!(pics.path(title::DATA_SITE).unwrap(), "pic\\menu\\sys.tad");
    assert_eq!(pics.path(title::WARD_SITE).unwrap(), "pic\\menu\\ward.tad");
    assert_eq!(pics.path(MAP_RVA).unwrap(), "pic\\menu\\map.tad");
    assert_eq!(pics.path(ITEM_TAD_RVA).unwrap(), "pic\\menu\\item.tad");

    let table = crysirror_pasture::text::scan_pool(&image).unwrap();
    let list = SlotList::scan(&mut host, CLIENT).unwrap();
    assert!(list.rows()[4].occupied(), "slot 4 carries the written record");
    let mut data = DataScreen::new(list, DataDirection::Save);

    // A pointer move over row index 2 sets the row hover word (`0xc4bde98`)
    // without pressing anything.
    data.update(&DataPointer {
        x: 640,
        y: title::row_y(2),
        ..DataPointer::default()
    })
    .unwrap();

    let mut scene = Scene::new(CLIENT, pics.clone());
    data.draw(&mut scene, &mut host, &table).expect("the DATA frame queues");
    scene.finish(&mut host).unwrap();
    let batch = host.batches.last().unwrap().clone();
    let mut expected = vec![
        title::DATA_PANEL,
        title::WINDOW_ICON,
        title::row_separator(0),
        title::row_separator(1),
        title::row_separator(2),
        title::row_separator(3),
        title::row_separator(4),
        title::row_hover(2),
        title::delete_strip(4),
        title::row_icon(4, title::ROW_ICON),
        title::row_icon(4, title::ROW_ICON_ALT),
        title::SCROLLBAR_BOX,
        title::scroll_arrow(0),
        title::scroll_arrow(1),
        title::scroll_thumb(0),
        title::CLOSE_BOX,
    ];
    assert_eq!(frame_rects(&batch), expected);
    // The panel quad is the measured one: the same four `.rdata` literals as
    // the item box's panel (`187..1093 x 91..621`).
    assert_eq!(
        title::DATA_PANEL,
        Rect { x: 187, y: 91, width: 906, height: 530 }
    );
    assert_eq!(title::row_separator(0), Rect { x: 207, y: 231, width: 866, height: 4 });
    assert_eq!(title::row_hover(2), Rect { x: 204, y: 313, width: 872, height: 80 });
    assert_eq!(title::delete_strip(4), Rect { x: 1043, y: 477, width: 34, height: 72 });
    assert_eq!(title::scroll_thumb(0), Rect { x: 1103, y: 138, width: 22, height: 276 });
    // The art's click models are the hit rectangles the update body reads: the
    // hover band is the row band and the arrows sit on their own band.
    assert_eq!(title::row_hover(0).width as i32, title::ROW_RIGHT - title::ROW_LEFT);
    assert_eq!(title::scroll_arrow(1).y, title::ARROW_Y + title::ARROW_STEP - title::ARROW_HALF);
    // The containers are published once per segment: sys.tad 0, 1, 2, 4, 8, 9,
    // 0xa and 0xb, map.tad 0xb, ward.tad 1 and 3, item.tad 0xf.
    assert_eq!(host.uploads.len(), 12);

    // The confirmation path: pressing the occupied row selects it and enables
    // save/load/close, and the save button opens state 5 (`0x423e31`). The
    // action press clears the row hover word (`0x4241xx` sets `0xc4bde98` to
    // 0), so this frame keeps the marker and drops the band.
    let row_y = title::row_y(4);
    data.update(&press(640, row_y)).unwrap();
    assert_eq!(data.selected(), 5);
    assert_eq!(data.actions(), [1, 2, 3]);
    data.update(&press(title::ACTION_X, 600)).unwrap();
    assert_eq!(data.dialog(), DataDialog::SaveOverwrite);
    let mut scene = Scene::new(CLIENT, pics.clone());
    data.draw(&mut scene, &mut host, &table).unwrap();
    scene.finish(&mut host).unwrap();
    let batch = host.batches.last().unwrap().clone();
    expected = vec![
        title::DATA_PANEL,
        title::WINDOW_ICON,
        title::row_separator(0),
        title::row_separator(1),
        title::row_separator(2),
        title::row_separator(3),
        title::row_separator(4),
        // The selected row keeps its marker; the strip disappears while a row
        // is selected (`0x424c0f`).
        title::row_mark(4),
        title::row_icon(4, title::ROW_ICON),
        title::row_icon(4, title::ROW_ICON_ALT),
        // The three action buttons (`item.tad` 8), then both confirmation
        // buttons with the frame layer over each (`sys.tad` 5 and 7).
        title::action_button(0),
        title::action_button(1),
        title::action_button(2),
        title::confirm_button(0, row_y),
        title::confirm_frame(0, row_y),
        title::confirm_button(1, row_y),
        title::confirm_frame(1, row_y),
        title::SCROLLBAR_BOX,
        title::scroll_arrow(0),
        title::scroll_arrow(1),
        title::scroll_thumb(0),
        title::CLOSE_BOX,
    ];
    assert_eq!(frame_rects(&batch), expected);
    assert_eq!(title::action_button(0), Rect { x: 467, y: 570, width: 192, height: 70 });
    assert_eq!(title::confirm_button(0, row_y), Rect { x: 837, y: 494, width: 86, height: 38 });
    assert_eq!(title::confirm_frame(0, row_y), Rect { x: 835, y: 492, width: 90, height: 42 });

    // A hovered action button is `item.tad` segment 9 (`0x425645`) and a
    // hovered close button `item.tad` `0xe` (`0x4259cb`); both keep the rect.
    data.update(&press(title::ACTION_X, 600)).unwrap();
    data.update(&DataPointer {
        x: title::CLOSE_BOX.x + 1,
        y: title::CLOSE_BOX.y + 1,
        ..DataPointer::default()
    })
    .unwrap();
    assert_eq!(data.action_hover(), 1);
    assert!(data.close_hover());
    let mut scene = Scene::new(CLIENT, pics);
    data.draw(&mut scene, &mut host, &table).unwrap();
    scene.finish(&mut host).unwrap();
    let hovered = frame_rects(&host.batches.last().unwrap().clone());
    assert_eq!(hovered, expected, "the hover swaps segments, not boxes");
}

#[test]
fn pasture_command_bar_follows_native_gates() {
    // The draw body's gate pair (0x42e230/0x42e23d/0x42e244): the campaign
    // word 0xc4bdf78 is set by the new-game/continue stores (0x83bb/0x85b2),
    // which the port represents with the game mode; the script-state word
    // 0xc4bdf58 is 1 while the page loader 0x431120 holds a scripted page and
    // 0 after the page scheduler 0x315a0 runs.
    let mut screens = Screens::new();
    assert!(!screens.command_bar_gate(0), "the boot mode draws no bar");
    screens.enter_title();
    assert!(!screens.command_bar_gate(0), "the title menu is not the bar");
    screens.enter_game();
    assert!(
        screens.command_bar_gate(0),
        "game mode with an idle script opens the gate"
    );
    for script_state in 1..=3 {
        assert!(
            !screens.command_bar_gate(script_state),
            "a loaded script page closes the gate at script state {script_state}"
        );
    }

    // The scheduler's load row stores map screen state 0 and clears the hover
    // word (0xc4bdf5c/0xc4bdf88); an unmeasured screen-state word fails by
    // name instead of mapping to an invented screen.
    assert_eq!(screens.game_screen(), GameScreen::Map);
    screens.store_game_screen(0).unwrap();
    assert_eq!(screens.game_screen(), GameScreen::Map);
    let error = screens.store_game_screen(0x14).unwrap_err();
    let text = format!("{error:#}");
    assert!(text.contains("0x14"), "{text}");
    assert!(text.contains("0x42b50a"), "{text}");

    // While a scripted page waits the native gate is closed; the 08.16
    // delivery bridge keeps the bar drawable so the save step can reach the
    // DATA screen (README known difference). The gate above stays the native
    // predicate the draw path tests against the bridge.
}

#[test]
fn pasture_game_menu_unknown_item_fails_by_name() {
    for index in [ITEMS, ITEMS + 1, 99, usize::MAX] {
        let error = CommandItem::from_index(index).expect_err("an index the loop never produces");
        let text = format!("{error:#}");
        assert!(text.contains(&format!("item {index}")), "{text}");
        assert!(text.contains("0x42a337"), "the six-slot loop: {text}");
        assert!(text.contains("0x42c441"), "the draw loop: {text}");
    }
    assert_eq!(CommandItem::ALL.len(), 6);
    for index in 0..ITEMS {
        assert_eq!(CommandItem::from_index(index).unwrap().index(), index);
    }

    // Slot 0 opens the recovered commission board (`0x42a19f` stores state 4);
    // slot 2's arm stores state 6 (`0x42a22c`) and slot 3's state 7
    // (`0x42a266`), and both screens are recovered.
    assert_eq!(
        CommandItem::from_index(0).unwrap().dispatch().unwrap(),
        Some(CommandDispatch::Commission)
    );
    assert_eq!(
        CommandItem::from_index(2).unwrap().dispatch().unwrap(),
        Some(CommandDispatch::Network)
    );
    assert_eq!(
        CommandItem::from_index(3).unwrap().dispatch().unwrap(),
        Some(CommandDispatch::Skills)
    );
    // Slot 5 opens the settings screen (design 08.19: the sixth arm after the
    // six-slot loop stores state 0x15 @ 0x42a3aa); slot 4 is the DATA entry.
    assert_eq!(
        CommandItem::from_index(5).unwrap().dispatch().unwrap(),
        Some(CommandDispatch::Settings)
    );
    assert_eq!(
        CommandItem::from_index(4).unwrap().dispatch().unwrap(),
        Some(CommandDispatch::Data)
    );
    // Slot 1 stores screen state 5 (`0x42a1d1`), the item box `0x415280`.
    assert_eq!(
        CommandItem::from_index(1).unwrap().dispatch().unwrap(),
        Some(CommandDispatch::Item)
    );
}

#[test]
fn pasture_item_screen_draws_pool_names() {
    // The draw body `0x415790` reads the displayed record's name out of the
    // table at `0x47bb58` and prints it through the shared text path; the name
    // is read from the rebuilt pool, never embedded in this source.
    assert_eq!(ITEM_POOL_IDS.len(), game::ITEM_NAME_IDS.len() + 1);
    let image = pe_with_labels();
    let table = crysirror_pasture::text::scan_pool(&image).unwrap();
    let mut host = Host::with_assets();
    let mut screen = ItemScreen::new();
    assert_eq!(screen.slots(), &[ItemSlot::default(); game::SLOTS]);
    screen.place(0, 1, 2).unwrap();
    screen.place(1, 3, 9).unwrap();
    // The count caps at 99 (`cmp eax,0x63` @ `0x15cd9`): a two-digit count
    // prints as-is and a larger one is clamped, which the cap constant states.
    assert_eq!(game::COUNT_MAX, 99);

    // A left press on the first cell selects it (`0x4153f5`).
    let (centre_x, centre_y) = game::cell_centre(0);
    let update = screen.update(&press(centre_x as i32, centre_y as i32), false);
    assert!(update.hit && !update.close, "a cell press selects, it does not close");
    assert_eq!(screen.hover(), 1);
    assert_eq!(screen.selected(), 1);

    let mut scene = Scene::new(CLIENT, PicTable::scan(&image).unwrap());
    screen.draw(&mut scene, &mut host, &table).expect("the item frame queues");
    scene.finish(&mut host).unwrap();
    let batch = host.batches.last().unwrap().clone();
    // The panel, one frame per cell, one count per occupied cell, the title and
    // the selected record's name.
    assert_eq!(batch.len(), 1 + game::SLOTS + 2 + 1 + 1);
    let (_, _, panel) = sprite(&batch[0]);
    assert_eq!(panel, game::PANEL, "the panel quad");
    let (_, _, first_cell) = sprite(&batch[1]);
    assert_eq!(first_cell, game::cell_frame(0));
    let texts = text_runs(&batch);
    let title = item_placeholder(0);
    assert_eq!(texts[0], "x2", "the first cell's count (`x%d` @ 0x15d35)");
    assert_eq!(texts[1], "x9", "the second cell's count");
    assert_eq!(texts[2], title, "the screen title from the label table");
    assert_eq!(
        texts[3],
        item_placeholder(1),
        "the selected record's pool name"
    );
    assert!(
        !texts.iter().any(|text| *text == item_placeholder(3)),
        "only the selected record's name is drawn"
    );

    // Selecting the second cell swaps the name: the same pool table, read per
    // record id.
    let (centre_x, centre_y) = game::cell_centre(1);
    screen.update(&press(centre_x as i32, centre_y as i32), false);
    assert_eq!(screen.selected(), 2);
    let mut scene = Scene::new(CLIENT, PicTable::scan(&image).unwrap());
    screen.draw(&mut scene, &mut host, &table).unwrap();
    scene.finish(&mut host).unwrap();
    let texts = text_runs(&host.batches.last().unwrap().clone());
    assert_eq!(texts[3], item_placeholder(3));
    assert_eq!(texts[2], title);
}

#[test]
fn pasture_item_screen_close_paths() {
    // Entry and exit words: `0x42a1d1` stores state 5, `0x41551c`/`0x415526`
    // store state 0 and clear the bar hover.
    let mut screens = Screens::new();
    screens.enter_game();
    screens.bar_mut().pointer(1207, 217);
    assert_eq!(screens.bar().hover(), 2, "slot 1 is hovered");
    screens.open_item(ItemScreen::new());
    assert_eq!(screens.game_screen(), GameScreen::Item);
    assert_eq!(screens.game_screen().native(), 5);
    assert!(screens.close_item());
    assert_eq!(screens.game_screen(), GameScreen::Map);
    assert_eq!(screens.bar().hover(), 0, "the close clears the bar hover");
    assert!(screens.item().is_none());

    // The close box (`0x415485`): x 1029..1067, y 102..140, left press.
    let mut screen = ItemScreen::new();
    screen.place(0, 1, 1).unwrap();
    assert_eq!(game::CLOSE_BOX, Rect { x: 1029, y: 102, width: 38, height: 38 });
    let update = screen.update(&press(1048, 121), false);
    assert!(screen.close_hover());
    assert!(update.hit && update.close, "the close box left press leaves");
    let update = screen.update(&pointer(1048, 121), false);
    assert!(!update.close, "hovering the close box does not leave");

    // A right press closes only while nothing is selected (`0x4154db`).
    let right = DataPointer {
        x: 0,
        y: 0,
        right_pressed: true,
        ..DataPointer::default()
    };
    let mut screen = ItemScreen::new();
    screen.place(0, 1, 1).unwrap();
    assert!(screen.update(&right, false).close, "no selection: the right press leaves");
    let (centre_x, centre_y) = game::cell_centre(0);
    screen.update(&press(centre_x as i32, centre_y as i32), false);
    assert_eq!(screen.selected(), 1);
    let right_cell = DataPointer {
        x: centre_x as i32,
        y: centre_y as i32,
        right_pressed: true,
        ..DataPointer::default()
    };
    let update = screen.update(&right_cell, false);
    assert!(!update.close, "a right press over a cell selects, it does not leave");

    // The port's back binding closes on the same path, and a press on an empty
    // cell neither selects nor closes.
    let update = screen.update(&right_cell, true);
    assert!(update.close && update.hit, "the back binding leaves");
    let mut screen = ItemScreen::new();
    let update = screen.update(&press(centre_x as i32, centre_y as i32), false);
    assert!(!update.close && !update.hit, "an empty cell is not a hit");
    assert_eq!(screen.hover(), 0, "an empty cell holds no hover word");
    assert_eq!(screen.selected(), 0);
}

#[test]
fn pasture_item_screen_unknown_slot_stays_open_by_name() {
    let mut screen = ItemScreen::new();
    let error = screen.place(game::SLOTS, 1, 1).unwrap_err();
    let text = format!("{error:#}");
    assert!(text.contains(&format!("cell {}", game::SLOTS)), "{text}");
    assert!(text.contains("0xc4bcef4"), "the grid end bound: {text}");
    let error = screen.clear(game::SLOTS).unwrap_err();
    assert!(format!("{error:#}").contains("0xc4bce64"), "the grid start bound");

    // A record outside the recovered table fails by name, and the failure
    // leaves the cell empty.
    let error = screen
        .place(0, game::ITEM_NAME_IDS.len() + 1, 1)
        .unwrap_err();
    let text = format!("{error:#}");
    assert!(
        text.contains(&format!("record {}", game::ITEM_NAME_IDS.len() + 1)),
        "{text}"
    );
    assert!(text.contains("0x47bb58"), "the record table base: {text}");
    assert_eq!(screen.slots()[0], ItemSlot::default());

    // The box is still open after both refusals: nothing closes it and the
    // close paths stay reachable.
    let update = screen.update(&DataPointer::default(), false);
    assert!(!update.close);
    let mut screens = Screens::new();
    screens.enter_game();
    screens.open_item(screen);
    assert_eq!(screens.game_screen(), GameScreen::Item);
    assert!(screens.item().is_some());
}

#[test]
fn pasture_data_screen_save_slot_roundtrips() {
    let mut host = Host::default();
    let mut game = game_state(3);
    let list = SlotList::scan(&mut host, CLIENT).unwrap();
    let mut data = DataScreen::new(list, DataDirection::Save);

    // Select an empty numbered row: the row body enables save/load/close and
    // an empty record opens the save confirmation (`0x423aba`).
    let row_y = title::row_y(3);
    assert_eq!(data.selected(), 0);
    let update = data.update(&press(640, row_y)).unwrap();
    assert_eq!(update.outcome, None);
    assert!(update.left_hit, "the press landed on the row band");
    assert_eq!(data.selected(), 4, "the absolute 1-based row (3 + 1)");
    assert_eq!(data.actions(), [0, 0, 3], "an empty row enables close only (`0x423ab6`)");
    assert_eq!(data.dialog(), DataDialog::SaveEmpty, "the empty row asks on the save action");
    assert!(host.save.lock().unwrap().writes.is_empty(), "no write before the action");

    // The save action asks the empty-record question (`0x424119` -> state 4).
    let save_button = title::ACTION_X;
    data.update(&press(save_button, 600)).unwrap();
    assert_eq!(data.dialog(), DataDialog::SaveEmpty);
    assert!(host.save.lock().unwrap().writes.is_empty(), "a dialog is not a write");

    // Yes (`0x423fd6`) writes the slot; the adapter order is the native one:
    // system.dat[0] = slot, then the record with the live block.
    let update = data.update(&press(title::CONFIRM_X, row_y)).unwrap();
    assert_eq!(update.outcome, Some(DataOutcome::Save(Slot::Numbered(3))));
    assert!(update.left_hit);
    assert_eq!(data.selected(), 0, "the confirm clears the selection");
    assert_eq!(data.dialog(), DataDialog::None);

    save::record_last_slot(game.system_mut(), Slot::Numbered(3)).unwrap();
    let blob = SaveBlob::new(game.system().clone(), game.port_bytes());
    save::write_slot(&mut host, CLIENT, Slot::Numbered(3), &blob).unwrap();
    data.refresh(&mut host, CLIENT).unwrap();
    assert_eq!(data.rows()[3].day, Some(3));
    assert_eq!(data.rows()[3].day_text, "DAY   3");

    // Reopening the row now asks the overwrite question (state 5,
    // `0x423ad4`–`0x423ae8`), and the load action asks the load question.
    data.update(&press(640, row_y)).unwrap();
    assert_eq!(data.selected(), 4);
    data.update(&press(save_button, 600)).unwrap();
    assert_eq!(data.dialog(), DataDialog::SaveOverwrite);
    data.update(&press(title::CONFIRM_X + title::CONFIRM_STEP, row_y)).unwrap();
    assert_eq!(data.dialog(), DataDialog::None, "the second button cancels");
    assert_eq!(data.selected(), 0);

    data.update(&press(640, row_y)).unwrap();
    data.update(&press(title::ACTION_X + title::ACTION_STEP, 600)).unwrap();
    assert_eq!(data.dialog(), DataDialog::Load);
    let update = data.update(&press(title::CONFIRM_X, row_y)).unwrap();
    assert_eq!(update.outcome, Some(DataOutcome::Load(Slot::Numbered(3))));

    // The written blob carries the tracked word, so the load reads it back.
    let reopened = save::read_slot(&mut host, CLIENT, Slot::Numbered(3)).unwrap().unwrap();
    assert_eq!(save::last_slot(&reopened.system).unwrap(), 3);
    assert_eq!(rules::port_day(&reopened.port).unwrap(), 3);
    // Every write landed on the client Save mount.
    let writes = host.save.lock().unwrap().writes.clone();
    assert!(writes.iter().all(|(mount, _, _)| *mount == Mount::Save));
    assert_eq!(writes.len(), 1);
    assert_eq!(writes[0].1, "pasture_003.sav");
}

#[test]
fn pasture_data_screen_confirm_required_for_occupied() {
    let mut host = Host::default();
    let mut game = game_state(5);
    // An occupied record at slot 4 (day 2), visible in the first viewport.
    let mut old = SystemTable::parse(&synthetic_system()).unwrap();
    save::record_last_slot(&mut old, Slot::Numbered(4)).unwrap();
    let mut previous = GameState::new(old.clone(), CountingHook::default());
    previous.restore_port(&game_state(2).port_bytes()).unwrap();
    save::write_slot(
        &mut host,
        CLIENT,
        Slot::Numbered(4),
        &SaveBlob::new(old.clone(), previous.port_bytes()),
    )
    .unwrap();

    let list = SlotList::scan(&mut host, CLIENT).unwrap();
    let mut data = DataScreen::new(list, DataDirection::Save);
    let row_y = title::row_y(4);
    data.update(&press(640, row_y)).unwrap();
    assert_eq!(data.selected(), 5);
    assert_eq!(data.actions(), [1, 2, 3]);

    // Over an occupied record the save action opens state 5 and nothing is
    // written until the yes button is pressed.
    data.update(&press(title::ACTION_X, 600)).unwrap();
    assert_eq!(data.dialog(), DataDialog::SaveOverwrite);
    assert_eq!(host.save.lock().unwrap().writes.len(), 1, "no overwrite before yes");

    // No (`0x4241a8` second button) clears everything and writes nothing.
    let update = data
        .update(&press(title::CONFIRM_X + title::CONFIRM_STEP, row_y))
        .unwrap();
    assert_eq!(update.outcome, None);
    assert_eq!(data.dialog(), DataDialog::None);
    assert_eq!(data.selected(), 0);
    assert_eq!(host.save.lock().unwrap().writes.len(), 1);

    // Yes then overwrites with the live state. The live table tracks slot 4.
    data.update(&press(640, row_y)).unwrap();
    data.update(&press(title::ACTION_X, 600)).unwrap();
    assert_eq!(data.dialog(), DataDialog::SaveOverwrite);
    let update = data.update(&press(title::CONFIRM_X, row_y)).unwrap();
    assert_eq!(update.outcome, Some(DataOutcome::Save(Slot::Numbered(4))));
    save::record_last_slot(game.system_mut(), Slot::Numbered(4)).unwrap();
    save::write_slot(
        &mut host,
        CLIENT,
        Slot::Numbered(4),
        &SaveBlob::new(game.system().clone(), game.port_bytes()),
    )
    .unwrap();
    let writes = host.save.lock().unwrap().writes.clone();
    assert_eq!(writes.len(), 2);
    let reopened = save::read_slot(&mut host, CLIENT, Slot::Numbered(4)).unwrap().unwrap();
    assert_eq!(rules::port_day(&reopened.port).unwrap(), 5);

    // The load action on the same occupied row asks the load question (state
    // 6) before anything is read (`0x423f4c`).
    data.update(&press(640, row_y)).unwrap();
    data.update(&press(title::ACTION_X + title::ACTION_STEP, 600)).unwrap();
    assert_eq!(data.dialog(), DataDialog::Load);
}

#[test]
fn pasture_data_screen_delete_clears_slot() {
    let mut host = Host::default();
    // Slot 3 is occupied and tracked by system.dat[0].
    let mut system = SystemTable::parse(&synthetic_system()).unwrap();
    let game = game_state(4);
    save::record_last_slot(&mut system, Slot::Numbered(3)).unwrap();
    save::write_slot(
        &mut host,
        CLIENT,
        Slot::Numbered(3),
        &SaveBlob::new(system.clone(), game.port_bytes()),
    )
    .unwrap();

    let list = SlotList::scan(&mut host, CLIENT).unwrap();
    let mut data = DataScreen::new(list, DataDirection::Save);
    let row_y = title::row_y(3);

    // The right end of an occupied row is the delete strip (`0x42399e`): the
    // click selects the row and opens the delete question directly.
    let update = data.update(&press(1060, row_y)).unwrap();
    assert_eq!(update.outcome, None);
    assert_eq!(data.selected(), 4);
    assert_eq!(data.dialog(), DataDialog::Delete);
    assert_eq!(data.row_hover(), 4, "the viewport 1-based hover");

    // Yes (`0x423f9c`) clears the record and releases the tracked word.
    let update = data.update(&press(title::CONFIRM_X, row_y)).unwrap();
    assert_eq!(update.outcome, Some(DataOutcome::Delete(Slot::Numbered(3))));
    assert_eq!(data.selected(), 0);
    assert_eq!(data.dialog(), DataDialog::None);
    let changed = save::clear_slot(&mut host, CLIENT, Slot::Numbered(3), &mut system).unwrap();
    assert!(changed, "the deleted record was the tracked one");
    assert_eq!(save::last_slot(&system).unwrap(), save::NO_LAST_SLOT);
    assert_eq!(
        save::read_slot(&mut host, CLIENT, Slot::Numbered(3)).unwrap(),
        None,
        "the record file is gone"
    );
    data.refresh(&mut host, CLIENT).unwrap();
    assert_eq!(data.rows()[3].day, None);
    assert_eq!(data.rows()[3].day_text, NO_DATA);

    // Deleting a record that is not tracked leaves the word alone.
    save::record_last_slot(&mut system, Slot::Autosave).unwrap();
    let changed = save::clear_slot(&mut host, CLIENT, Slot::Numbered(3), &mut system).unwrap();
    assert!(!changed, "record 3 is not the tracked one");
    assert_eq!(save::last_slot(&system).unwrap(), 0, "-1 is only for the tracked record");
    assert_eq!(host.save.lock().unwrap().removes, vec!["pasture_003.sav"]);
}

#[test]
fn pasture_data_screen_top_clamps_to_sixteen() {
    let mut host = Host::default();
    let list = SlotList::scan(&mut host, CLIENT).unwrap();
    let mut data = DataScreen::new(list, DataDirection::Save);
    assert_eq!(TOP_MAX, 16, "cmpl $0x10 @ 0x423bd6");
    assert_eq!(VISIBLE_ROWS, 5, "cmp esi,5 @ 0x423b12");
    assert_eq!(title::row_y(0), 193);
    assert_eq!(title::row_y(4), 193 + 4 * 80);
    assert_eq!(
        SCROLLBAR_BOX,
        Rect {
            x: 1097,
            y: 132,
            width: 34,
            height: 448
        }
    );

    // Wheel up at the top stays at 0; wheel down clamps at 16 (`0x423b41`).
    let wheel = |up: bool, down: bool| DataPointer {
        wheel_up: up,
        wheel_down: down,
        ..DataPointer::default()
    };
    data.update(&wheel(true, false)).unwrap();
    assert_eq!(data.top(), 0);
    for _ in 0..20 {
        data.update(&wheel(false, true)).unwrap();
    }
    assert_eq!(data.top(), 16);
    for _ in 0..3 {
        data.update(&wheel(true, false)).unwrap();
    }
    assert_eq!(data.top(), 13);

    // A scrollbar click maps the pointer through 448/17 and clamps
    // (`0x423bb3`–`0x423be1`).
    assert_eq!(title::scroll_top_for(132), 0);
    assert_eq!(title::scroll_top_for(300), 6, "(300 - 132) / 26.3529 truncates");
    assert_eq!(title::scroll_top_for(580), 16, "17 clamps to 16");
    assert_eq!(title::scroll_top_for(0), 0, "a negative map clamps to 0");
    data.update(&press(1114, 300)).unwrap();
    assert_eq!(data.top(), 6);
    // The thumb travels 276 + 10 * top +/- 138 (`0x423bf6`, `0x476c7c`).
    assert!(title::thumb_hit(6, 276 + 60));
    assert!(!title::thumb_hit(6, 276 + 60 + 139));
    // The release ends the drag.
    data.update(&pointer(1114, 300)).unwrap();
    assert!(!data.dragging());

    // The vertical arrows above and below the bar step one row each
    // (`0x423cd0`–`0x423da0`): up at 113, down at 599.
    data.update(&press(1114, 599)).unwrap();
    assert_eq!(data.top(), 7);
    assert_eq!(data.arrow_hover(), 2);
    data.update(&press(1114, 113)).unwrap();
    assert_eq!(data.top(), 6);
    assert_eq!(data.arrow_hover(), 1);

    // A click on the thumb starts a drag; the drag follows the pointer while
    // the button is held and clamps at the bottom.
    data.update(&press(1114, 436)).unwrap();
    assert_eq!(data.top(), 11);
    assert!(data.dragging(), "the click landed on the thumb");
    data.update(&DataPointer {
        x: 1114,
        y: 300,
        left_down: true,
        ..DataPointer::default()
    })
    .unwrap();
    assert_eq!(data.top(), 6, "the drag follows the pointer");
    data.update(&DataPointer {
        x: 1114,
        y: 600,
        left_down: true,
        ..DataPointer::default()
    })
    .unwrap();
    assert_eq!(data.top(), 16, "the drag clamps at 16");
    data.update(&pointer(1114, 600)).unwrap();
    assert!(!data.dragging(), "the release ends the drag");
}

#[test]
fn pasture_save_system_slot_word_tracks_write() {
    // `system.dat[0]` starts at the boot word and follows every write
    // (`0x430b07`), the record file carries it, and the delete path replaces
    // it with -1 only when it removes the tracked record (`0x4310be`).
    let mut host = Host::default();
    let mut system = SystemTable::parse(&synthetic_system()).unwrap();
    assert_eq!(save::last_slot(&system).unwrap(), 0);
    assert_eq!(save::LAST_SLOT_WORD, 0);

    assert_eq!(save::record_last_slot(&mut system, Slot::Numbered(7)).unwrap(), 7);
    assert_eq!(save::last_slot(&system).unwrap(), 7);
    assert_eq!(save::slot_word(Slot::Autosave), 0, "the autosave is record 0");

    let game = game_state(2);
    save::write_slot(
        &mut host,
        CLIENT,
        Slot::Numbered(7),
        &SaveBlob::new(system.clone(), game.port_bytes()),
    )
    .unwrap();
    let reopened = save::read_slot(&mut host, CLIENT, Slot::Numbered(7)).unwrap().unwrap();
    assert_eq!(save::last_slot(&reopened.system).unwrap(), 7, "the record tracks the write");

    // Deleting the tracked record stores -1; a second delete is a no-op.
    assert!(save::release_last_slot(&mut system, Slot::Numbered(7)).unwrap());
    assert_eq!(save::last_slot(&system).unwrap(), save::NO_LAST_SLOT);
    assert!(!save::release_last_slot(&mut system, Slot::Numbered(7)).unwrap());

    // Clearing any other record keeps the word: write slot 7 again, track it,
    // then clear slot 2.
    save::record_last_slot(&mut system, Slot::Numbered(7)).unwrap();
    save::write_slot(
        &mut host,
        CLIENT,
        Slot::Numbered(2),
        &SaveBlob::new(system.clone(), game.port_bytes()),
    )
    .unwrap();
    assert!(!save::clear_slot(&mut host, CLIENT, Slot::Numbered(2), &mut system).unwrap());
    assert_eq!(save::last_slot(&system).unwrap(), 7);
    // Clearing the tracked record through the dialog path stores -1.
    assert!(save::clear_slot(&mut host, CLIENT, Slot::Numbered(7), &mut system).unwrap());
    assert_eq!(save::last_slot(&system).unwrap(), save::NO_LAST_SLOT);
    // An autosave write is record 0.
    save::record_last_slot(&mut system, Slot::Autosave).unwrap();
    assert_eq!(save::last_slot(&system).unwrap(), 0);

    // Every byte stays on the client Save mount.
    let files = host.save.lock().unwrap();
    assert!(files.writes.iter().all(|(mount, _, _)| *mount == Mount::Save));
    assert!(files.removes.iter().all(|name| name.ends_with(".sav")));
}

// -- the settings screen (design 08.19) --------------------------------------

#[test]
fn pasture_settings_volume_sliders_follow_native_geometry() {
    // The recovered geometry: radio centres x = 647 + 247 i with half-width
    // 88 and band 184..222 (0x76f38/0x76d5c/0x76c0c/0x76cc4/0x76d24); slider
    // rows y = 270 + 65 i with half-height 20 (0x76d7c/0x76bc4/0x76b30) and
    // -/+ at x = 375/945 (0x76e10/0x76ed8); track 409..911 (0x76e30/0x76ff0).
    assert_eq!(settings::UPDATE_RVA, 0x2ec50, "settings update body");
    assert_eq!(settings::DRAW_RVA, 0x2f7a0, "settings draw body");
    assert_eq!(
        (settings::RADIO_X, settings::RADIO_STEP, settings::RADIO_HALF),
        (647, 247, 88),
        "0x76f38/0x76d5c/0x76c0c"
    );
    assert_eq!(
        (settings::RADIO_TOP, settings::RADIO_BOTTOM),
        (184, 222),
        "0x76cc4/0x76d24"
    );
    assert_eq!(
        (settings::SLIDER_Y, settings::SLIDER_STEP, settings::SLIDER_HALF),
        (270, 65, 20),
        "0x76d7c/0x76bc4/0x76b30"
    );
    assert_eq!(
        (settings::SLIDER_MINUS_X, settings::SLIDER_PLUS_X),
        (375, 945),
        "0x76e10/0x76ed8"
    );
    assert_eq!(
        (settings::TRACK_LEFT, settings::TRACK_RIGHT),
        (409, 911),
        "0x76e30/0x76ff0"
    );
    assert_eq!(
        (settings::BUTTON_X, settings::BUTTON_STEP, settings::BUTTON_HALF),
        (752, 200, 96),
        "0x76f9c/0x76cec/0x76c24"
    );
    assert_eq!(
        (settings::BUTTON_TOP, settings::BUTTON_BOTTOM),
        (591 - 70, 591),
        "0x76ea4/0x76ef4"
    );
    assert_eq!(RESET_VALUE, 0x50, "0x2f3c2");
    assert_eq!(VOLUME_MAX, 0x64, "0x2efb9");

    let mut table = SystemTable::parse(&synthetic_system()).unwrap();
    // The installed blob's slots 0..4 are zero; the radio and volumes start
    // at zero and the radio word is slot 1 (0xc4ceaa4), volumes slots 2..4.
    let mut config = Settings::from_table(&table).unwrap();
    assert_eq!(config.radio(), 0);
    assert_eq!(config.volumes(), [0, 0, 0]);

    // The minus button at volume 0 is guarded out (0x2eeb8: only above 0).
    let miss_guard = config.update(&press(SLIDER_MINUS_X, SLIDER_Y), SettingsMode::Game);
    assert!(!miss_guard.changed);
    assert_eq!(config.volumes(), [0, 0, 0]);

    // The plus button steps by 10 (0x2ef2f) and clamps at 100 (0x2efb9).
    for step in 1..=VOLUME_MAX / 10 {
        let update = config.update(&press(SLIDER_MINUS_X + 570, SLIDER_Y), SettingsMode::Game);
        assert!(update.left_hit, "the + button is a screen rectangle");
        assert_eq!(update.se_site, Some(settings::SLIDER_SE_SITE), "0x2ef10");
        assert_eq!(update.voice_site, None, "slider 0 has no sample");
        assert_eq!(config.volumes()[0], step * 10);
    }
    let clamp = config.update(&press(SLIDER_MINUS_X + 570, SLIDER_Y), SettingsMode::Game);
    assert!(!clamp.changed, "100 + 10 is guarded out");
    assert_eq!(config.volumes()[0], 100);
    assert_eq!(config.gain_milli(0), 1000, "value / 100 = 1.0");

    // The track maps the click x to 0..=100 while the left button is held
    // (0x2f13b-0x2f14f); the row centre y selects the se slider (row 1 at 335).
    // First give row 1 a nonzero word so the track move changes it.
    config
        .update(&press(settings::SLIDER_PLUS_X, SLIDER_Y + settings::SLIDER_STEP), SettingsMode::Game);
    assert_eq!(config.volumes()[1], 10);
    let row = SLIDER_Y + settings::SLIDER_STEP;
    let left = config.update(
        &DataPointer {
            x: TRACK_LEFT,
            y: row,
            left_down: true,
            ..DataPointer::default()
        },
        SettingsMode::Game,
    );
    assert!(left.changed);
    assert_eq!(config.volumes()[1], 0, "(409 - 409) / 502 * 100 = 0");
    let right = config.update(
        &DataPointer {
            x: TRACK_RIGHT,
            y: row,
            left_down: true,
            ..DataPointer::default()
        },
        SettingsMode::Game,
    );
    assert!(right.changed);
    assert_eq!(config.volumes()[1], 100, "(911 - 409) / 502 * 100 = 100");
    assert_eq!(right.se_site, Some(settings::TRACK_SE_SITE), "0x2f175");
    assert_eq!(
        right.voice_site,
        Some(settings::TRACK_VOICE_SITE),
        "slider 1 replays sound\\voice\\1.wav (0x2f1d7)"
    );
    assert_eq!(settings::track_value(660), 50, "the track centre is 50");

    // The five words live in the live table: slots 1..4 only.
    config.write_words(&mut table).unwrap();
    assert_eq!(table.word(RADIO_SLOT).unwrap(), 0);
    assert_eq!(table.word(VOLUME_SLOT).unwrap(), 100);
    assert_eq!(table.word(VOLUME_SLOT + 1).unwrap(), 100);
    assert_eq!(table.word(VOLUME_SLOT + 2).unwrap(), 0);
    assert_eq!(table.word(VOLUME_SLOT + 3).unwrap(), 0, "slot 5 stays untouched");
}

#[test]
fn pasture_settings_confirm_returns_title() {
    let mut table = SystemTable::parse(&synthetic_system()).unwrap();
    table.set_word(RADIO_SLOT, 1).unwrap();
    let mut config = Settings::from_table(&table).unwrap();
    assert_eq!(config.radio(), 1, "the two-state word rides slot 1");

    // Radio 0 sets the word to 0 (0x2ecf2-0x2ed30); a repeated click is a
    // no-op besides the hover and the se replay.
    let radio = config.update(&press(settings::RADIO_X, 200), SettingsMode::Game);
    assert!(radio.changed);
    assert_eq!(config.radio(), 0);
    let again = config.update(&press(settings::RADIO_X, 200), SettingsMode::Game);
    assert!(!again.changed);

    // The bottom-right button exists only in game mode (0x2f2ee); pressing it
    // arms the confirmation flag (0x2f61c) without an outcome.
    let arm_point = (settings::BUTTON_X + settings::BUTTON_STEP, 556);
    let title_arm = config.update(&press(arm_point.0, arm_point.1), SettingsMode::Title);
    assert_eq!(title_arm.outcome, None, "title mode skips the right button");
    assert!(!title_arm.left_hit, "and does not report a hit");
    let arm = config.update(&press(arm_point.0, arm_point.1), SettingsMode::Game);
    assert_eq!(arm.outcome, None);
    assert_eq!(arm.se_site, Some(settings::BUTTON_SE_SITE), "0x2f39e");

    // The left button confirms (0x2f4e1-0x2f4f9 -> destination 0).
    let confirm = config.update(
        &press(settings::BUTTON_X, 556),
        SettingsMode::Game,
    );
    assert_eq!(confirm.outcome, Some(SettingsOutcome::ReturnTitle));
    assert_eq!(confirm.se_site, Some(settings::CONFIRM_SE_SITE), "0x2f4cc");

    // The title side confirms into a close: arm on the right is unreachable,
    // so the flag is set through the game mode and then read as title mode.
    let mut config = Settings::from_table(&table).unwrap();
    config.update(&press(arm_point.0, arm_point.1), SettingsMode::Game);
    let close = config.update(&press(settings::BUTTON_X, 556), SettingsMode::Title);
    assert_eq!(close.outcome, Some(SettingsOutcome::Close));

    // The close box leaves with se 2 (0x2f5f1); a right click leaves silently
    // (0x2f6ec).
    let mut config = Settings::from_table(&table).unwrap();
    let close = config.update(
        &press(settings::CLOSE_BOX.x + 1, settings::CLOSE_BOX.y + 1),
        SettingsMode::Game,
    );
    assert_eq!(close.outcome, Some(SettingsOutcome::Close));
    assert_eq!(close.se_site, Some(settings::CLOSE_SE_SITE), "0x2f5f1");
    let right = config.update(
        &DataPointer {
            x: 640,
            y: 360,
            right_pressed: true,
            ..DataPointer::default()
        },
        SettingsMode::Game,
    );
    assert_eq!(right.outcome, Some(SettingsOutcome::Close));
    assert_eq!(right.se_site, None, "the right path skips the replay");

    // The screen machine carries the words and drops the screen on the mode
    // switches: the game close stores the map screen, the title close clears
    // the title object, and entering the title clears the screen.
    let mut screens = Screens::new();
    screens.enter_game();
    let config = Settings::from_table(&table).unwrap();
    screens.open_settings(config);
    assert!(screens.settings().is_some());
    assert!(screens.close_settings());
    assert_eq!(screens.game_screen(), GameScreen::Map);
    assert!(screens.settings().is_none());
    screens.open_settings(Settings::from_table(&table).unwrap());
    screens.enter_title();
    assert!(screens.settings().is_none(), "enter_title drops the screen");
    assert_eq!(screens.screen(), Screen::Title);
}

#[test]
fn pasture_settings_miss_changes_nothing() {
    let mut table = SystemTable::parse(&synthetic_system()).unwrap();
    table.set_word(RADIO_SLOT, 1).unwrap();
    table.set_word(VOLUME_SLOT, 40).unwrap();
    table.set_word(VOLUME_SLOT + 1, 50).unwrap();
    table.set_word(VOLUME_SLOT + 2, 0).unwrap();
    table.set_word(7, 0xdead_beef).unwrap();
    let before = table.clone();
    let mut config = Settings::from_table(&table).unwrap();

    // Points between the radio band, the slider rows and the bottom buttons,
    // and outside every rectangle, all miss (the native comiss/jb pairs are
    // inclusive only inside their own bands; the row bands are
    // 250..290/315..355/380..420).
    for (x, y) in [
        (500, 150),
        (500, 300),
        (500, 450),
        (200, 556),
        (1200, 556),
        (640, 660),
    ] {
        let update = config.update(&press(x, y), SettingsMode::Game);
        assert_eq!(update.outcome, None, "({x},{y})");
        assert!(!update.left_hit, "({x},{y})");
        assert!(!update.changed, "({x},{y})");
        assert_eq!(update.se_site, None, "({x},{y})");
    }
    assert_eq!(config.volumes(), [40, 50, 0], "a miss keeps the words");
    config.write_words(&mut table).unwrap();
    for slot in 0..data::SLOT_COUNT {
        let same = before.word(slot).unwrap() == table.word(slot).unwrap();
        assert!(same, "slot {slot} changed by a miss");
    }
    assert_eq!(table.word(7).unwrap(), 0xdead_beef, "unnamed slots ride verbatim");

    // A corrupt word is carried, not clamped by the reader: the body clamps
    // only on change (0x2efb9), so the screen must not rewrite it; the gain
    // conversion caps at the shared model's 1000.
    table.set_word(VOLUME_SLOT, 0xffff_ffff).unwrap();
    let corrupt = Settings::from_table(&table).unwrap();
    assert_eq!(corrupt.volumes()[0], 0xffff_ffff);
    assert_eq!(corrupt.gain_milli(0), 1000);
    corrupt.write_words(&mut table).unwrap();
    assert_eq!(table.word(VOLUME_SLOT).unwrap(), 0xffff_ffff);
}

#[test]
fn pasture_settings_gain_reads_the_native_word() {
    // The three gain words are `system.dat` slots 2–4: the change path reads
    // `0xc4ceaa8 + 4 i` (0x2efff/0x2f02e on the object pairs (0,1)/(2,3)/(4,5),
    // track 0x2f231/0x2f257, reset 0x2f40a/0x2f425), the boot pass reads the
    // same words (0x440f98-0x440fed) and every voice creation reads object
    // 0/2/4 from 0xc4ceaa8/0xc4ceaac/0xc4ceab0 (0x406fd0, 0x4070a0-0x4070e2).
    // Every conversion divides by 100 (`divss 0x476c30`, read as 100.0).
    let mut table = SystemTable::parse(&synthetic_system()).unwrap();
    assert_eq!(settings::VOLUME_WORDS, 3, "the three native gain groups");
    // The installed retail blob carries zero in slots 0..4 and one from slot 5
    // (1,044 B at system\system.dat), so all three gains start at zero — not
    // at full scale. The synthetic fixture shares the zero slots.
    for group in 0..settings::VOLUME_WORDS {
        assert_eq!(settings::gain_word(&table, group).unwrap(), 0, "installed word");
        assert_eq!(
            settings::gain_milli(&table, group).unwrap(),
            0,
            "word 0 divides to gain 0.0 (0x4070d3)"
        );
    }

    table.set_word(VOLUME_SLOT, 40).unwrap();
    table.set_word(VOLUME_SLOT + 1, 80).unwrap();
    table.set_word(VOLUME_SLOT + 2, 100).unwrap();
    assert_eq!(settings::gain_word(&table, 0).unwrap(), 40, "slot 2 is bgm");
    assert_eq!(settings::gain_word(&table, 1).unwrap(), 80, "slot 3 is se");
    assert_eq!(settings::gain_word(&table, 2).unwrap(), 100, "slot 4 is voice");
    assert_eq!(settings::gain_milli(&table, 0).unwrap(), 400, "40 / 100");
    assert_eq!(settings::gain_milli(&table, 1).unwrap(), 800, "80 / 100");
    assert_eq!(settings::gain_milli(&table, 2).unwrap(), 1000, "100 / 100");
    assert_eq!(settings::word_gain_milli(0), 0);
    assert_eq!(settings::word_gain_milli(50), 500);
    assert_eq!(settings::word_gain_milli(100), 1000);

    // The screen object carries the same words and the same conversion.
    let config = Settings::from_table(&table).unwrap();
    assert_eq!(config.volumes(), [40, 80, 100]);
    assert_eq!(config.gain_milli(0), 400);
    assert_eq!(config.gain_milli(1), 800);
    assert_eq!(config.gain_milli(2), 1000);

    // A word the screen never changed can lie above 100: the native reader
    // carries it (the change path clamps only on change) and converts it as a
    // signed int, so `200` would play at 2.0 and a high-bit word at a negative
    // gain. The shared model accepts only 0..=1000, so the conversion caps
    // there instead of failing the trigger.
    table.set_word(VOLUME_SLOT, 0xffff_ffff).unwrap();
    assert_eq!(settings::gain_word(&table, 0).unwrap(), 0xffff_ffff);
    assert_eq!(settings::gain_milli(&table, 0).unwrap(), 1000);
    assert_eq!(settings::word_gain_milli(0xffff_ffff), 1000);
}

#[test]
fn pasture_settings_unknown_word_fails_by_name() {
    let table = SystemTable::parse(&synthetic_system()).unwrap();

    // The native has exactly three gain words; there is no fourth and no
    // absent-word state (system.dat is read whole at 0x40f1b), so an unknown
    // group fails by name rather than defaulting a gain.
    let error = settings::gain_word(&table, settings::VOLUME_WORDS)
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("settings gain group 3"),
        "the refusal names the group: {error}"
    );
    assert!(
        error.contains("0xc4ceaa8"),
        "the refusal lists the native words: {error}"
    );
    let error = settings::gain_milli(&table, usize::MAX)
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("has no native SystemTable word"),
        "the gain conversion carries the same refusal: {error}"
    );

    // An index past the 261-word blob fails by name as well, so neither the
    // table nor the group lookup can silently read an absent word.
    let error = table.word(data::SLOT_COUNT).unwrap_err().to_string();
    assert!(
        error.contains("out of range"),
        "the slot read names its bound: {error}"
    );
    // Index 5 is a valid slot but not a gain word: the group bound is the
    // three-volume block, not the whole blob.
    assert!(table.word(VOLUME_SLOT + 3).is_ok());
    assert!(settings::gain_word(&table, 3).is_err());
}

#[test]
fn pasture_commission_board_opens_and_closes() {
    // Slot 0's arm: `0x42a18c` tests hover word 1 and `0x42a19f` stores game
    // screen state 4; the label table's entry 0 is the title (`0x475170`).
    assert_eq!(GameScreen::Commission.native(), 4);
    assert_eq!(GameScreen::Commission.name(), "commission");
    assert_eq!(
        CommandItem::from_index(0).unwrap().dispatch().unwrap(),
        Some(CommandDispatch::Commission)
    );
    assert_eq!((game::ROW_HIT_LEFT, game::ROW_HIT_RIGHT), (962, 1052));
    assert_eq!(
        (game::ROW_HIT_Y, game::ROW_STEP, game::ROW_HALF),
        (193, 81, 21)
    );
    assert_eq!(game::COMMISSION_ROWS, 4);
    assert_eq!(game::COMMISSION_RECORD_BYTES, 0x10);
    assert_eq!(game::EMPTY_BOX, Rect { x: 440, y: 305, width: 400, height: 40 });
    assert_eq!(game::EMBLEM, Rect { x: 197, y: 97, width: 50, height: 50 });

    // The four row bands, both inclusive edges and the 4-px gaps between them.
    for slot in 0..game::COMMISSION_ROWS {
        let centre = 193 + 81 * slot as i32;
        for (x, y) in [(1007, centre), (962, centre - 21), (1052, centre + 21)] {
            assert!(game::commission_row_hit(slot, x, y), "({x},{y})");
        }
        for (x, y) in [
            (961, centre),
            (1053, centre),
            (1007, centre - 22),
            (1007, centre + 22),
        ] {
            assert!(!game::commission_row_hit(slot, x, y), "({x},{y})");
        }
    }
    assert!(!game::commission_row_hit(game::COMMISSION_ROWS, 1007, 193));

    // The empty board: the frame carries the `item.tad` panel, the `map.tad`
    // slot-0 emblem, the title, the in-place empty marker and the close art.
    let image = pe_with_commission_labels();
    let table = crysirror_pasture::text::scan_pool(&image).unwrap();
    let mut host = Host::with_assets();
    let screen = CommissionScreen::new();
    assert!(screen.is_empty());
    let mut scene = Scene::new(CLIENT, PicTable::scan(&image).unwrap());
    screen
        .draw(&mut scene, &mut host, &table, &image)
        .expect("the board frame queues");
    scene.finish(&mut host).unwrap();
    let batch = host.batches.last().unwrap().clone();
    assert_eq!(batch.len(), 5, "panel, emblem, title, empty marker, close art");
    assert_eq!(sprite(&batch[0]).2, game::PANEL, "the shared panel quad");
    assert_eq!(sprite(&batch[1]).2, game::EMBLEM, "the slot-0 icon quad");
    assert_eq!(
        text_runs(&batch),
        vec![commission_title(), commission_empty()]
    );
    let (_, title) = text_visual(&batch[2]);
    assert_eq!(
        title.bounds,
        Rect { x: game::TITLE_BOX.x, y: game::TITLE_BOX.y, width: 200, height: 30 },
        "the 24 px title box"
    );
    let (_, empty) = text_visual(&batch[3]);
    assert_eq!(
        empty.bounds,
        Rect { x: 440, y: 305, width: 400, height: 30 }
    );
    assert_eq!(sprite(&batch[4]).2, game::CLOSE_BOX, "the close-button art");

    // Entry and exit words: `0x42a19f` stores state 4, `0x41a6fe`/`0x41a708`
    // store state 0 and clear the bar hover.
    let mut screens = Screens::new();
    screens.enter_game();
    screens.bar_mut().pointer(1207, 135);
    assert_eq!(screens.bar().hover(), 1, "slot 0 is hovered");
    screens.open_commission(CommissionScreen::new());
    assert_eq!(screens.game_screen(), GameScreen::Commission);
    assert_eq!(screens.game_screen().native(), 4);
    assert!(screens.commission().is_some());
    assert!(screens.close_commission());
    assert_eq!(screens.game_screen(), GameScreen::Map);
    assert_eq!(screens.bar().hover(), 0, "the close clears the bar hover");
    assert!(screens.commission().is_none());
    // Both game entries drop the board.
    screens.open_commission(CommissionScreen::new());
    screens.enter_title();
    assert!(screens.commission().is_none());
    screens.enter_game();
    screens.open_commission(CommissionScreen::new());
    screens.enter_game();
    assert!(screens.commission().is_none());

    // Close paths: a right press anywhere (`0x41a6f5`) and a left press inside
    // the box (`0x41a6e2`–`0x41a6f3`); a left press on the empty table does
    // nothing (`testl (%edi); jle` @ `0x41a394`).
    let mut board = CommissionScreen::new();
    let update = board.update(
        &DataPointer {
            x: 640,
            y: 360,
            right_pressed: true,
            ..DataPointer::default()
        },
        1,
    );
    assert!(!board.close_hover(), "the pointer is outside the box");
    assert!(update.close && update.hit, "any right press leaves");
    let update = board.update(&press(1048, 121), 1);
    assert!(board.close_hover());
    assert!(update.close && update.hit, "the close box leaves");
    let update = board.update(&press(1007, 193), 1);
    assert_eq!(board.hover(), 0, "the empty table has no row to hover");
    assert!(!update.hit && !update.close, "the empty table consumes nothing");
    assert_eq!(update.action, None);
}

#[test]
fn pasture_commission_rows_draw_and_expire() {
    // Record ids are the ones the click table dispatches: 1..5, 6 and 7.
    for id in 0..=8 {
        let outcome = CommissionRow::new(id, 5, 1, 2);
        match id {
            1..=7 => assert_eq!(outcome.unwrap().id(), id),
            _ => {
                let text = format!("{:#}", outcome.unwrap_err());
                assert!(text.contains("0x47bcf0"), "{text}");
            }
        }
    }
    assert_eq!(game::commission_label_id(1).unwrap(), 0x4C990);
    assert_eq!(game::commission_label_id(7).unwrap(), 0x4CA88);
    assert!(game::commission_label_id(0).is_err());
    assert!(game::commission_label_id(8).is_err());
    assert_eq!(game::EXECUTION_FEE, 3000, "push $0xbb8 @ 0x41ad69");

    let image = pe_with_commission_labels();
    let table = crysirror_pasture::text::scan_pool(&image).unwrap();

    // A dated row draws its pooled label, the DAY template's `%d`, the fee
    // label plus the formatted constant, and the execute label.
    let row = CommissionRow::new(1, 5, 1, 2).unwrap();
    let mut board = CommissionScreen::new();
    let slot = board.insert(row).unwrap();
    assert_eq!(slot, 0);
    let update = board.update(&pointer(1007, 193), 4);
    assert!(!update.hit && update.action.is_none(), "hover alone dispatches nothing");
    assert_eq!(board.hover(), 1, "0x41a408 stores the 1-based row");
    let mut host = Host::with_assets();
    let mut scene = Scene::new(CLIENT, PicTable::scan(&image).unwrap());
    board.draw(&mut scene, &mut host, &table, &image).unwrap();
    scene.finish(&mut host).unwrap();
    let batch = host.batches.last().unwrap().clone();
    assert_eq!(
        text_runs(&batch),
        vec![
            commission_title(),
            commission_label(0),
            "D5Z".to_owned(),
            "FEE".to_owned(),
            "3000 P".to_owned(),
            "GO".to_owned(),
        ]
    );
    assert_eq!(
        game::commission_row_band(0),
        Rect { x: 207, y: 232, width: 866, height: 5 }
    );
    assert_eq!(
        game::commission_label_box(0, row),
        Rect { x: 265, y: 157, width: 800, height: 40 }
    );
    assert_eq!(
        game::commission_day_box(0),
        Rect { x: 265, y: 209, width: 800, height: 40 }
    );
    assert_eq!(
        game::commission_fee_label_box(0),
        Rect { x: 150, y: 189, width: 800, height: 40 }
    );
    assert_eq!(
        game::commission_fee_box(0),
        Rect { x: 260, y: 189, width: 400, height: 40 }
    );
    assert_eq!(
        game::commission_execute_box(0),
        Rect { x: 907, y: 172, width: 200, height: 40 }
    );
    assert_eq!(
        game::commission_hover_band(0, row),
        Rect { x: 207, y: 136, width: 866, height: 42 }
    );
    assert_eq!(
        game::commission_hover_chip(0, row),
        Rect { x: 962, y: 136, width: 90, height: 42 }
    );
    // The sprites in draw order: panel, emblem, row band, the two hover
    // quads, the close art.
    let rects: Vec<Rect> = batch
        .iter()
        .filter_map(|command| match command {
            Command::PutVisual { node, .. } => match &node.visual {
                Visual::Sprite(sprite) => Some(sprite.bounds),
                _ => None,
            },
            _ => None,
        })
        .collect();
    assert_eq!(
        rects,
        vec![
            game::PANEL,
            game::EMBLEM,
            game::commission_row_band(0),
            game::commission_hover_band(0, row),
            game::commission_hover_chip(0, row),
            game::CLOSE_BOX,
        ]
    );

    // The click table: 1..5 store destination 3 and target id+1 (`0x41a4ac`),
    // 6 stores state 7 (`0x41a537`), 7 keeps both outcomes of the item-array
    // guard (`0x41a593`, `0x41a60d`).
    let update = board.update(&press(1007, 193), 4);
    assert!(update.hit && !update.close);
    assert_eq!(
        update.action,
        Some(CommissionAction::Assign { destination: 3, target: 2 })
    );
    for (id, action) in [
        (6, CommissionAction::Skills { state: 7 }),
        (
            7,
            CommissionAction::Special {
                page: 0x487c80,
                state: 0xa,
            },
        ),
    ] {
        let mut board = CommissionScreen::new();
        board.insert(CommissionRow::new(id, 9, 0, 2).unwrap()).unwrap();
        let update = board.update(&press(1007, 193), 1);
        assert_eq!(update.action, Some(action), "commission {id}");
    }

    // A record with neither deadline nor art segment draws its label only
    // (`0x41aba7` jumps past the DAY/fee/execute block) at the other anchor.
    let plain = CommissionRow::new(2, 0, 0, 0).unwrap();
    let mut board = CommissionScreen::new();
    board.insert(plain).unwrap();
    let mut host = Host::with_assets();
    let mut scene = Scene::new(CLIENT, PicTable::scan(&image).unwrap());
    board.draw(&mut scene, &mut host, &table, &image).unwrap();
    scene.finish(&mut host).unwrap();
    let batch = host.batches.last().unwrap().clone();
    assert_eq!(
        text_runs(&batch),
        vec![commission_title(), commission_label(1)]
    );
    assert_eq!(
        game::commission_label_box(0, plain),
        Rect { x: 265, y: 173, width: 800, height: 40 }
    );

    // Expiry (`0x426e19`): a record leaves once the live day is not before its
    // deadline; the native shift skips the record it moves into the vacated
    // slot, so two consecutive expired rows take two passes.
    let mut board = CommissionScreen::new();
    for id in 1..=3 {
        board.insert(CommissionRow::new(id, if id == 3 { 9 } else { 3 }, 1, 2).unwrap()).unwrap();
    }
    assert_eq!(board.expire(2), 0, "day 2 is before both deadlines");
    assert_eq!(board.rows()[0].unwrap().id(), 1);
    assert_eq!(board.expire(3), 1, "the first expired row shifts the rest up");
    assert_eq!(board.rows()[0].unwrap().id(), 2);
    assert_eq!(board.expire(3), 1, "the shifted row is tested next tick");
    assert_eq!(board.rows()[0].unwrap().id(), 3);
    assert_eq!(board.expire(9), 1);
    assert!(board.is_empty());
    // The four slots are the whole array: a fifth insert fails by name.
    let mut full = CommissionScreen::new();
    for _ in 0..game::COMMISSION_ROWS {
        full.insert(CommissionRow::new(1, 9, 0, 0).unwrap()).unwrap();
    }
    let error = format!(
        "{:#}",
        full.insert(CommissionRow::new(1, 9, 0, 0).unwrap())
            .unwrap_err()
    );
    assert!(error.contains("0xc4bcef0"), "{error}");
}


// -- the network hub and the skills page (slots 2 and 3) ---------------------

/// Placeholders for the network hub's pool ids: the title plus the five
/// service labels.
fn pe_with_network_labels() -> Vec<u8> {
    let mut image = pe_with_labels();
    put_segment(&mut image, game::NETWORK_TITLE_ID, "\u{3042}\u{3044}N");
    // The native label runs sit 8..16 bytes apart, so each placeholder is one
    // kana plus one digit: two units, the pool's admission size.
    for (slot, id) in game::NETWORK_LABEL_IDS.iter().enumerate() {
        put_segment(&mut image, *id, &format!("\u{3042}{slot}"));
    }
    image
}

/// The low four hex digits of a run id, for a readable fixture placeholder.
fn hex4(id: u32) -> String {
    format!("{:04x}", id & 0xffff)
}

/// Placeholders for the skills page's pool ids: the title, the nine names, the
/// description runs and the two research templates. The shared empty run
/// (`0x4c920`) stays unwritten, so its rows have no second line.
fn pe_with_skill_labels() -> Vec<u8> {
    let mut image = pe_with_labels();
    put_segment(&mut image, game::SKILL_TITLE_ID, "\u{3042}\u{3044}S");
    // Several rows share one description run, so the placeholder is keyed by
    // the run's RVA rather than by the row that points at it.
    let mut runs: std::collections::BTreeMap<u32, String> = std::collections::BTreeMap::new();
    for (slot, row) in game::SKILL_ROWS.iter().enumerate() {
        runs.insert(row.name(), format!("\u{3042}\u{3044}T{slot}"));
        runs.insert(row.description(), format!("\u{3042}\u{3044}D{}", hex4(row.description())));
        if row.effect() != game::SKILL_NO_EFFECT_ID {
            runs.insert(row.effect(), format!("\u{3042}\u{3044}E{}", hex4(row.effect())));
        }
    }
    for (id, text) in runs {
        put_segment(&mut image, id, &text);
    }
    put_segment(&mut image, game::SKILL_RESEARCH_CONVERT_ID, "P%d>%d");
    put_segment(&mut image, game::SKILL_RESEARCH_ID, "P%d");
    image
}

#[test]
fn pasture_network_hub_opens_and_closes() {
    // Slot 2's arm (`0x42a227`) stores state 6 at `0x42a22c`; the title is
    // label-table entry 2 (`0x4a348c` + 16 -> `0x475180`).
    assert_eq!(GameScreen::Network.native(), 6);
    assert_eq!(GameScreen::Network.name(), "network");
    assert_eq!(game::NETWORK_TITLE_ID, 0x75180);
    assert_eq!(
        CommandItem::from_index(2).unwrap().dispatch().unwrap(),
        Some(CommandDispatch::Network)
    );

    // The recovered cell geometry: four columns on row 0 and slot 4 alone on
    // row 1 (the draw resets its column counter every four cells).
    assert_eq!((game::NETWORK_CELL_X, game::NETWORK_CELL_STEP_X), (291, 135));
    assert_eq!((game::NETWORK_CELL_Y, game::NETWORK_CELL_STEP_Y), (231, 157));
    assert_eq!(game::network_cell(3), (3, 0));
    assert_eq!(game::network_cell(4), (0, 1));
    assert_eq!(game::network_centre(1), (426, 231));
    assert_eq!(game::network_centre(4), (291, 388));
    assert_eq!(
        game::network_band(0),
        Rect { x: 240, y: 190, width: 102, height: 82 }
    );
    assert_eq!(
        game::network_hover(0),
        Rect { x: 235, y: 185, width: 112, height: 92 }
    );
    assert_eq!(
        game::network_label_box(0),
        Rect { x: 191, y: 271, width: 200, height: 40 }
    );
    assert_eq!(
        game::network_badge(0),
        Rect { x: 321, y: 185, width: 26, height: 26 }
    );
    assert_eq!(game::NETWORK_LABEL_IDS[0], 0x75DAC);
    assert!(game::network_label_id(5).is_err(), "the draw caps at five");
    assert_eq!(
        (game::NETWORK_SHOP_BOX, game::NETWORK_LIVE_BOX),
        (
            Rect { x: 240, y: 187, width: 102, height: 120 },
            Rect { x: 375, y: 187, width: 102, height: 120 }
        )
    );

    // The two in-game boxes: cell 1 under page 0xf, cell 2 under page 0x10.
    let mut hub = NetworkScreen::new();
    let _ = hub.update(&pointer(291, 247));
    assert_eq!(hub.hover(), 0, "no page word set");
    hub.set_page_word(game::NETWORK_SHOP_GATE);
    let update = hub.update(&pointer(291, 247));
    assert_eq!(hub.hover(), 1, "0x41927c stores hover 1");
    assert!(update.action.is_none(), "hover alone dispatches nothing");
    let _ = hub.update(&pointer(426, 247));
    assert_eq!(hub.hover(), 0, "cell 2 needs 0x10");
    let update = hub.update(&press(291, 247));
    assert!(update.hit);
    assert_eq!(
        update.action,
        Some(game::NetworkAction::Shop { page: game::NETWORK_SHOP_PAGE })
    );
    hub.set_page_word(game::NETWORK_LIVE_GATE);
    let update = hub.update(&press(426, 247));
    assert_eq!(
        update.action,
        Some(game::NetworkAction::Live { page: game::NETWORK_LIVE_PAGE })
    );
    // Inclusive edges of the box.
    hub.set_page_word(game::NETWORK_SHOP_GATE);
    let _ = hub.update(&pointer(240, 187));
    assert_eq!(hub.hover(), 1);
    let _ = hub.update(&pointer(239, 187));
    assert_eq!(hub.hover(), 0);

    // The empty hub draws its chrome: the `item.tad` panel, the `map.tad`
    // slot-2 icon, the title and the close art.
    let image = pe_with_network_labels();
    let table = crysirror_pasture::text::scan_pool(&image).unwrap();
    let mut host = Host::with_assets();
    let mut scene = Scene::new(CLIENT, PicTable::scan(&image).unwrap());
    NetworkScreen::new()
        .draw(&mut scene, &mut host, &table, &image)
        .expect("the hub frame queues");
    scene.finish(&mut host).unwrap();
    let batch = host.batches.last().unwrap().clone();
    assert_eq!(batch.len(), 4, "panel, icon, title, close art");
    assert_eq!(sprite(&batch[0]).2, game::PANEL);
    assert_eq!(sprite(&batch[1]).2, game::EMBLEM, "the slot-2 icon quad");
    assert_eq!(text_runs(&batch), vec!["\u{3042}\u{3044}N".to_owned()]);
    assert_eq!(sprite(&batch[3]).2, game::CLOSE_BOX);

    // One unlocked, hovered slot: the hover band, the band, its pooled label,
    // the badge and the close art.
    let mut hub = NetworkScreen::new();
    hub.unlock(0, 1).unwrap();
    hub.set_page_word(game::NETWORK_SHOP_GATE);
    let _ = hub.update(&pointer(291, 247));
    assert_eq!(hub.hover(), 1);
    let mut scene = Scene::new(CLIENT, PicTable::scan(&image).unwrap());
    hub.draw(&mut scene, &mut host, &table, &image)
        .expect("the hub frame queues");
    scene.finish(&mut host).unwrap();
    let batch = host.batches.last().unwrap().clone();
    assert_eq!(
        text_runs(&batch),
        vec!["\u{3042}\u{3044}N".to_owned(), "\u{3042}0".to_owned()]
    );
    assert_eq!(batch.len(), 8, "panel, icon, title, hover, band, label, badge, close");
    assert_eq!(sprite(&batch[3]).2, game::network_hover(0));
    assert_eq!(sprite(&batch[4]).2, game::network_band(0));
    assert_eq!(sprite(&batch[6]).2, game::network_badge(0));

    // The close paths: a right press and the box both leave; the bar hover is
    // cleared and the state returns to the map.
    let mut screens = Screens::new();
    screens.enter_game();
    assert_eq!(screens.bar_mut().pointer(1207, 299), Some(2), "slot 2");
    let item = screens.bar().click(1207, 299).unwrap().unwrap();
    match item.dispatch().unwrap() {
        Some(CommandDispatch::Network) => screens.open_network(NetworkScreen::new()),
        other => panic!("slot 2 dispatched {other:?}"),
    }
    assert!(screens.network().is_some());
    assert_eq!(screens.game_screen(), GameScreen::Network);
    let update = screens.network_mut().unwrap().update(&DataPointer {
        right_pressed: true,
        ..DataPointer::default()
    });
    assert!(update.close);
    assert!(screens.close_network());
    assert_eq!(screens.game_screen(), GameScreen::Map);

    screens.open_network(NetworkScreen::new());
    let update = screens
        .network_mut()
        .unwrap()
        .update(&press(game::CLOSE_BOX.x + 4, game::CLOSE_BOX.y + 4));
    assert!(update.hit && update.close);
    assert!(screens.close_network());
    assert!(screens.network().is_none());
    assert_eq!(screens.bar().hover(), 0, "the close path clears the bar hover");
}

#[test]
fn pasture_skills_page_opens_and_closes() {
    // Slot 3's arm (`0x42a256`) stores state 7 at `0x42a266`; the title is
    // label-table entry 3 (`0x4a348c` + 24 -> `0x475188`).
    assert_eq!(GameScreen::Skills.native(), 7);
    assert_eq!(GameScreen::Skills.name(), "skills");
    assert_eq!(game::SKILL_TITLE_ID, 0x75188);
    assert_eq!(game::SKILL_ICON_SITE, 0x7664C);
    assert_eq!(
        CommandItem::from_index(3).unwrap().dispatch().unwrap(),
        Some(CommandDispatch::Skills)
    );

    // The nine rows of `0x47bfa8`: prerequisite, research cost, funds, ids.
    assert_eq!(game::SKILL_ROWS.len(), game::SKILLS);
    assert_eq!(game::SKILL_ROWS[0].prerequisite(), 0);
    assert_eq!(game::SKILL_ROWS[1].prerequisite(), 1);
    assert_eq!(game::SKILL_ROWS[2].funds(), 10000);
    assert_eq!(game::SKILL_ROWS[3].funds(), 30000);
    assert_eq!(game::SKILL_ROWS[4].points(), 0);
    assert_eq!(game::SKILL_ROWS[6].prerequisite(), 6);
    assert_eq!(game::SKILL_ROWS[8].id(), 0xA);
    assert_eq!(game::SKILL_CENTRES[0], (252, 213));
    assert_eq!(game::SKILL_CENTRES[4], (990, 213));
    assert_eq!(game::SKILL_CENTRES[8], (560, 392));
    assert_eq!(game::SKILL_POINT_VALUE, 500, "imull $0x1f4 @ 0x41f6f6");

    // The icon hit strip is inclusive on the +/-33 extent.
    assert!(game::skill_hit(0, 252, 213));
    assert!(game::skill_hit(0, 219, 180));
    assert!(!game::skill_hit(0, 218, 213));
    assert!(!game::skill_hit(game::SKILLS, 252, 213));

    // A click checks the prerequisite and the two counters in the native
    // order; a learned skill does nothing.
    let mut page = SkillsScreen::new();
    page.set_resources(SkillResources { points: 20, funds: 0 });
    let update = page.update(&pointer(252, 213));
    assert_eq!(page.hover(), 1);
    assert!(update.action.is_none(), "hover alone dispatches nothing");
    let update = page.update(&press(252, 213));
    assert_eq!(
        update.action,
        Some(SkillAction::Learn {
            skill: 0,
            points: 5,
            funds: 0,
            removes_commission: None,
            unlocks_service: None,
        })
    );
    // Skill 3 requires skill 3 (1-based), which is unlearned: se 3.
    let update = page.update(&press(637, 213));
    assert_eq!(
        update.action,
        Some(SkillAction::Requires { skill: 3, prerequisite: 3 })
    );
    // Skill 3's 10000-point/30000-fund purchase carries the commission-6
    // removal (`cmpl $2,%esi` @ 0x41f7b0).
    page.set_resources(SkillResources { points: 50, funds: 50000 });
    let update = page.update(&press(497, 213));
    assert_eq!(
        update.action,
        Some(SkillAction::Learn {
            skill: 2,
            points: 10,
            funds: 10000,
            removes_commission: Some(6),
            unlocks_service: None,
        })
    );
    // With skill 3 learned the prerequisite passes, but 20000 funds are short
    // of the 30000 the fourth skill costs.
    page.grant(2).unwrap();
    page.set_resources(SkillResources { points: 50, funds: 20000 });
    let update = page.update(&press(637, 213));
    assert_eq!(
        update.action,
        Some(SkillAction::Unaffordable { skill: 3, points: 10, funds: 30000 })
    );
    // The second side effect: skill 6 unlocks network slot 5 (`0xc4bc3dc`).
    page.set_resources(SkillResources { points: 50, funds: 50000 });
    let update = page.update(&press(252, 352));
    assert_eq!(
        update.action,
        Some(SkillAction::Learn {
            skill: 5,
            points: 5,
            funds: 0,
            removes_commission: None,
            unlocks_service: Some(4),
        })
    );
    // The point-exchange skill (index 4) converts instead of learning, and
    // with no points held it falls into the failure path.
    page.set_resources(SkillResources { points: 3, funds: 0 });
    let update = page.update(&press(990, 213));
    assert_eq!(
        update.action,
        Some(SkillAction::Exchange { skill: 4, points: 3, funds: 1500 })
    );
    page.set_resources(SkillResources { points: 0, funds: 0 });
    let update = page.update(&press(990, 213));
    assert_eq!(update.action, Some(SkillAction::NoPoints { skill: 4 }));
    // A learned skill sets the hover and leaves before the press is read.
    page.grant(0).unwrap();
    let update = page.update(&press(252, 213));
    assert!(update.action.is_none(), "a learned skill leaves before the press");
    assert!(!update.hit, "a learned skill consumes nothing");

    // The empty page draws its chrome, the research line, nine frames, nine
    // atlas icons and the four availability badges of the prerequisite-free
    // skills (0, 2, 4 and 5).
    let image = pe_with_skill_labels();
    let table = crysirror_pasture::text::scan_pool(&image).unwrap();
    let mut host = Host::with_assets();
    let page = SkillsScreen::new();
    let mut scene = Scene::new(CLIENT, PicTable::scan(&image).unwrap());
    page.draw(&mut scene, &mut host, &table, &image)
        .expect("the page frame queues");
    scene.finish(&mut host).unwrap();
    let batch = host.batches.last().unwrap().clone();
    assert_eq!(text_runs(&batch), vec!["\u{3042}\u{3044}S", "P0"]);
    assert_eq!(batch.len(), 4 + 9 + 9 + 4 + 1, "chrome, frames, icons, badges, close");
    assert_eq!(
        sprite(&batch[4]).2,
        game::square(252, 213, game::SKILL_HIT_HALF),
        "the unlearned frame"
    );
    assert_eq!(
        sprite(&batch[5]).2,
        game::square(252, 213, game::SKILL_ICON_HALF),
        "the atlas icon quad"
    );
    assert_eq!(
        sprite(&batch[6]).2,
        game::square(252 + game::SKILL_BADGE_X, 213 + game::SKILL_BADGE_Y, game::SKILL_BADGE_HALF),
        "skill 0's availability badge"
    );

    // A hovered skill adds its pooled name and the description line; skill 0's
    // second run is the shared empty run and draws nothing.
    let mut page = SkillsScreen::new();
    let _ = page.update(&pointer(252, 213));
    assert_eq!(page.hover(), 1);
    let mut scene = Scene::new(CLIENT, PicTable::scan(&image).unwrap());
    page.draw(&mut scene, &mut host, &table, &image)
        .expect("the page frame queues");
    scene.finish(&mut host).unwrap();
    let batch = host.batches.last().unwrap().clone();
    assert_eq!(
        text_runs(&batch),
        vec![
            "\u{3042}\u{3044}S".to_owned(),
            "P0".to_owned(),
            "\u{3042}\u{3044}T0".to_owned(),
            format!("\u{3042}\u{3044}D{}", hex4(game::SKILL_ROWS[0].description())),
        ]
    );
    let (_, name) = text_visual(&batch[26]);
    assert_eq!(
        (name.bounds.x, name.bounds.y, name.bounds.width),
        (game::SKILL_INFO_BOX.x, game::SKILL_INFO_BOX.y, game::SKILL_INFO_BOX.width)
    );
    let (_, description) = text_visual(&batch[27]);
    assert_eq!(description.bounds.y, game::SKILL_DESCRIPTION_Y);
    assert_eq!(sprite(&batch[28]).2, game::CLOSE_BOX);

    // A learned skill swaps the frame's footprint for the 32 px segment 0x23
    // and its badge stays while the prerequisite is met.
    page.grant(0).unwrap();
    let mut scene = Scene::new(CLIENT, PicTable::scan(&image).unwrap());
    page.draw(&mut scene, &mut host, &table, &image)
        .expect("the page frame queues");
    scene.finish(&mut host).unwrap();
    let batch = host.batches.last().unwrap().clone();
    assert_eq!(
        sprite(&batch[4]).2,
        game::square(252, 213, game::SKILL_LEARNED_HALF),
        "the learned frame is 32 px"
    );

    // The close paths: a right press and the box both leave; the bar hover is
    // cleared and the state returns to the map.
    let mut screens = Screens::new();
    screens.enter_game();
    let item = screens.bar().click(1207, 135 + 82 * 3).unwrap().unwrap();
    match item.dispatch().unwrap() {
        Some(CommandDispatch::Skills) => screens.open_skills(SkillsScreen::new()),
        other => panic!("slot 3 dispatched {other:?}"),
    }
    assert!(screens.skills().is_some());
    assert_eq!(screens.game_screen(), GameScreen::Skills);
    let update = screens.skills_mut().unwrap().update(&DataPointer {
        right_pressed: true,
        ..DataPointer::default()
    });
    assert!(update.close);
    assert!(screens.close_skills());
    assert_eq!(screens.game_screen(), GameScreen::Map);

    screens.open_skills(SkillsScreen::new());
    let update = screens
        .skills_mut()
        .unwrap()
        .update(&press(game::CLOSE_BOX.x + 4, game::CLOSE_BOX.y + 4));
    assert!(update.hit && update.close);
    assert!(screens.close_skills());
    assert_eq!(screens.bar().hover(), 0, "the close path clears the bar hover");
}

/// The screen-state gate: a game sub-screen owns the frame, so the adapter's
/// story poll must not consume pointer edges while one is open (the native
/// script loop is suspended in those states). The delivery modal chain's
/// non-passthrough step is this gate's end-to-end evidence.
#[test]
fn pasture_subscreen_open_tracks_the_data_screen() {
    let mut screens = Screens::new();
    screens.enter_title();
    screens.enter_game();
    assert!(!screens.subscreen_open(), "no sub-screen at the map");
    let mut host = Host::default();
    let list = SlotList::scan(&mut host, CLIENT).unwrap();
    screens.open_game_data(DataScreen::new(list, DataDirection::Save));
    assert!(screens.subscreen_open(), "the DATA screen owns the frame");
    screens.close_data();
    assert!(!screens.subscreen_open(), "closing the DATA screen returns the frame");
}
