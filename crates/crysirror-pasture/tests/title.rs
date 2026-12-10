// Copyright (c) 2026 CrySirror contributors. MIT; see LICENSE.
//! Title menu, title frame and DATA-list contracts of the implemented title
//! archive.
//!
//! Every fixture is synthetic: the executable image carries only a
//! `pic\title.tad` literal at the recovered RVA, the container holds generated
//! PNGs, and the save slots are written through a client Save double. The
//! reference executable is never run and no game file enters the repository.

use std::{
    cell::Cell,
    collections::BTreeMap,
    path::PathBuf,
    sync::{Arc, Mutex},
};

use crysirror_core::{
    path::{Mount, VfsPath},
    service::{
        buttons, ClientStorage, FileSystem, FontHandle, FontInfo, FontJob, FontLibrary,
        FontLoadSpec, FontLoadState, HostServices, InputFrame, LogReceipt, SimpleTextPlacement,
        TextExtent, TextMeasurement,
    },
    state::{ClientId, Color, Command, Rect, Visual},
    vm::{VmAdapter, VmYield},
};
use crysirror_image::{ImageSurface, encode_png};
use crysirror_pasture::{
    adapter::{Config, PastureVm, Screen, Screens},
    data::{self, SystemTable},
    input,
    render::{PicTable, Scene, NATIVE_FACE},
    rules::{self, CountingHook, GameState},
    save::{self, SaveBlob, Slot},
    text,
    title::{
        self, bar, strip, ListMode, SlotCommand, SlotList, TitleItem, TitleScreen, LOGO_BOX,
        MENU_BAR_LEFT, MENU_BAR_RIGHT, MENU_HIGHLIGHT_SEGMENT, MENU_HIT_LEFT, MENU_HIT_RIGHT,
        MENU_HALF_HEIGHT, MENU_ITEMS, MENU_QUAD_LEFT, MENU_QUAD_RIGHT, MENU_SEGMENTS,
        MENU_SELECTED_Y, MENU_STEP, MENU_STRIP_HALF, MENU_Y, NO_DATA, SITE,
    },
    vm::Machine,
};

const CLIENT: ClientId = ClientId(7);

fn at(x: i32, y: i32) -> InputFrame {
    InputFrame {
        buttons_down: 0,
        buttons_pressed: 0,
        pointer_x: x,
        pointer_y: y,
    }
}

// -- synthetic PE and container fixtures -------------------------------------

const IMAGE_BASE: u32 = 0x400000;
const RDATA_VA: u32 = 0x1000;
const RDATA_RAW: usize = 0x200;
/// RVA of the `pic\title.tad` literal the port addresses (`0x45161`).
const TITLE_RVA: u32 = 0x76348;
const RDATA_SIZE: usize = (TITLE_RVA - RDATA_VA) as usize + 0x40;

/// Build a PE32 image whose `.rdata` is zero except at `content`.
fn pe_with_rdata(content: &[u8]) -> Vec<u8> {
    assert!(content.len() <= RDATA_SIZE);
    let mut image = vec![0u8; RDATA_RAW + RDATA_SIZE];
    image[..2].copy_from_slice(b"MZ");
    image[0x3c..0x40].copy_from_slice(&0x80u32.to_le_bytes());

    let pe = 0x80usize;
    image[pe..pe + 4].copy_from_slice(b"PE\0\0");
    image[pe + 4..pe + 6].copy_from_slice(&0x14cu16.to_le_bytes());
    image[pe + 6..pe + 8].copy_from_slice(&1u16.to_le_bytes());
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

    image[RDATA_RAW..RDATA_RAW + content.len()].copy_from_slice(content);
    image
}

/// The recovered literal table: `pic\title.tad` at RVA `0x76348`.
fn title_pictures() -> PicTable {
    let mut content = vec![0u8; (TITLE_RVA - RDATA_VA) as usize];
    for unit in "pic\\title.tad".encode_utf16() {
        content.extend_from_slice(&unit.to_le_bytes());
    }
    content.extend_from_slice(&[0, 0]);
    PicTable::scan(&pe_with_rdata(&content)).expect("the synthetic table scans")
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

/// The same container built from explicit surfaces, so a fixture can carry a
/// segment whose shape lives in its alpha channel.
fn tad_of(surfaces: &[ImageSurface]) -> Vec<u8> {
    let pngs: Vec<Vec<u8>> = surfaces
        .iter()
        .map(|surface| encode_png(surface).unwrap())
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

/// Client Save namespace contents, plus every write the port performed.
#[derive(Default)]
struct SaveFiles {
    writes: Vec<(Mount, String, Vec<u8>)>,
    bytes: BTreeMap<String, Vec<u8>>,
}

struct Storage(Arc<Mutex<SaveFiles>>);

impl ClientStorage for Storage {
    fn read(&self, path: &VfsPath) -> crysirror_core::Result<Vec<u8>> {
        assert_eq!(path.mount(), Mount::Save);
        self.0
            .lock()
            .unwrap()
            .bytes
            .get(path.relative())
            .cloned()
            .ok_or(crysirror_core::Error::NotFound)
    }
    fn write_atomic(&self, path: &VfsPath, data: &[u8]) -> crysirror_core::Result<()> {
        assert_eq!(path.mount(), Mount::Save);
        let mut files = self.0.lock().unwrap();
        files
            .writes
            .push((path.mount(), path.relative().to_owned(), data.to_vec()));
        files.bytes.insert(path.relative().to_owned(), data.to_vec());
        Ok(())
    }
    fn remove(&self, _: &VfsPath) -> crysirror_core::Result<()> {
        Err(crysirror_core::Error::ReadOnly)
    }
    fn list(&self, _: Mount, _: &str) -> crysirror_core::Result<Vec<String>> {
        Ok(Vec::new())
    }
}

/// Host double: asset reads from a map, uploads and batches recorded, writes
/// only through the client Save namespace.
#[derive(Default)]
struct Host {
    files: BTreeMap<String, Vec<u8>>,
    uploads: Vec<(u32, u32, u32, Vec<u8>)>,
    batches: Vec<Vec<Command>>,
    save: Arc<Mutex<SaveFiles>>,
}

impl Host {
    fn with_title() -> Self {
        let mut files = BTreeMap::new();
        files.insert("pic/title.tad".to_owned(), tad(3, 8));
        Self {
            files,
            ..Self::default()
        }
    }
}

impl FileSystem for Host {
    fn read(&mut self, _: ClientId, path: &VfsPath) -> crysirror_core::Result<Vec<u8>> {
        if path.mount() != Mount::Asset {
            return Err(crysirror_core::Error::NotFound);
        }
        self.files
            .get(path.relative())
            .cloned()
            .ok_or(crysirror_core::Error::NotFound)
    }
    fn write_atomic(&mut self, _: ClientId, _: &VfsPath, _: &[u8]) -> crysirror_core::Result<()> {
        // The installation is never a destination: any owner-level write fails
        // the test instead of passing silently.
        Err(crysirror_core::Error::Unsupported("title test owner write"))
    }
}

impl HostServices for Host {
    fn now_ms(&self) -> u64 {
        0
    }
    fn submit(&mut self, _: ClientId, commands: &[Command]) -> crysirror_core::Result<()> {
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
    ) -> crysirror_core::Result<VfsPath> {
        self.uploads.push((id, width, height, rgba.to_vec()));
        VfsPath::new(Mount::Cache, &format!("pasture/{id}.rgba"))
    }
    fn storage(&mut self, _: ClientId) -> crysirror_core::Result<Arc<dyn ClientStorage>> {
        Ok(Arc::new(Storage(self.save.clone())))
    }
}

fn sprite(command: &Command) -> (u32, &VfsPath, Rect, Color) {
    match command {
        Command::PutVisual { id, node } => match &node.visual {
            Visual::Sprite(sprite) => (*id, &sprite.asset, sprite.bounds, sprite.tint),
            other => panic!("expected a sprite, got {other:?}"),
        },
        other => panic!("expected a put-visual, got {other:?}"),
    }
}

fn synthetic_system() -> Vec<u8> {
    let mut bytes = Vec::with_capacity(data::BLOB_BYTES);
    for slot in 0..data::SLOT_COUNT {
        bytes.extend_from_slice(&u32::from(slot >= 5).to_le_bytes());
    }
    bytes
}

// -- installed-folder host double --------------------------------------------

/// The shared text face over a uniform cell: one `size_px` advance per
/// character, so the native boxes wrap at a test constant and the draw path
/// (not a font engine) is what the end-to-end tick exercises.
struct Face;

impl FontLibrary for Face {
    fn begin(&self, _: FontLoadSpec) -> crysirror_core::Result<FontJob> {
        Err(crysirror_core::Error::Unsupported("title font double registration"))
    }
    fn status(&self, _: FontJob) -> crysirror_core::Result<FontLoadState> {
        Err(crysirror_core::Error::Unsupported("title font double status"))
    }
    fn is_loaded(&self, _: &str) -> crysirror_core::Result<bool> {
        Ok(false)
    }
    fn release_job(&self, _: FontJob) -> crysirror_core::Result<()> {
        Ok(())
    }
    fn release_font(&self, _: FontHandle) -> crysirror_core::Result<()> {
        Ok(())
    }
    fn resolve(&self, _: &str) -> crysirror_core::Result<Option<FontInfo>> {
        Ok(None)
    }
    fn resolve_alias(&self, name: &str) -> crysirror_core::Result<Option<String>> {
        Ok((name == NATIVE_FACE).then(|| "simhei".to_owned()))
    }
}

impl TextMeasurement for Face {
    fn measure_simple(&self, _: &str, size: f32, text: &str) -> crysirror_core::Result<TextExtent> {
        let cells = text.chars().count() as f32;
        Ok(TextExtent {
            advance: cells * size,
            line_height: size * 1.25,
            ascent: size * 0.8,
            descent: size * 0.2,
        })
    }
    fn position_simple(
        &self,
        _: &str,
        size: u16,
        text: &str,
    ) -> crysirror_core::Result<Vec<SimpleTextPlacement>> {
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

/// Host double over an installed game folder for one end-to-end tick.
///
/// Only `Mount::Asset` reads touch the folder, and only the bytes the port
/// addresses (the executable, `system/system.dat`, `pic\*.tad`); every write
/// is refused, so the installation is never a destination. The Save namespace
/// is the in-memory double above and the clock advances one 16 ms tick per
/// poll, so a frame that depended on time would differ between ticks.
struct InstallHost {
    root: PathBuf,
    now: Cell<u64>,
    uploads: u32,
    batches: Vec<Vec<Command>>,
    save: Arc<Mutex<SaveFiles>>,
}

impl InstallHost {
    fn new(root: PathBuf) -> Self {
        Self {
            root,
            now: Cell::new(0),
            uploads: 0,
            batches: Vec::new(),
            save: Arc::default(),
        }
    }
}

impl FileSystem for InstallHost {
    fn read(&mut self, _: ClientId, path: &VfsPath) -> crysirror_core::Result<Vec<u8>> {
        if path.mount() != Mount::Asset {
            return Err(crysirror_core::Error::NotFound);
        }
        std::fs::read(self.root.join(path.relative()))
            .map_err(|_| crysirror_core::Error::NotFound)
    }
    fn write_atomic(&mut self, _: ClientId, _: &VfsPath, _: &[u8]) -> crysirror_core::Result<()> {
        Err(crysirror_core::Error::Unsupported("install host double writes"))
    }
}

impl HostServices for InstallHost {
    fn now_ms(&self) -> u64 {
        let now = self.now.get() + 16;
        self.now.set(now);
        now
    }
    fn submit(&mut self, _: ClientId, commands: &[Command]) -> crysirror_core::Result<()> {
        self.batches.push(commands.to_vec());
        Ok(())
    }
    fn upload_rgba(
        &mut self,
        _: ClientId,
        id: u32,
        _width: u32,
        _height: u32,
        _rgba: &[u8],
    ) -> crysirror_core::Result<VfsPath> {
        self.uploads += 1;
        VfsPath::new(Mount::Cache, &format!("pasture/{id}.rgba"))
    }
    fn storage(&mut self, _: ClientId) -> crysirror_core::Result<Arc<dyn ClientStorage>> {
        Ok(Arc::new(Storage(self.save.clone())))
    }
    fn font_library(&mut self, _: ClientId) -> crysirror_core::Result<Arc<dyn FontLibrary>> {
        Ok(Arc::new(Face))
    }
    fn text_measurement(&mut self, _: ClientId) -> crysirror_core::Result<Arc<dyn TextMeasurement>> {
        Ok(Arc::new(Face))
    }
    fn append_log(&mut self, _: ClientId, _: &str) -> crysirror_core::Result<LogReceipt> {
        Ok(LogReceipt {
            client: CLIENT,
            sequence: self.batches.len() as u64,
        })
    }
}

// -- the leaf's anchors ------------------------------------------------------

#[test]
fn pasture_title_menu_hit_maps_five_items() {
    // The recovered geometry, one constant per native literal.
    assert_eq!(SITE, 0x76348, "the pic\\title.tad literal RVA");
    assert_eq!(MENU_ITEMS, 5, "cmp edi,5 at 0x4440d9");
    assert_eq!(MENU_SEGMENTS, [3, 4, 5, 6, 7], "the five bar segments");
    assert_eq!((MENU_HIT_LEFT, MENU_HIT_RIGHT), (902, 1152), "0x476fe8/0x47707c");
    assert_eq!((MENU_Y, MENU_SELECTED_Y, MENU_STEP), (238, 254, 85));
    assert_eq!(MENU_HALF_HEIGHT, 30, "0x476b54");
    assert_eq!(LOGO_BOX, Rect { x: 858, y: 84, width: 338, height: 106 });
    assert_eq!(title::CANVAS, Rect { x: 0, y: 0, width: 1280, height: 720 });

    let mut screen = TitleScreen::new();
    assert_eq!(screen.selected(), 0, "the cleared title object");
    for index in 0..MENU_ITEMS {
        let center = MENU_Y + MENU_STEP * index as i32;
        // Centre, both inclusive corners and the item's own segment.
        for (x, y) in [
            (1027, center),
            (MENU_HIT_LEFT, center - MENU_HALF_HEIGHT),
            (MENU_HIT_RIGHT, center + MENU_HALF_HEIGHT),
        ] {
            assert_eq!(screen.hit(x, y), Some(index), "point ({x},{y})");
            assert_eq!(screen.hover(x, y), Some(index));
            assert_eq!(
                screen.selected(),
                index as u32 + 1,
                "the selection is stored 1-based (0x443f92)"
            );
            assert_eq!(screen.click(x, y).unwrap(), Some(TitleItem::ALL[index]));
        }
        assert_eq!(TitleItem::ALL[index].index(), index);
        assert_eq!(MENU_SEGMENTS[index], 3 + index, "the bar segment");
    }

    // The click routes carry the native effects: item 0 starts, item 4 exits.
    assert_eq!(screen.click(1027, MENU_Y).unwrap(), Some(TitleItem::Start));
    assert_eq!(
        screen.click(1027, MENU_Y + MENU_STEP * 4).unwrap(),
        Some(TitleItem::Quit)
    );

    // A label is the native 250-px quad `0x3ed1999a`/`0x3f4ccccd` = `902..1152`
    // (the hit rectangle's own span), a 60-px band at `238 + 85i`; the selected
    // item's ribbon is the 290-px quad `0x76830`/`0x76a14` = `882..1172`
    // (`push 2` at `0x4458a`), a 26-px band at `254 + 85i` (`0x76d68`,
    // `0x76b18`).
    assert_eq!((MENU_BAR_LEFT, MENU_BAR_RIGHT), (902, 1152), "0x3ed1999a/0x3f4ccccd");
    assert_eq!((MENU_QUAD_LEFT, MENU_QUAD_RIGHT), (882, 1172), "0x76830/0x76a14");
    assert_eq!(
        (MENU_BAR_LEFT, MENU_BAR_RIGHT),
        (MENU_HIT_LEFT, MENU_HIT_RIGHT),
        "the label quad is the hit rectangle"
    );
    assert_eq!(MENU_HIGHLIGHT_SEGMENT, 2, "push 2 at 0x4458a");
    assert_eq!(bar(0), Rect { x: 902, y: 208, width: 250, height: 60 });
    assert_eq!(bar(4), Rect { x: 902, y: 548, width: 250, height: 60 });
    assert_eq!(strip(0), Rect { x: 882, y: 241, width: 290, height: 26 });
    assert_eq!(strip(4), Rect { x: 882, y: 581, width: 290, height: 26 });

    // A miss leaves the selection exactly as it was.
    screen.clear();
    assert_eq!(screen.hit(1027, 280), None, "the gap between bars");
    assert_eq!(screen.selected(), 0);
}

#[test]
fn pasture_title_menu_unknown_item_fails_by_name() {
    for index in [MENU_ITEMS, MENU_ITEMS + 1, 99, usize::MAX] {
        let error = TitleItem::from_index(index).expect_err("an item the loop never produces");
        let text = format!("{error:#}");
        assert!(text.contains(&format!("item {index}")), "{text}");
        assert!(text.contains("0x43f30"), "the dispatch loop site: {text}");
        assert!(text.contains("0x4451d"), "the 1-based compare: {text}");
    }
    assert_eq!(TitleItem::ALL.len(), 5);
    for index in 0..MENU_ITEMS {
        assert_eq!(TitleItem::from_index(index).unwrap().index(), index);
    }
}

#[test]
fn pasture_title_frame_draws_native_segments() {
    let mut host = Host::with_title();
    let atlas = crysirror_pasture::image::decode_tad(&tad(3, 8)).unwrap();
    let mut scene = Scene::new(CLIENT, title_pictures());
    let mut screen = TitleScreen::new();
    assert_eq!(screen.hover(1027, MENU_Y), Some(0), "item 0 is selected");

    screen.draw(&mut scene, &mut host).expect("the title frame queues");
    scene.finish(&mut host).expect("the frame submits");

    // One WM_TIMER dispatch is one batch: background, logo, then the selected
    // item's ribbon (segment 2) before its label, then the other four labels.
    assert_eq!(host.batches.len(), 1);
    let batch = &host.batches[0];
    assert_eq!(batch.len(), 8);
    let expected: [(usize, Rect); 8] = [
        (title::BACKGROUND_SEGMENT, title::CANVAS),
        (title::LOGO_SEGMENT, LOGO_BOX),
        (MENU_HIGHLIGHT_SEGMENT, strip(0)),
        (3, bar(0)),
        (4, bar(1)),
        (5, bar(2)),
        (6, bar(3)),
        (7, bar(4)),
    ];
    let mut uploads = 0;
    for (order, (segment, dest)) in expected.iter().enumerate() {
        let (id, asset, bounds, tint) = sprite(&batch[order]);
        assert_eq!(id, order as u32, "the draw order is the slot order");
        assert_eq!(bounds, *dest, "segment {segment} destination");
        assert_eq!(tint, title::TINT);
        if uploads == 0 || Some(segment) != expected.get(order.wrapping_sub(1)).map(|row| &row.0) {
            assert_eq!(
                asset,
                &VfsPath::new(Mount::Cache, &format!("pasture/{uploads}.rgba")).unwrap(),
                "segment {segment} published on first use"
            );
            uploads += 1;
        }
    }
    assert_eq!(host.uploads.len(), 8, "eight distinct segments are published");
    // Each draw names its own segment: the ribbon is segment 2, never a label.
    let published: Vec<usize> = vec![0, 1, 2, 3, 4, 5, 6, 7];
    for (upload, segment) in host.uploads.iter().zip(&published) {
        let surface = &atlas.segments[*segment];
        assert_eq!((upload.1, upload.2), (surface.width, surface.height));
        assert_eq!(&upload.3, &surface.rgba, "segment {segment} pixels");
    }

    // Clearing the selection drops the ribbon; nothing re-uploads. The
    // finished batch removes the retired slot first, then puts the seven draws.
    screen.clear();
    screen.draw(&mut scene, &mut host).unwrap();
    scene.finish(&mut host).unwrap();
    assert_eq!(host.batches[1].len(), 8);
    match &host.batches[1][0] {
        Command::RemoveVisual { id } => assert_eq!(*id, 7, "the retired ribbon slot"),
        other => panic!("expected the removal first, got {other:?}"),
    }
    let puts = &host.batches[1][1..];
    assert_eq!(puts.len(), 7);
    assert_eq!(host.uploads.len(), 8, "a redraw re-addresses the resources");
    let (_, _, bounds, _) = sprite(&puts[2]);
    assert_eq!(bounds, bar(0), "the first bar is the unselected rect");
}

#[test]
fn pasture_title_selected_ribbon_draws_the_highlight_layer() {
    // Why the selection stays visible: the selected arm `0x445d5` pushes
    // segment 2, the ribbon, and falls through into the label arm `0x445e7`,
    // so the ribbon is queued first *and* its quad is the wider one
    // (`0x76830`/`0x76a14` = 882..1172 against the label's
    // `0x3ed1999a`/`0x3f4ccccd` = 902..1152). No label draw can cover the
    // ribbon whole: 20 px of flank stay open on each side of every item.
    assert_eq!(MENU_HIGHLIGHT_SEGMENT, 2, "push 2 at 0x4458a");
    assert!(
        !MENU_SEGMENTS.contains(&MENU_HIGHLIGHT_SEGMENT),
        "the ribbon is not one of the label segments"
    );
    for index in 0..MENU_ITEMS {
        let ribbon = strip(index);
        let label = bar(index);
        assert_eq!(label.x - ribbon.x, 20, "item {index} left flank");
        assert_eq!(
            (ribbon.x + ribbon.width as i32) - (label.x + label.width as i32),
            20,
            "item {index} right flank"
        );
        assert!(
            ribbon.y > label.y
                && ribbon.y + ribbon.height as i32 <= label.y + label.height as i32,
            "item {index}: the ribbon sits in the label's band, {} vs {}",
            ribbon.y,
            label.y
        );
    }

    // The frame itself: with item 2 selected the ribbon is queued immediately
    // before item 2's own label, and it addresses segment 2's own upload.
    let mut host = Host::with_title();
    let mut scene = Scene::new(CLIENT, title_pictures());
    let mut screen = TitleScreen::new();
    assert_eq!(
        screen.hover(1027, MENU_Y + MENU_STEP * 2),
        Some(2),
        "item 2 is selected"
    );
    screen.draw(&mut scene, &mut host).expect("the title frame queues");
    scene.finish(&mut host).expect("the frame submits");
    let batch = &host.batches[0];
    assert_eq!(batch.len(), 8, "background, logo, ribbon and five labels");
    // The upload ids count first use, so the ribbon is addressed by the resource
    // that carries segment 2's own pixels.
    let atlas = crysirror_pasture::image::decode_tad(&tad(3, 8)).unwrap();
    let ribbon_upload = host
        .uploads
        .iter()
        .position(|upload| upload.3 == atlas.segments[MENU_HIGHLIGHT_SEGMENT].rgba)
        .expect("segment 2 is published for the ribbon");
    let ribbon_asset = VfsPath::new(Mount::Cache, &format!("pasture/{ribbon_upload}.rgba")).unwrap();
    let mut ribbon_slots = Vec::new();
    for (slot, command) in batch.iter().enumerate() {
        let (_, asset, bounds, tint) = sprite(command);
        if asset == &ribbon_asset {
            ribbon_slots.push(slot);
            assert_eq!(bounds, strip(2), "slot {slot} keeps the 26-px ribbon band");
            assert_eq!(tint, title::TINT);
        }
    }
    assert_eq!(
        ribbon_slots,
        vec![4],
        "one ribbon, queued just before item 2's own label"
    );
    assert_eq!(sprite(&batch[5]).2, bar(2), "item 2's label follows its ribbon");
    for slot in [2usize, 3, 5, 6, 7] {
        let (_, asset, bounds, _) = sprite(&batch[slot]);
        assert_ne!(asset, &ribbon_asset, "slot {slot} is a label, not the ribbon");
        assert_eq!(bounds.height, 60, "slot {slot} is a label");
        assert!(
            bounds.x >= MENU_BAR_LEFT && bounds.x + bounds.width as i32 <= MENU_BAR_RIGHT,
            "slot {slot} keeps the native label quad 902..1152"
        );
    }

    // Negative anchor: without a selection the frame carries no ribbon at all.
    screen.clear();
    screen.draw(&mut scene, &mut host).unwrap();
    scene.finish(&mut host).unwrap();
    let batch = &host.batches[1];
    assert_eq!(batch.len(), 8, "the retired ribbon slot goes first");
    assert!(
        matches!(&batch[0], Command::RemoveVisual { id } if *id == 7),
        "the ribbon slot is retired"
    );
    for command in &batch[1..] {
        let (_, asset, _, _) = sprite(command);
        assert_ne!(asset, &ribbon_asset, "no ribbon without a selection");
    }
}

#[test]
fn pasture_title_label_segments_keep_their_own_alpha() {
    // The label segments' shape is their alpha, not a filled 250x60 quad: in
    // the shipped `pic/title.tad` segment 3 carries 11 transparent columns per
    // side, rows 0..4 and 54..59 empty and a few transparent pixels inside
    // every covered row, so the ribbon queued under a label stays visible
    // through it (measured: 3498 of the ribbon's 6,062 alpha pixels show
    // between the labels' edges, 3914 once the 20-px flanks are added).
    // The port therefore must not touch that channel: the upload is the
    // decoded RGBA byte for byte (no premultiply, no opaque fast path) and the
    // draw is a straight-alpha sprite under a white tint.
    let mut segments: Vec<ImageSurface> = (0..8).map(|seed| surface(2, 2, seed)).collect();
    // The ribbon stays a solid slab; the label gets a transparent column and a
    // transparent row, so both directions of the channel are exercised.
    segments[MENU_HIGHLIGHT_SEGMENT] = ImageSurface {
        width: 4,
        height: 2,
        rgba: vec![9, 9, 9, 255].repeat(8),
    };
    let mut label = vec![7u8, 7, 7, 255].repeat(8);
    for pixel in [1usize, 7] {
        label[pixel * 4 + 3] = 0;
        label[pixel * 4..pixel * 4 + 3].copy_from_slice(&[0, 0, 0]);
    }
    segments[3] = ImageSurface {
        width: 4,
        height: 2,
        rgba: label.clone(),
    };
    let bytes = tad_of(&segments);
    let mut host = Host::with_title();
    host.files.insert("pic/title.tad".to_owned(), bytes.clone());
    let atlas = crysirror_pasture::image::decode_tad(&bytes).unwrap();
    assert_eq!(
        atlas.segments[3].rgba[3], 255,
        "the fixture decodes with its alpha intact"
    );
    assert_eq!(
        atlas.segments[3].rgba[4 + 3],
        0,
        "the fixture keeps a transparent pixel"
    );

    let mut scene = Scene::new(CLIENT, title_pictures());
    let mut screen = TitleScreen::new();
    assert_eq!(screen.hover(1027, MENU_Y), Some(0), "item 0 is selected");
    screen.draw(&mut scene, &mut host).expect("the title frame queues");
    scene.finish(&mut host).expect("the frame submits");

    // Upload order is first use, so the third resource is the ribbon and the
    // fourth is the selected item's label.
    assert_eq!(host.uploads.len(), 8, "eight distinct segments are published");
    for (upload, segment) in host.uploads.iter().zip(&atlas.segments) {
        assert_eq!(
            &upload.3, &segment.rgba,
            "segment pixels and alpha reach the upload unchanged"
        );
    }
    let label_upload = &host.uploads[3];
    assert_eq!(label_upload.3, label, "the label's holes survive the upload");
    assert!(
        label_upload.3.chunks(4).any(|texel| texel[3] == 0),
        "a flattened label would have no transparent texel at all"
    );
    assert!(
        host.uploads[MENU_HIGHLIGHT_SEGMENT]
            .3
            .chunks(4)
            .all(|texel| texel[3] == 255),
        "negative anchor: the ribbon is a solid slab, not a port-punched shape"
    );

    // The mix is the shader's straight-alpha one: the tint is opaque white, so
    // the sampled alpha is what reaches the blend, and the label is drawn after
    // the ribbon so it lies over it.
    let mut label_slot = None;
    let mut ribbon_slot = None;
    for (slot, command) in host.batches[0].iter().enumerate() {
        let (_, _, bounds, tint) = sprite(command);
        assert_eq!(tint, title::TINT, "slot {slot} carries no alpha override");
        assert_eq!(tint.0[3], 255, "slot {slot} keeps the sampled alpha");
        if bounds.height == MENU_STRIP_HALF as u32 * 2 {
            ribbon_slot = Some(slot);
        } else if bounds == bar(0) {
            label_slot = Some(slot);
        }
    }
    assert_eq!(ribbon_slot, Some(2), "the ribbon is the third slot");
    assert_eq!(label_slot, Some(3), "item 0's label follows it");
}

#[test]
fn pasture_title_start_reaches_begin_day() {
    // The mode machine: boot -> title on the terminal store, and item 0 routes
    // the start.
    let mut screens = Screens::new();
    assert_eq!(screens.screen(), Screen::Boot);
    assert_eq!(Screen::Boot.native(), 0);
    assert_eq!(Screen::Title.native(), 1);
    assert_eq!(Screen::Game.native(), 2);
    screens.enter_title();
    assert_eq!(screens.screen(), Screen::Title);
    assert_eq!(screens.title().selected(), 0, "0x407190 cleared the object");
    assert_eq!(
        screens.title_pointer([1027, MENU_Y], true).unwrap(),
        Some(TitleItem::Start)
    );
    assert_eq!(screens.title().selected(), 1);

    // The start arm on an empty autosave record is the new campaign: day = 1
    // (`0x4084c6`) and week = 1 (`0x4084e4`), then the day path (`begin_day`,
    // `0x27b17`) continues from that state.
    let system = SystemTable::parse(&synthetic_system()).unwrap();
    let mut host = Host::default();
    let mut game = GameState::new(system.clone(), CountingHook::default());
    assert_eq!((game.day().day(), game.week()), (0, 0), "boot state");
    match crysirror_pasture::adapter::start_game(&mut host, CLIENT, &mut game).unwrap() {
        crysirror_pasture::adapter::StartOutcome::NewCampaign => {}
        other => panic!("an empty autosave must start a campaign, got {other:?}"),
    }
    assert_eq!((game.day().day(), game.week()), (1, 1), "the new-game store pair");
    assert_eq!(rules::port_day(&game.port_bytes()).unwrap(), 1);

    let mut machine = Machine::new(game);
    let (change, slot) = machine
        .hooks_mut()
        .advance_day(&mut host, CLIENT)
        .expect("the day path runs from the campaign start");
    assert_eq!(change.day, 2, "begin_day advances the started campaign");
    assert_eq!(slot, Some(Slot::Autosave), "the day path writes the autosave");
    assert_eq!(machine.hooks().week(), 0, "0x427b36 clears the week word");
    // The written autosave carries the campaign state the start produced.
    let saved = save::read_slot(&mut host, CLIENT, Slot::Autosave)
        .unwrap()
        .expect("the day path wrote the autosave");
    assert_eq!(rules::port_day(&saved.port).unwrap(), 2);

    // The other arm: an occupied autosave record resumes instead of starting
    // over (the controller reads record 0's day at 0x40828e).
    let mut played = GameState::new(system.clone(), CountingHook::default());
    for _ in 0..6 {
        played.advance_day(&mut host, CLIENT).unwrap();
    }
    assert_eq!(played.day().day(), 6);
    let record = SaveBlob::new(system.clone(), played.port_bytes());
    save::write_slot(&mut host, CLIENT, Slot::Autosave, &record).unwrap();
    let mut resumed = GameState::new(system.clone(), CountingHook::default());
    match crysirror_pasture::adapter::start_game(&mut host, CLIENT, &mut resumed).unwrap() {
        crysirror_pasture::adapter::StartOutcome::Resumed(blob) => {
            assert_eq!(blob, record, "the resumed blob is the autosave record");
        }
        other => panic!("an occupied autosave must resume, got {other:?}"),
    }
    assert_eq!(resumed.day().day(), 6, "the record's day is live again");
    let (change, _) = resumed.advance_day(&mut host, CLIENT).unwrap();
    assert_eq!(change.day, 7, "the resumed campaign continues on the day path");

    // The game mode is where the day path lives; the title object still routes
    // nothing after the switch.
    screens.enter_game();
    assert_eq!(screens.screen(), Screen::Game);
    assert_eq!(screens.title_pointer([1027, MENU_Y], true).unwrap(), None);
}

#[test]
fn pasture_title_click_outside_menu_is_ignored() {
    let mut screens = Screens::new();
    screens.enter_title();

    // A press outside every rectangle changes nothing and reports nothing.
    for (x, y) in [(640, 360), (901, 238), (1153, 238), (1027, 280), (3000, 3000)] {
        assert_eq!(screens.title_pointer([x, y], true).unwrap(), None, "({x},{y})");
        assert_eq!(screens.title().selected(), 0);
    }

    // A hover inside selects; an outside press then neither re-selects nor
    // dispatches.
    assert_eq!(screens.title_pointer([1027, 293], true).unwrap(), Some(TitleItem::Data));
    assert_eq!(screens.title().selected(), 2);
    assert_eq!(screens.title_pointer([640, 360], true).unwrap(), None);
    assert_eq!(screens.title().selected(), 2, "a miss keeps the selection");

    // Hovering without a press sets the selection but dispatches nothing.
    assert_eq!(screens.title_pointer([1027, 548], false).unwrap(), None);
    assert_eq!(screens.title().selected(), 5);
}

#[test]
fn pasture_save_slot_list_roundtrips() {
    let mut host = Host::default();
    let system = SystemTable::parse(&synthetic_system()).unwrap();
    let mut game = GameState::new(system.clone(), CountingHook::default());
    game.start_campaign();
    // A DATA slot carries what the day path writes: the rules port section.
    let blob = SaveBlob::new(system, game.port_bytes());

    // The list is the 21 native records; record 0 is the autosave row.
    let list = SlotList::scan(&mut host, CLIENT).unwrap();
    assert_eq!(list.rows().len(), 21);
    assert_eq!(title::SLOT_ROWS, save::SAVE_DAT_SLOTS);
    let autosave = list.row(0).unwrap();
    assert_eq!(autosave.slot, Slot::Autosave);
    assert_eq!(autosave.label, "DATA  0  -AUTOSAVE-");
    assert!(!autosave.occupied());
    assert_eq!(autosave.day_text, NO_DATA);
    assert_eq!(list.row(3).unwrap().label, "DATA  3");
    assert_eq!(list.row(20).unwrap().label, "DATA  20");
    assert!(list.click(21, ListMode::Load).is_err(), "only 21 records exist");

    // An empty record is not loadable (0x423a36) ...
    assert_eq!(list.click(5, ListMode::Load).unwrap(), None);
    // ... and is the save destination.
    let Some(SlotCommand::Save(slot)) = list.click(3, ListMode::Save).unwrap() else {
        panic!("an empty row must accept a save");
    };
    assert_eq!(slot, Slot::Numbered(3));
    save::write_slot(&mut host, CLIENT, slot, &blob).unwrap();

    // Re-scanning shows the record's day (`+8`) and its label.
    let list = SlotList::scan(&mut host, CLIENT).unwrap();
    assert_eq!(list.row(3).unwrap().day, Some(1));
    assert_eq!(list.row(3).unwrap().day_text, "DAY   1");
    assert_eq!(list.row(0).unwrap().day_text, NO_DATA, "the autosave is empty");

    // The load direction reads the same record back.
    let Some(SlotCommand::Load(slot)) = list.click(3, ListMode::Load).unwrap() else {
        panic!("an occupied row must be loadable");
    };
    assert_eq!(slot, Slot::Numbered(3));
    let reopened = save::read_slot(&mut host, CLIENT, slot).unwrap().unwrap();
    assert_eq!(reopened, blob);

    // Saving over an occupied record is the unrecovered confirmation: a named
    // refusal, not a silent overwrite.
    let text = format!("{:#}", list.click(3, ListMode::Save).unwrap_err());
    assert!(text.contains("overwrite"), "{text}");
    assert!(text.contains("0x423a9c"), "{text}");

    // The autosave row writes the ordinary autosave slot.
    let Some(SlotCommand::Save(slot)) = list.click(0, ListMode::Save).unwrap() else {
        panic!("the empty autosave row must accept a save");
    };
    assert_eq!(slot, Slot::Autosave);
    save::write_slot(&mut host, CLIENT, slot, &blob).unwrap();
    let list = SlotList::scan(&mut host, CLIENT).unwrap();
    assert_eq!(list.row(0).unwrap().day, Some(1));
    assert_eq!(list.row(0).unwrap().label, "DATA  0  -AUTOSAVE-");

    // Every write landed on the client Save mount; the host double refuses any
    // owner-level write, so the installation saw zero writes.
    let writes = host.save.lock().unwrap().writes.clone();
    assert_eq!(writes.len(), 2);
    assert!(writes.iter().all(|(mount, _, _)| *mount == Mount::Save));
    assert_eq!(writes[0].1, "pasture_003.sav");
    assert_eq!(writes[1].1, "pasture_autosave.sav");
    assert_eq!(writes[0].2, blob.snapshot());

    // The DATA screen's return button: [80,200] x [620,670], inclusive.
    for (x, y) in [(80, 620), (200, 670), (140, 645)] {
        assert!(SlotList::return_hit(x, y), "({x},{y})");
    }
    for (x, y) in [(79, 620), (201, 670), (140, 619), (140, 671)] {
        assert!(!SlotList::return_hit(x, y), "({x},{y})");
    }
}

#[test]
fn pasture_dpad_moves_the_title_selection_on_every_press() {
    // The delivery frame's D-pad has no native poll site (`input::POLL_SITES`
    // is the program's whole key surface), so the port binds it to the menu's
    // own selection word (`0xc4cf5a0`) — the same word the hover arm stores
    // (`0x443f92`). Anchor: each key press of the four-plane control sequence
    // is one move of the `254 + 85i` strip, and every press submits a different
    // frame. `adb shell input keyevent` delivers the pair back to back, so the
    // frames are the press-only ones `InputMap` latches.
    /// The submitted title frame and the highlight-strip rects it draws.
    fn draws(screens: &Screens, host: &mut Host, scene: &mut Scene) -> (Vec<Command>, Vec<Rect>) {
        screens.title().draw(scene, host).unwrap();
        scene.finish(host).unwrap();
        let batch = host.batches.pop().unwrap();
        let strips = batch
            .iter()
            .filter_map(|command| match command {
                Command::PutVisual { node, .. } => match &node.visual {
                    Visual::Sprite(sprite)
                        if sprite.bounds.height == (MENU_STRIP_HALF * 2) as u32 =>
                    {
                        Some(sprite.bounds)
                    }
                    _ => None,
                },
                _ => None,
            })
            .collect();
        (batch, strips)
    }

    let mut host = Host::with_title();
    let mut scene = Scene::new(CLIENT, title_pictures());
    let mut screens = Screens::new();
    screens.enter_title();
    assert_eq!(
        screens.title().selected(),
        0,
        "the title starts with no bar selected (`0x407190`)"
    );

    let mut map = input::InputMap::new();
    let (cold, cold_strips) = draws(&screens, &mut host, &mut scene);
    assert!(cold_strips.is_empty(), "no bar is highlighted before any input");

    // The four-plane control order: up, down, left, right. Each is one
    // zero-duration injection, so `buttons_pressed` carries the bit alone.
    for (bit, expected) in [
        (buttons::UP, MENU_ITEMS as u32),
        (buttons::DOWN, 1),
        (buttons::LEFT, MENU_ITEMS as u32),
        (buttons::RIGHT, 1),
    ] {
        let tapped = InputFrame { buttons_pressed: bit, ..at(640, 360) };
        let sampled = map.sample(&tapped).unwrap();
        assert_eq!(sampled.pressed, bit, "the injection reaches the sample");
        screens.title_navigate(sampled.pressed);
        assert_eq!(
            screens.title().selected(),
            expected,
            "{bit:#x} selects bar {expected}"
        );
        let (frame, strips) = draws(&screens, &mut host, &mut scene);
        assert_eq!(
            strips,
            vec![title::strip(expected as usize - 1)],
            "{bit:#x} highlights the selected bar's strip"
        );
        assert_ne!(frame, cold, "{bit:#x} changes the submitted frame");
    }

    // The latch is what made that possible: each injection was held on its own
    // frame and released on the next one.
    assert_eq!(map.sample(&at(640, 360)).unwrap().released, buttons::RIGHT);

    // The device condition is the same four keys with the phone's pointer
    // parked outside the canvas: `Viewport::pointer` reports `[-1, -1]` until
    // the first touch, and the four-plane round measured a byte-identical title
    // frame on every one of them. The selection, its strip and the submitted
    // frame must move from there as well.
    let mut parked_map = input::InputMap::new();
    let mut parked_screens = Screens::new();
    parked_screens.enter_title();
    let (parked_cold, cold_strips) = draws(&parked_screens, &mut host, &mut scene);
    assert!(cold_strips.is_empty(), "no bar is highlighted before any input");
    for (bit, expected) in [
        (buttons::UP, MENU_ITEMS as u32),
        (buttons::DOWN, 1),
        (buttons::LEFT, MENU_ITEMS as u32),
        (buttons::RIGHT, 1),
    ] {
        let parked = InputFrame {
            buttons_pressed: bit,
            ..at(-1, -1)
        };
        let sampled = parked_map.sample(&parked).unwrap();
        assert_eq!(
            sampled.pressed, bit,
            "{bit:#x} reaches the sample at a parked pointer"
        );
        parked_screens.title_navigate(sampled.pressed);
        assert_eq!(
            parked_screens.title().selected(),
            expected,
            "{bit:#x} selects bar {expected} at a parked pointer"
        );
        let (frame, strips) = draws(&parked_screens, &mut host, &mut scene);
        assert_eq!(
            strips,
            vec![title::strip(expected as usize - 1)],
            "{bit:#x} highlights the selected bar's strip at a parked pointer"
        );
        assert_ne!(
            frame, parked_cold,
            "{bit:#x} changes the submitted frame at a parked pointer"
        );
    }

    // Negative anchor: a mode that owns the frame keeps the menu unmoved, and
    // a bit outside `input::DELIVERY_KEYS` moves nothing.
    let mut game = Screens::new();
    game.enter_game();
    game.title_navigate(buttons::RIGHT);
    assert_eq!(game.title().selected(), 0, "the game mode runs no title menu");
    let mut booted = Screens::new();
    booted.title_navigate(buttons::RIGHT);
    assert_eq!(booted.title().selected(), 0, "the boot mode runs no title menu");
    let mut unmapped = Screens::new();
    unmapped.enter_title();
    unmapped.title_navigate(buttons::ENTER);
    assert_eq!(unmapped.title().selected(), 0, "ENTER is not a D-pad bit");
}

#[test]
fn pasture_title_frame_ticks_are_time_invariant() {
    // The native title body `0x44290` draws the `pic\title.tad` segments and
    // the pointer-selected menu bars only: it reads no clock, timer, tick
    // counter or random source. The only time-driven frame in the boot chain
    // is the logo fade of the boot body `0x40ed0`'s states 1/2
    // (`0x410d7`/`0x4129c`, alpha `0xc4bec8c` stepped +-3/+-5), which ends at
    // the terminal store `0x41341` before the title is drawn (design 08.14).
    // Two no-input ticks therefore submit byte-identical frames; the r5 device
    // pair (ambient=1.0 on the title) cannot come from this body, so the port
    // keeps no scrolling background or transition clock here.
    let mut host = Host::with_title();
    let mut scene = Scene::new(CLIENT, title_pictures());
    let screen = TitleScreen::new();

    screen.draw(&mut scene, &mut host).unwrap();
    scene.finish(&mut host).unwrap();
    let first = host.batches.pop().unwrap();
    assert_eq!(first.len(), 7, "background, logo and the five menu bars");

    screen.draw(&mut scene, &mut host).unwrap();
    scene.finish(&mut host).unwrap();
    let second = host.batches.pop().unwrap();
    assert_eq!(second, first, "a title tick must not move without input");
    assert_eq!(host.uploads.len(), 7, "a redraw re-addresses the resources");
}

#[test]
fn pasture_title_tap_draws_the_game_hud_in_the_same_tick() {
    // The device tap (1740,357) is the canvas point (1000,238): menu item 0 at
    // `238 + 85 i` inside the `0x43f30` hit loop. The end-to-end tick reads the
    // user's own installation (read-only; the original program is never run)
    // and asserts the observable change r5 could not see: the click's own tick
    // retires the title layers and draws the campaign's `DAY   1` HUD.
    let Some(dir) = std::env::var_os("PASTURE_TITLE_DIR") else {
        eprintln!(
            "pasture_title_tap_draws_the_game_hud_in_the_same_tick: no PASTURE_TITLE_DIR; not run"
        );
        return;
    };
    let root = PathBuf::from(&dir);
    let exe = std::fs::read(root.join("game.exe")).expect("the installation holds game.exe");
    text::verify_pool_identity(&exe).expect("the installed game.exe is the implemented archive");
    let pool = text::scan_pool(&exe).expect("the pool rebuilds");

    let mut vm = PastureVm::new(
        CLIENT,
        Config {
            profile: text::PROFILE_ID.to_owned(),
            executable: "game.exe".to_owned(),
            canvas: [title::CANVAS.width, title::CANVAS.height],
        },
    )
    .expect("the native extent is the configured canvas");
    let mut host = InstallHost::new(root);
    let neutral = InputFrame {
        buttons_down: 0,
        buttons_pressed: 0,
        pointer_x: 0,
        pointer_y: 0,
    };

    // The boot tick's terminal store switches to the title and draws it.
    let booted = vm.step(&mut host, neutral, 64).expect("the boot tick");
    assert!(matches!(booted, VmYield::WaitUntil(_)), "the title keeps ticking");
    let title_frame = host.batches.pop().expect("the title frame was submitted");
    assert_eq!(title_frame.len(), 7, "background, logo and the five menu bars");

    // A second no-input tick advances the clock by 16 ms and submits the same
    // frame, so no animation can sit behind the enter step's ambient metric.
    vm.step(&mut host, neutral, 64).expect("the second title tick");
    assert_eq!(
        host.batches.pop().expect("the second title frame"),
        title_frame,
        "the title frame is time-invariant"
    );

    let tap = InputFrame {
        buttons_down: 0,
        buttons_pressed: buttons::MOUSE_LEFT,
        pointer_x: 1000,
        pointer_y: 238,
    };
    let started = vm.step(&mut host, tap, 64).expect("the start tick");
    assert_eq!(started, VmYield::WaitForInput, "the intro page waits for the confirm edge");

    let game_frame = host.batches.pop().expect("the start frame was submitted");
    assert_ne!(game_frame, title_frame, "the click tick must replace the title frame");
    let mut sprites = Vec::new();
    let mut texts = Vec::new();
    for command in &game_frame {
        if let Command::PutVisual { node, .. } = command {
            match &node.visual {
                Visual::Text(run) => texts.push(run.text.clone()),
                Visual::Sprite(sprite) => sprites.push(sprite.bounds),
            }
        }
    }
    assert!(
        !sprites.contains(&title::CANVAS),
        "the full-canvas title background is gone in the click's own tick"
    );
    assert!(
        texts.iter().any(|text| *text == rules::day_label(1)),
        "the campaign start shows its HUD day: {texts:?}"
    );
    let line = pool.get(0x56e48).expect("the intro line is in the rebuilt pool").text();
    let opening: String = line.chars().take(6).collect();
    assert!(
        texts.iter().any(|text| text.starts_with(&opening)),
        "the intro page's first line draws: {texts:?}"
    );

    let diagnostics: serde_json::Value =
        serde_json::from_slice(&vm.diagnostics()).expect("diagnostics parse");
    assert_eq!(diagnostics["screen"], "game");
    assert_eq!(diagnostics["day"], 1);
    assert_eq!(diagnostics["story"], "line");
}
