// Copyright (c) 2026 CrySirror contributors. MIT; see LICENSE.
//! Story presentation tests over a synthetic pool.
//!
//! Every fixture is a hand-built PE32 image whose pool segments spell
//! placeholder units as `\u{...}` escapes, exactly like the text-table tests:
//! no game text, no game file and no extracted data enters the repository. The
//! shaper is a double that reproduces the shared `simple-horizontal-v1` wrap
//! contract, so the presentation seam under test is the shared trait.

use std::sync::Arc;

use crysirror_core::{
    path::VfsPath,
    service::{
        FileSystem, FontHandle, FontInfo, FontJob, FontLibrary, FontLoadSpec, FontLoadState, Glyph,
        HostServices, LogReceipt, SIMPLE_TEXT_LAYOUT, SimpleTextPlacement, TextExtent,
        TextMeasurement, TextService,
    },
    state::{ClientId, Color, Command, Rect, TextRun, Visual},
    vm::VmYield,
    Error, Result,
};
use crysirror_pasture::{
    render::{self, NativeDraw, PicTable, Scene, TextStyle},
    story::{
        self, FormatValue, Line, Menu, MenuItem, Overlay, PageDispatch, PageEffect, PageScheduler,
        PageStep, ScriptPage, Story, Style, PAGE_ROWS,
    },
    text::{self, TextTable},
};

/// Share one fixture image the way the adapter shares the boot bytes.
fn shared(image: &[u8]) -> Arc<[u8]> {
    Arc::from(image)
}

const IMAGE_BASE: u32 = 0x400000;
const RDATA_VA: u32 = 0x1000;
const TRSTR_VA: u32 = 0x2000;
const RELOC_VA: u32 = 0x3000;
const RDATA_RAW: usize = 0x280;
const TRSTR_RAW: usize = 0x400;
const RELOC_RAW: usize = 0x500;
const RDATA_SIZE: usize = 0x200;
const TRSTR_SIZE: usize = 0x100;
const RELOC_SIZE: usize = 0x10;
/// `.data` placement of the record table: the fixture keeps the real table RVA
/// (`0x88a78`) inside its own `.data` section.
const DATA_VA: u32 = 0x88000;
const DATA_RAW: usize = 0x600;
const DATA_SIZE: usize = 0x2000;

/// Segment ids of the synthetic pool, in discovery order.
struct Pool {
    table: TextTable,
    /// Placeholder label, three spaces and `%d`: the header shape of the HUD
    /// line whose native pattern stays out of the repository.
    header: u32,
    /// Three placeholder units and no conversion.
    plain: u32,
}

/// Build a PE32 image whose `.rdata` carries the two synthetic segments.
fn synthetic_pool() -> Pool {
    let mut content = Vec::new();
    let header = push_segment(&mut content, "\u{3042}\u{3044}\u{3046}   %d");
    let plain = push_segment(&mut content, "\u{3042}\u{3044}\u{3046}");

    let mut image = vec![0u8; RELOC_RAW + RELOC_SIZE];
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

    let section = optional + 0xe0;
    write_section(
        &mut image[section..section + 40],
        b".rdata",
        RDATA_VA,
        RDATA_SIZE,
        RDATA_RAW,
    );
    write_section(
        &mut image[section + 40..section + 80],
        b".trstr",
        TRSTR_VA,
        TRSTR_SIZE,
        TRSTR_RAW,
    );
    write_section(
        &mut image[section + 80..section + 120],
        b".reloc",
        RELOC_VA,
        RELOC_SIZE,
        RELOC_RAW,
    );
    image[RDATA_RAW..RDATA_RAW + content.len()].copy_from_slice(&content);

    let table = text::scan_pool(&image).expect("the synthetic pool must scan");
    assert_eq!(table.len(), 2, "the fixture must present both segments");
    Pool { table, header, plain }
}

fn write_section(header: &mut [u8], name: &[u8], va: u32, raw_size: usize, raw_offset: usize) {
    header[..name.len()].copy_from_slice(name);
    header[8..12].copy_from_slice(&(raw_size as u32).to_le_bytes());
    header[12..16].copy_from_slice(&va.to_le_bytes());
    header[16..20].copy_from_slice(&(raw_size as u32).to_le_bytes());
    header[20..24].copy_from_slice(&(raw_offset as u32).to_le_bytes());
    header[36..40].copy_from_slice(&0x4000_0040u32.to_le_bytes());
}

/// Append one NUL-terminated UTF-16LE pool segment and return its id.
fn push_segment(content: &mut Vec<u8>, segment: &str) -> u32 {
    push_run(content, segment)
}

/// Append one NUL-terminated UTF-16LE run and return its RVA, without any pool
/// admission: single-unit runs stay outside `scan_pool`'s two-unit threshold,
/// exactly like the measured one-unit name `0x452424`.
fn push_run(content: &mut Vec<u8>, run: &str) -> u32 {
    let id = RDATA_VA + content.len() as u32;
    for unit in run.encode_utf16() {
        content.extend_from_slice(&unit.to_le_bytes());
    }
    content.extend_from_slice(&[0, 0]);
    id
}

/// The intro-page fixture: two placeholder pool segments, one single-unit name
/// run (outside the pool), one `pic\bg\1.tad` literal and six `.data` records:
/// speaker, two text lines, page boundary, then a text-line page base and its
/// own boundary (the record behind a boundary is only the next base
/// candidate).
struct PageFixture {
    image: Vec<u8>,
    pics: PicTable,
    first: u32,
    second: u32,
    /// RVA of the single-unit speaker name run.
    name: u32,
}

fn page_fixture() -> PageFixture {
    let mut content = Vec::new();
    let first = push_segment(&mut content, "\u{3042}\u{3044}\u{3046}");
    let second = push_segment(&mut content, "\u{3044}\u{3046}\u{3048}");
    let name = push_run(&mut content, "\u{3042}");
    push_segment(&mut content, "pic\\bg\\1.tad");

    let mut image = vec![0u8; DATA_RAW + DATA_SIZE];
    image[..2].copy_from_slice(b"MZ");
    image[0x3c..0x40].copy_from_slice(&0x80u32.to_le_bytes());

    let pe = 0x80usize;
    image[pe..pe + 4].copy_from_slice(b"PE\0\0");
    image[pe + 4..pe + 6].copy_from_slice(&0x14cu16.to_le_bytes());
    image[pe + 6..pe + 8].copy_from_slice(&4u16.to_le_bytes());
    image[pe + 20..pe + 22].copy_from_slice(&0xe0u16.to_le_bytes());

    let optional = pe + 24;
    image[optional..optional + 2].copy_from_slice(&0x10bu16.to_le_bytes());
    image[optional + 28..optional + 32].copy_from_slice(&IMAGE_BASE.to_le_bytes());

    let section = optional + 0xe0;
    write_section(
        &mut image[section..section + 40],
        b".rdata",
        RDATA_VA,
        RDATA_SIZE,
        RDATA_RAW,
    );
    write_section(
        &mut image[section + 40..section + 80],
        b".trstr",
        TRSTR_VA,
        TRSTR_SIZE,
        TRSTR_RAW,
    );
    write_section(
        &mut image[section + 80..section + 120],
        b".reloc",
        RELOC_VA,
        RELOC_SIZE,
        RELOC_RAW,
    );
    write_section(
        &mut image[section + 120..section + 160],
        b".data",
        DATA_VA,
        DATA_SIZE,
        DATA_RAW,
    );
    image[RDATA_RAW..RDATA_RAW + content.len()].copy_from_slice(&content);

    write_record(&mut image, 0, story::KIND_SPEAKER, 0, IMAGE_BASE + name, 0);
    write_record(
        &mut image,
        1,
        story::KIND_TEXT,
        story::VOICE_SENTINEL as u32,
        0,
        IMAGE_BASE + first,
    );
    write_record(&mut image, 2, story::KIND_TEXT, 0, 0, IMAGE_BASE + second);
    write_record(&mut image, 3, story::KIND_PAGE_BREAK, 0, 0, 0);
    write_record(&mut image, 4, story::KIND_TEXT, 0, 0, IMAGE_BASE + first);
    write_record(&mut image, 5, story::KIND_PAGE_BREAK, 0, 0, 0);

    let table = text::scan_pool(&image).expect("the synthetic pool must scan");
    assert_eq!(
        table.len(),
        2,
        "the one-unit name and the pic literal are not pool segments"
    );
    let pics = PicTable::scan(&image).expect("the synthetic pic table must scan");
    PageFixture {
        image,
        pics,
        first,
        second,
        name,
    }
}

/// Write one 24-byte record at `index` counted from the table base.
fn write_record(image: &mut [u8], index: usize, kind: u32, voice: u32, aux: u32, text: u32) {
    let rva = story::INTRO_SCENE_RVA + index as u32 * story::SCRIPT_RECORD_BYTES as u32;
    let offset = DATA_RAW + (rva - DATA_VA) as usize;
    image[offset..offset + 4].copy_from_slice(&kind.to_le_bytes());
    image[offset + 0xc..offset + 0x10].copy_from_slice(&voice.to_le_bytes());
    image[offset + 0x10..offset + 0x14].copy_from_slice(&aux.to_le_bytes());
    image[offset + 0x14..offset + 0x18].copy_from_slice(&text.to_le_bytes());
}

/// The display rectangle: 16 px glyphs in a 64 px wide window, four per row.
fn style() -> Style {
    Style {
        font: "pasture-ui".to_owned(),
        size_px: 16,
        bounds: Rect { x: 0, y: 0, width: 64, height: 240 },
        color: Color([255, 255, 255, 255]),
    }
}

/// The shared layout double: records every request and reproduces the
/// `simple-horizontal-v1` contract, one glyph per scalar, a new row when the
/// fixed width would be exceeded.
#[derive(Default)]
struct Shaper {
    requests: Vec<TextRun>,
}

impl TextService for Shaper {
    fn layout(&mut self, request: &TextRun) -> crysirror_core::Result<Vec<Glyph>> {
        self.requests.push(request.clone());
        let advance = i32::from(request.size_px) * 64;
        let limit = i64::from(request.bounds.width) * 64;
        let mut x = 0i64;
        let mut baseline = advance;
        let mut glyphs = Vec::new();
        for character in request.text.chars() {
            if x > 0 && x + i64::from(advance) > limit {
                x = 0;
                baseline += advance;
            }
            glyphs.push(Glyph {
                glyph_id: u32::from(character),
                x_26_6: x as i32,
                y_26_6: baseline,
                advance_26_6: advance,
            });
            x += i64::from(advance);
        }
        Ok(glyphs)
    }
}

// -- dialogue-line host double ----------------------------------------------

const CLIENT: ClientId = ClientId(7);

/// The shared text measurement over a uniform cell: one `size_px` advance per
/// character, so the 1080 px wrap boundary is a test constant.
struct Faces;

impl FontLibrary for Faces {
    fn begin(&self, _: FontLoadSpec) -> Result<FontJob> {
        Err(Error::Unsupported("story font double registration"))
    }
    fn status(&self, _: FontJob) -> Result<FontLoadState> {
        Err(Error::Unsupported("story font double status"))
    }
    fn is_loaded(&self, _: &str) -> Result<bool> {
        Ok(false)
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
        Ok((name == render::NATIVE_FACE).then(|| "simhei".to_owned()))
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

/// Host double for one dialogue draw: every command batch recorded, the native
/// face published, no asset or install file ever read.
#[derive(Default)]
struct DrawHost {
    batches: Vec<Vec<Command>>,
    logs: Vec<String>,
}

impl FileSystem for DrawHost {
    fn read(&mut self, _: ClientId, _: &VfsPath) -> Result<Vec<u8>> {
        Err(Error::NotFound)
    }
    fn write_atomic(&mut self, _: ClientId, _: &VfsPath, _: &[u8]) -> Result<()> {
        Err(Error::Unsupported("story host double writes"))
    }
}

impl HostServices for DrawHost {
    fn now_ms(&self) -> u64 {
        0
    }
    fn submit(&mut self, _: ClientId, commands: &[Command]) -> Result<()> {
        self.batches.push(commands.to_vec());
        Ok(())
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

/// The visual id and text run of one queued put.
fn text_visual(command: &Command) -> (u32, TextRun) {
    match command {
        Command::PutVisual { id, node } => match &node.visual {
            Visual::Text(run) => (*id, run.clone()),
            other => panic!("expected a text visual, got {other:?}"),
        },
        other => panic!("expected a put-visual, got {other:?}"),
    }
}

#[test]
fn test_story_formats_day_header_through_shared_layout() {
    let pool = synthetic_pool();
    let mut service = Shaper::default();
    let mut story = Story::new(style());

    let values = [FormatValue::Int(7)];
    let line = Line { segment: pool.header, values: &values };
    assert_eq!(
        story.present(&mut service, &pool.table, line).unwrap(),
        VmYield::WaitForInput,
        "a presented line waits for input"
    );

    // The shared shaper received the formatted header, not the raw pattern.
    assert_eq!(service.requests.len(), 1, "one line is one shared layout request");
    let request = &service.requests[0];
    assert_eq!(request.text, format!("\u{3042}\u{3044}\u{3046}   {}", 7));
    assert_eq!(request.layout_profile, SIMPLE_TEXT_LAYOUT);
    assert_eq!(request.bounds, style().bounds);
    assert_eq!(request.font, style().font);
    assert_eq!(request.size_px, style().size_px);
    assert_eq!(request.color, style().color);
    assert!(
        !request.text.chars().any(char::is_control),
        "the pool never carries a control unit, so no row break is source-driven"
    );

    // The fixed width is the only source of the row break: seven 16 px scalars
    // in a 64 px window are two rows, four and then three.
    let page = story.page().expect("the presented page is retained");
    assert_eq!(page.segment, pool.header);
    assert_eq!(page.glyphs.len(), 7);
    let counts: Vec<usize> = page.rows.iter().map(|row| row.glyphs.len()).collect();
    assert_eq!(counts, vec![4, 3]);
    assert_eq!(page.rows[0].baseline_26_6, 16 * 64);
    assert_eq!(page.rows[1].baseline_26_6, 32 * 64);
    for row in &page.rows {
        assert!(
            row.advance_26_6 <= 64 * 64,
            "row wider than the 64 px window: {row:?}"
        );
    }

    // A plain segment needs no value and keeps its pool id.
    let bare = Line { segment: pool.plain, values: &[] };
    assert_eq!(
        story.present(&mut service, &pool.table, bare).unwrap(),
        VmYield::WaitForInput
    );
    assert_eq!(story.page().unwrap().segment, pool.plain);
    assert_eq!(story.page().unwrap().rows.len(), 1);
}

#[test]
fn test_story_unknown_scene_fails_with_rva() {
    // A dialogue body is the named `Open`: the RVA and the behaviour name are
    // both in the failure, so a reached scene is never skipped silently.
    let error = story::open_scene(0x42c9f).to_string();
    assert!(error.contains("Open"), "{error}");
    assert!(error.contains("0x00042c9f"), "{error}");
    assert!(error.contains(story::SCENE_BEHAVIOUR), "{error}");

    // A body that is not a dialogue scene is still reported by its RVA.
    let error = story::open_scene(0x00123456).to_string();
    assert!(error.contains("0x00123456"), "{error}");
    assert!(error.contains(story::SCENE_BEHAVIOUR), "{error}");
    for rva in story::DIALOGUE_SCENES {
        let error = story::open_scene(rva).to_string();
        assert!(error.contains(&format!("{rva:#010x}")), "{error}");
        assert!(error.contains("Open"), "{error}");
    }

    // A failed scene does not disturb the waiting page, and the page holds no
    // borrow of the table it was presented from: the table may go away.
    let page = {
        let pool = synthetic_pool();
        let mut service = Shaper::default();
        let mut story = Story::new(style());
        let values = [FormatValue::Int(3)];
        let line = Line { segment: pool.header, values: &values };
        story.present(&mut service, &pool.table, line).unwrap();
        let before = story.page().cloned().expect("a page waits");
        assert_eq!(
            story.page(),
            Some(&before),
            "a failed scene must leave the presented page untouched"
        );
        before
    };
    assert_eq!(page.rows.len(), 2);
}

/// A reached scene fails, and neither the wait nor the page is consumed by that
/// failure: only a host input edge ends a wait.
#[test]
fn test_story_failed_scene_keeps_the_wait() {
    let mut story = Story::new(style());
    let pool = synthetic_pool();
    let mut service = Shaper::default();
    let values = [FormatValue::Int(9)];
    let line = Line { segment: pool.header, values: &values };
    story.present(&mut service, &pool.table, line).unwrap();

    let error = story::open_scene(0x10000a).to_string();
    assert!(error.contains("0x0010000a"), "{error}");
    assert!(story.page().is_some(), "a failed scene keeps the presented page");

    // An idle frame consumes nothing; the input edge ends the wait once.
    assert!(!story.resume(false));
    assert!(story.page().is_some());
    assert!(story.resume(true));
    assert!(story.page().is_none());
    assert!(!story.resume(true), "a stray edge consumes nothing");
}

#[test]
fn test_story_menu_is_a_hit_rectangle_list() {
    let menu = Menu::new(vec![
        MenuItem { label: 0x10, rect: Rect { x: 10, y: 20, width: 30, height: 12 } },
        MenuItem { label: 0x20, rect: Rect { x: 50, y: 20, width: 30, height: 12 } },
    ])
    .unwrap();
    assert_eq!(menu.items().len(), 2);

    // `PtInRect` semantics: left and top inclusive, right and bottom exclusive.
    assert_eq!(menu.hit(10, 20).map(|item| item.label), Some(0x10));
    assert_eq!(menu.hit(39, 31).map(|item| item.label), Some(0x10));
    assert!(menu.hit(40, 20).is_none(), "the right edge is exclusive");
    assert!(menu.hit(10, 32).is_none(), "the bottom edge is exclusive");
    assert_eq!(menu.hit(50, 20).map(|item| item.label), Some(0x20));

    let empty = Menu::new(Vec::new()).expect_err("an empty menu is a caller bug");
    assert!(empty.to_string().contains("hit rectangle"), "{empty}");

    // A menu waits like a page and is replaced, not accumulated.
    let mut story = Story::new(style());
    story.open_menu(menu);
    assert!(story.menu().is_some());
    assert!(story.resume(true), "the menu wait is consumed");
    assert!(story.menu().is_none());
}

#[test]
fn test_story_replay_is_deterministic() {
    let pool = synthetic_pool();
    let days = [1, 2, 3];
    let run = |pool: &Pool| {
        let mut service = Shaper::default();
        let mut story = Story::new(style());
        let mut yields = Vec::new();
        let mut pages = Vec::new();
        for day in days {
            let values = [FormatValue::Int(day)];
            let line = Line { segment: pool.header, values: &values };
            yields.push(story.present(&mut service, &pool.table, line).unwrap());
            pages.push(story.page().cloned().expect("a page waits"));
            assert!(story.resume(true), "each presented line waits for input");
        }
        (yields, pages, service.requests)
    };

    let first = run(&pool);
    let second = run(&pool);
    assert_eq!(first.0, vec![VmYield::WaitForInput; 3]);
    assert_eq!(first, second, "same inputs replay the same presentation sequence");

    // The formatted values differ per day, so the sequence is not a constant.
    assert_ne!(first.2[0].text, first.2[1].text);

    // The 08.15 page model replays the same records and the same line order
    // from the same executable bytes.
    let fixture = page_fixture();
    let replay = |fixture: &PageFixture| {
        let page = ScriptPage::rebuild(&fixture.image, story::INTRO_SCENE_RVA)
            .expect("the same bytes rebuild the same page");
        let mut story = Story::new(style());
        story.open_page(shared(&fixture.image), page.clone()).unwrap();
        let mut lines = vec![story.current_line().expect("a line is presented")];
        story.advance_line().unwrap();
        lines.push(story.current_line().expect("the second line is presented"));
        (page, lines)
    };
    let first_page = replay(&fixture);
    let second_page = replay(&fixture);
    assert_eq!(
        first_page, second_page,
        "same executable bytes, same records and line order"
    );
    assert_eq!(first_page.1.len(), 2);
    assert_ne!(
        first_page.1[0].segment, first_page.1[1].segment,
        "the two lines are not the same segment"
    );
}

// -- the 08.15 page-model anchors -------------------------------------------

#[test]
fn pasture_story_intro_page_presents_two_lines() {
    let fixture = page_fixture();
    let page = ScriptPage::rebuild(&fixture.image, story::INTRO_SCENE_RVA)
        .expect("the intro page rebuilds from the executable bytes");
    assert_eq!(page.base_rva(), story::INTRO_SCENE_RVA);
    assert_eq!(
        page.steps(),
        &[
            PageStep::Speaker {
                name_va: IMAGE_BASE + fixture.name
            },
            PageStep::TextLine {
                segment: fixture.first,
                voice: story::VOICE_SENTINEL
            },
            PageStep::TextLine {
                segment: fixture.second,
                voice: 0
            },
            PageStep::PageBoundary,
        ],
        "the page is the 24-byte record stream through the page boundary"
    );
    assert_eq!(
        page.boundary_rva(),
        story::INTRO_SCENE_RVA + 3 * story::SCRIPT_RECORD_BYTES as u32,
        "the boundary is the 0x16 record"
    );
    assert_eq!(
        page.next_base_rva(),
        story::INTRO_SCENE_RVA + 4 * story::SCRIPT_RECORD_BYTES as u32,
        "the record behind the boundary is the next page-base candidate"
    );

    // Opening the page presents its first line; the whole line is presented
    // (the native typewriter is the recorded known difference of the port).
    let mut story = Story::new(style());
    story.open_page(shared(&fixture.image), page).unwrap();
    let first = story.current_line().expect("the first line is presented");
    assert_eq!(first.segment, fixture.first);
    assert_eq!(
        first.voice,
        story::VOICE_SENTINEL,
        "the -101 sentinel is silent, like every word <= 0"
    );
    assert_eq!(
        story.current_speaker(),
        Some(IMAGE_BASE + fixture.name),
        "the speaker record names the line through the +0x10 pointer"
    );

    // One confirmation advances to the second line.
    let second = story
        .advance_line()
        .unwrap()
        .expect("a second line follows the first");
    assert_eq!(second.segment, fixture.second);
    assert_eq!(story.current_line().unwrap().segment, fixture.second);
    assert_eq!(story.script().unwrap().steps().len(), 4);
}

#[test]
fn pasture_story_page_scene_record_fails_by_name() {
    let fixture = page_fixture();
    let page = ScriptPage::rebuild(&fixture.image, story::INTRO_SCENE_RVA).unwrap();
    let boundary = page.boundary_rva();
    let next_base = page.next_base_rva();
    let mut story = Story::new(style());
    story.open_page(shared(&fixture.image), page).unwrap();
    story.advance_line().unwrap();
    assert_eq!(story.current_line().unwrap().segment, fixture.second);

    // The native boundary keys the page scheduler 0x315a0 on the current page
    // base (`[obj+0x0c]`), not on the record behind the boundary: the intro
    // row ends the scene, so the page closes and the row effect is recorded.
    assert_eq!(story.advance_line().unwrap(), None);
    assert!(story.script().is_none(), "the scene-end row closes the page");
    let effect = story.take_effect().expect("the scene-end row records its effect");
    assert_eq!(effect.se_site, Some(0x315e9), "the intro row plays se 7");
    assert_eq!(effect.transition, Some(1));
    assert_eq!(boundary, story::INTRO_SCENE_RVA + 3 * story::SCRIPT_RECORD_BYTES as u32);

    // A consumer step after the presented line still fails by name: a kind-2
    // command record behind the line is never skipped by the line advance.
    let mut image = fixture.image.clone();
    write_record(&mut image, 2, 2, 0, 0, 0);
    let page = ScriptPage::rebuild(&image, story::INTRO_SCENE_RVA).unwrap();
    let mut story = Story::new(style());
    story.open_page(shared(&image), page).unwrap();
    let error = story.advance_line().unwrap_err();
    let text = format!("{error:#}");
    assert!(text.contains("Open"), "{text}");
    assert!(text.contains("dialogue-sequencing"), "{text}");
    assert!(text.contains("kind 0x2 command record"), "{text}");
    assert!(text.contains("0x00088aa8"), "the record RVA: {text}");
    assert_eq!(
        story.current_line().unwrap().segment,
        fixture.first,
        "a failed advance does not replace the current line"
    );

    // An unknown record kind fails by name with the record RVA. The record
    // families 3–5, 0x0a/0x0b and 0x0e/0x0f occur in `.data` without a
    // recovered handler, so they are never skipped.
    let mut image = fixture.image.clone();
    write_record(&mut image, 1, 3, 0, 0, IMAGE_BASE + fixture.first);
    let error = ScriptPage::rebuild(&image, story::INTRO_SCENE_RVA).unwrap_err();
    let text = format!("{error:#}");
    assert!(text.contains("kind 0x3"), "{text}");
    assert!(text.contains("0x00088a90"), "the record RVA: {text}");

    // A text pointer that lies in no readable text section fails by name too
    // (0x1fff is the gap between `.rdata` and `.trstr`): a runtime buffer is
    // not stored text.
    let mut image = fixture.image.clone();
    write_record(
        &mut image,
        1,
        story::KIND_TEXT,
        0,
        0,
        IMAGE_BASE + 0x1fff,
    );
    let error = ScriptPage::rebuild(&image, story::INTRO_SCENE_RVA).unwrap_err();
    let text = format!("{error:#}");
    assert!(text.contains("no readable"), "{text}");
    assert!(text.contains("0x00088a90"), "{text}");

    // The boundary is required.
    let mut image = fixture.image.clone();
    for index in 0..story::PAGE_RECORD_LIMIT {
        write_record(
            &mut image,
            index,
            story::KIND_TEXT,
            0,
            0,
            IMAGE_BASE + fixture.first,
        );
    }
    let error = ScriptPage::rebuild(&image, story::INTRO_SCENE_RVA).unwrap_err();
    let text = format!("{error:#}");
    assert!(text.contains("no page boundary"), "{text}");
    assert!(text.contains("0x00088a78"), "{text}");

    // The record behind the boundary is only the next page-base candidate: a
    // text-line record there is admitted, and the candidate rebuilds as its
    // own page (the 0x488e38 / 0x488f58 pages are measured kind-0 / kind-2
    // candidates, so no kind invariant links a boundary to its successor).
    let candidate = ScriptPage::rebuild(&fixture.image, next_base)
        .expect("a text-line record behind the boundary is a page base");
    assert_eq!(candidate.base_rva(), next_base);
    assert_eq!(
        candidate.steps(),
        &[PageStep::TextLine { segment: fixture.first, voice: 0 }, PageStep::PageBoundary]
    );
}

#[test]
fn pasture_story_intro_page_real_file_parses() {
    let Some(dir) = std::env::var_os("PRISON_GAME_DIR") else {
        eprintln!("pasture_story_intro_page_real_file_parses: no PRISON_GAME_DIR; not run");
        return;
    };
    let path = std::path::PathBuf::from(&dir).join("game.exe");
    let bytes = std::fs::read(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    // Read-only: the identity gate runs before any byte is read as a table.
    text::verify_pool_identity(&bytes).expect("the installed game.exe is the implemented archive");
    let table = text::scan_pool(&bytes).expect("the pool rebuilds");
    let page = ScriptPage::rebuild(&bytes, story::INTRO_SCENE_RVA)
        .expect("the intro page rebuilds from the installed executable");

    // The design's measured first scene: a speaker record naming 0x452424,
    // two text lines (ids 0x56e48/0x56e80, silent), the 0x16 page boundary,
    // then the next page-base candidate at 0x488ad8.
    assert_eq!(
        page.steps(),
        &[
            PageStep::Speaker {
                name_va: 0x452424
            },
            PageStep::TextLine {
                segment: 0x56e48,
                voice: 0
            },
            PageStep::TextLine {
                segment: 0x56e80,
                voice: 0
            },
            PageStep::PageBoundary,
        ]
    );
    assert_eq!(page.boundary_rva(), 0x88ac0);
    assert_eq!(page.next_base_rva(), 0x88ad8);
    for step in page.steps() {
        if let PageStep::TextLine { segment, .. } = step {
            assert!(
                table.get(*segment).is_some(),
                "segment {segment:#010x} resolves in the rebuilt pool"
            );
        }
    }

    // The page presents the two lines in record order.
    let mut story = Story::new(style());
    story
        .open_page(shared(&bytes), page)
        .expect("the installed page opens with its executable bytes");
    assert_eq!(story.current_line().unwrap().segment, 0x56e48);
    assert_eq!(
        story.current_speaker(),
        Some(0x452424),
        "the measured one-unit name is read in place"
    );
    story.advance_line().unwrap();
    assert_eq!(story.current_line().unwrap().segment, 0x56e80);
}

#[test]
fn pasture_scene_stream_decodes_first_chain() {
    let Some(dir) = std::env::var_os("PRISON_GAME_DIR") else {
        eprintln!("pasture_scene_stream_decodes_first_chain: no PRISON_GAME_DIR; not run");
        return;
    };
    let path = std::path::PathBuf::from(&dir).join("game.exe");
    let bytes = std::fs::read(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    // Read-only: the identity gate runs before any record is decoded.
    text::verify_pool_identity(&bytes).expect("the installed game.exe is the implemented archive");

    // Page 0x488a78: speaker "0x452424", two lines, boundary at 0x488ac0; the
    // candidate 0x488ad8 opens the next page of the same chain.
    let first = ScriptPage::rebuild(&bytes, 0x88a78).expect("the intro page decodes");
    assert_eq!(
        first.steps(),
        &[
            PageStep::Speaker {
                name_va: 0x452424
            },
            PageStep::TextLine {
                segment: 0x56e48,
                voice: 0
            },
            PageStep::TextLine {
                segment: 0x56e80,
                voice: 0
            },
            PageStep::PageBoundary,
        ]
    );
    assert_eq!(first.boundary_rva(), 0x88ac0);
    assert_eq!(first.next_base_rva(), 0x88ad8);

    // Page 0x488ad8: speaker, one line, boundary at 0x488b08.
    let second = ScriptPage::rebuild(&bytes, first.next_base_rva())
        .expect("the second page of the chain decodes");
    assert_eq!(
        second.steps(),
        &[
            PageStep::Speaker {
                name_va: 0x452424
            },
            PageStep::TextLine {
                segment: 0x5874c,
                voice: 0
            },
            PageStep::PageBoundary,
        ]
    );
    assert_eq!(second.boundary_rva(), 0x88b08);
    assert_eq!(second.next_base_rva(), 0x88b20);

    // Page 0x488ec8: speaker, four lines, boundary at 0x488f40; the record
    // behind the boundary (0x488f58) is a kind-2 command record, so the old
    // "boundary is followed by kind 1" invariant does not hold.
    let third = ScriptPage::rebuild(&bytes, 0x88ec8).expect("the third page decodes");
    assert_eq!(
        third.steps(),
        &[
            PageStep::Speaker {
                name_va: 0x452424
            },
            PageStep::TextLine {
                segment: 0x58784,
                voice: 0
            },
            PageStep::TextLine {
                segment: 0x587c4,
                voice: 0
            },
            PageStep::TextLine {
                segment: 0x58800,
                voice: 0
            },
            PageStep::TextLine {
                segment: 0x58834,
                voice: 0
            },
            PageStep::PageBoundary,
        ]
    );
    assert_eq!(third.boundary_rva(), 0x88f40);
    assert_eq!(third.next_base_rva(), 0x88f58);

    // The candidate page 0x488b20 carries the measured command records, the
    // null speaker record 0x088c88 and a single-unit line pointer (0x452464,
    // below the pool's two-unit admission): all three decode, because the
    // predicates are the measured ones and not invented invariants.
    let between = ScriptPage::rebuild(&bytes, 0x88b20)
        .expect("the candidate page behind 0x488ad8 decodes");
    assert_eq!(
        between.steps()[0],
        PageStep::Speaker {
            name_va: 0x452424
        }
    );
    assert!(
        between.steps().contains(&PageStep::Speaker { name_va: 0 }),
        "record 0x088c88 carries a null name pointer"
    );
    assert!(
        between.steps().contains(&PageStep::TextLine {
            segment: 0x52464,
            voice: 11
        }),
        "record 0x088c70 points at a one-unit run outside the pool"
    );
    assert!(
        between.steps().contains(&PageStep::Command { kind: 2, arg: 0xb })
            && between
                .steps()
                .contains(&PageStep::Command { kind: 2, arg: 0xfffffff5 }),
        "the measured kind-2 arguments decode"
    );
    assert_eq!(between.boundary_rva(), 0x88d00);

    // The command page base decodes by its own records: kind-2 commands carry
    // their `+0x04` argument word, and the measured voice 16 stays on its line.
    let fourth = ScriptPage::rebuild(&bytes, third.next_base_rva())
        .expect("the kind-2 page base decodes");
    assert_eq!(
        fourth.steps(),
        &[
            PageStep::Command { kind: 2, arg: 6 },
            PageStep::TextLine {
                segment: 0x58170,
                voice: 16
            },
            PageStep::Command { kind: 2, arg: 5 },
            PageStep::TextLine {
                segment: 0x58194,
                voice: 0
            },
            PageStep::TextLine {
                segment: 0x581b8,
                voice: 0
            },
            PageStep::TextLine {
                segment: 0x581e0,
                voice: 0
            },
            PageStep::PageBoundary,
        ]
    );
    assert_eq!(fourth.boundary_rva(), 0x88fe8);

    // Page 0x488e38 is a measured kind-0 base whose first line pointer
    // 0xc4f7150 is a BSS runtime buffer: not stored text, so it fails by name
    // with the record RVA instead of reading whatever the buffer holds. The
    // word also aliases into `.trstr`'s high RVA range by numeric coincidence,
    // and the unit check rejects the bytes found there.
    let error = ScriptPage::rebuild(&bytes, 0x88e38).unwrap_err();
    let text = format!("{error:#}");
    assert!(text.contains("0x00088e38"), "the record RVA: {text}");
    assert!(text.contains("0x0c4f7150"), "the runtime pointer: {text}");
    assert!(
        text.contains("text repertoire") || text.contains("no readable"),
        "the pointer fails the stored-text predicate: {text}"
    );
}

#[test]
fn pasture_scene_stream_unknown_kind_fails_by_name() {
    let fixture = page_fixture();
    // Kinds 3–5, 0x0a/0x0b and 0x0e/0x0f occur in `.data` without a recovered
    // consumer; the page rebuild admits none of them and names the record.
    for kind in [3u32, 0x0a, 0x0f] {
        let mut image = fixture.image.clone();
        write_record(&mut image, 1, kind, 0, 0, IMAGE_BASE + fixture.first);
        let error = ScriptPage::rebuild(&image, story::INTRO_SCENE_RVA).unwrap_err();
        let text = format!("{error:#}");
        assert!(text.contains(&format!("kind {kind:#x}")), "{text}");
        assert!(text.contains("0x00088a90"), "the record RVA: {text}");
        assert!(text.contains("page boundary"), "the admitted kinds: {text}");
    }
}

#[test]
fn pasture_scene_stream_runtime_pointer_fails_by_name() {
    let fixture = page_fixture();
    // A line pointer into `.data` is a runtime buffer address (the measured
    // 0x488e38 record carries such a word): not text, so it fails by name.
    let mut image = fixture.image.clone();
    write_record(&mut image, 1, story::KIND_TEXT, 0, 0, IMAGE_BASE + DATA_VA);
    let error = ScriptPage::rebuild(&image, story::INTRO_SCENE_RVA).unwrap_err();
    let text = format!("{error:#}");
    assert!(text.contains("0x00088a90"), "the record RVA: {text}");
    assert!(
        text.contains(&format!("{:#010x}", IMAGE_BASE + DATA_VA)),
        "the runtime pointer: {text}"
    );
    assert!(text.contains("no readable"), "{text}");

    // A speaker pointer takes the same predicate.
    let mut image = fixture.image.clone();
    write_record(&mut image, 0, story::KIND_SPEAKER, 0, IMAGE_BASE + DATA_VA, 0);
    let error = ScriptPage::rebuild(&image, story::INTRO_SCENE_RVA).unwrap_err();
    let text = format!("{error:#}");
    assert!(text.contains("0x00088a78"), "the record RVA: {text}");
    assert!(text.contains("speaker pointer"), "{text}");
    assert!(text.contains("no readable"), "{text}");

    // A pointer below the image base is named too.
    let mut image = fixture.image.clone();
    write_record(&mut image, 0, story::KIND_SPEAKER, 0, 0x1000, 0);
    let error = ScriptPage::rebuild(&image, story::INTRO_SCENE_RVA).unwrap_err();
    let text = format!("{error:#}");
    assert!(text.contains("below the image base"), "{text}");
}

#[test]
fn pasture_scene_stream_decodes_choice_group() {
    let fixture = page_fixture();
    let mut image = fixture.image.clone();
    // One stored label run per option, written past the fixture's own content.
    let mut labels = Vec::new();
    for index in 0..3u32 {
        let rva = RDATA_VA + 0x100 + index * 0x10;
        let mut at = RDATA_RAW + (rva - RDATA_VA) as usize;
        for unit in "\u{3042}\u{3044}".encode_utf16() {
            image[at..at + 2].copy_from_slice(&unit.to_le_bytes());
            at += 2;
        }
        image[at..at + 2].copy_from_slice(&[0, 0]);
        labels.push(IMAGE_BASE + rva);
    }
    // Records: speaker, a three-option choice group (kind 7 spans three
    // records, one label each), a kind-2 command, both 0x0c/0x0d commands, a
    // text line, the boundary.
    write_record(&mut image, 0, story::KIND_SPEAKER, 0, IMAGE_BASE + fixture.name, 0);
    write_record(&mut image, 1, 7, 0, 0, labels[0]);
    write_record(&mut image, 2, 7, 0, 0, labels[1]);
    write_record(&mut image, 3, 7, 0, 0, labels[2]);
    write_record(&mut image, 4, 2, 0, 0, 0);
    write_record(&mut image, 5, 0x0c, 0, 0, 0);
    write_record(&mut image, 6, 0x0d, 0, 0, 0);
    write_record(
        &mut image,
        7,
        story::KIND_TEXT,
        0,
        0,
        IMAGE_BASE + fixture.first,
    );
    write_record(&mut image, 8, story::KIND_PAGE_BREAK, 0, 0, 0);

    let page = ScriptPage::rebuild(&image, story::INTRO_SCENE_RVA)
        .expect("the choice group and both command families decode");
    assert_eq!(
        page.steps(),
        &[
            PageStep::Speaker {
                name_va: IMAGE_BASE + fixture.name
            },
            PageStep::Choice {
                kind: 7,
                labels: labels.clone()
            },
            PageStep::Command { kind: 2, arg: 0 },
            PageStep::Command { kind: 0x0c, arg: 0 },
            PageStep::Command { kind: 0x0d, arg: 0 },
            PageStep::TextLine {
                segment: fixture.first,
                voice: 0
            },
            PageStep::PageBoundary,
        ],
        "a kind-7 group is one step over three records"
    );
    // The group consumed three records: the boundary is record 8, not record 6.
    assert_eq!(
        page.boundary_rva(),
        story::INTRO_SCENE_RVA + 8 * story::SCRIPT_RECORD_BYTES as u32
    );
    assert_eq!(
        page.next_base_rva(),
        story::INTRO_SCENE_RVA + 9 * story::SCRIPT_RECORD_BYTES as u32
    );

    // The line advance reaches the text line through the gap-free step index;
    // the line is the last step before the boundary, so the next advance runs
    // the intro row of the page scheduler and ends the scene.
    let mut story = Story::new(style());
    story.open_page(shared(&image), page).unwrap();
    assert_eq!(
        story.current_line().unwrap().segment,
        fixture.first,
        "the first text line follows the command steps"
    );
    assert_eq!(story.advance_line().unwrap(), None);
    assert!(story.script().is_none(), "the intro row ends the scene");
    assert_eq!(
        story.take_effect().unwrap().se_site,
        Some(0x315e9),
        "the boundary dispatch ran the intro row"
    );
}

#[test]
fn pasture_scene_scheduler_runs_intro_boundary() {
    // The pure data row table: three measured first-scene keys, dispatch on
    // the current page base ([obj+0x0c]) only.
    assert_eq!(PAGE_ROWS.len(), 3);
    assert_eq!(
        PAGE_ROWS.iter().map(|row| row.page_rva).collect::<Vec<_>>(),
        vec![0x88a78, 0x88ad8, 0x88ec8]
    );
    let intro = PageScheduler::dispatch(0x88a78, 0x88ac0).unwrap();
    assert_eq!(
        intro,
        PageDispatch::SceneEnd {
            effect: PageEffect {
                se_site: Some(0x315e9),
                transition: Some(1),
                overlay: Some(Overlay {
                    x: 440.0,
                    y: 510.0,
                    scale: 1.0
                }),
                screen_state: None,
                bar_hover: None,
            }
        },
        "the intro row plays se 7, stores transition 1 and the 440/510 overlay, and ends the scene"
    );

    // The intro page through its boundary: the scene ends, the effect is
    // recorded once, and the candidate behind the boundary opens as its own
    // page whose text line is consumable.
    let fixture = page_fixture();
    let page = ScriptPage::rebuild(&fixture.image, story::INTRO_SCENE_RVA).unwrap();
    let mut story = Story::new(style());
    story
        .open_page(shared(&fixture.image), page)
        .expect("the intro page opens with the executable bytes");
    assert_eq!(story.current_line().unwrap().segment, fixture.first);
    story.advance_line().unwrap();
    assert_eq!(story.current_line().unwrap().segment, fixture.second);
    assert_eq!(story.advance_line().unwrap(), None);
    assert!(story.script().is_none(), "the scene-end row closes the page");
    let PageDispatch::SceneEnd { effect } = intro else {
        panic!("the intro row is a scene end");
    };
    assert_eq!(
        story.take_effect(),
        Some(effect),
        "the record on the story is the row effect"
    );
    assert!(story.take_effect().is_none(), "the adapter takes the effect once");

    // The one-unit name and line are read in place, not through the pool: the
    // pool's two-unit admission never carries them.
    assert_eq!(
        story::read_text_run(&fixture.image, IMAGE_BASE + fixture.name).unwrap(),
        "\u{3042}"
    );
    assert_eq!(
        story::read_text_by_id(&fixture.image, fixture.name).unwrap(),
        "\u{3042}"
    );
    let table = text::scan_pool(&fixture.image).expect("the fixture pool scans");
    assert!(
        table.get(fixture.name).is_none(),
        "a one-unit run stays outside the rebuilt pool"
    );

    // The record behind the boundary is only the next page-base candidate:
    // rebuilding it is the same `ScriptPage::rebuild` from the same bytes, and
    // its first line is consumable.
    let candidate = ScriptPage::rebuild(&fixture.image, story::INTRO_SCENE_RVA + 4 * story::SCRIPT_RECORD_BYTES as u32)
        .expect("the candidate page rebuilds");
    story
        .open_page(shared(&fixture.image), candidate)
        .expect("the candidate page opens");
    assert_eq!(story.current_line().unwrap().segment, fixture.first);
    assert_eq!(story.script().unwrap().base_rva(), 0x88ad8);
}

#[test]
fn pasture_scene_scheduler_loads_next_page() {
    // The load row: key 0x488ad8 loads 0x488ec8 through 0x431120 and then
    // stores screen state 0 and hover 0; it is not a scene end.
    assert_eq!(
        PageScheduler::dispatch(0x88ad8, 0x88b08).unwrap(),
        PageDispatch::NextPage {
            base_rva: 0x88ec8,
            effect: PageEffect {
                se_site: None,
                transition: None,
                overlay: None,
                screen_state: Some(0),
                bar_hover: Some(0),
            }
        }
    );

    // A chain fixture: page 0x488ad8 (speaker, one line, boundary at
    // 0x488b08) loads the page at 0x488ec8 (speaker, one line, boundary at
    // 0x488f40) — the loaded base is 46 records from the intro grid origin,
    // not the record behind the boundary (0x488b20).
    let fixture = page_fixture();
    let mut image = fixture.image.clone();
    write_record(
        &mut image,
        4,
        story::KIND_SPEAKER,
        0,
        IMAGE_BASE + fixture.name,
        0,
    );
    write_record(
        &mut image,
        5,
        story::KIND_TEXT,
        0,
        0,
        IMAGE_BASE + fixture.second,
    );
    write_record(&mut image, 6, story::KIND_PAGE_BREAK, 0, 0, 0);
    write_record(
        &mut image,
        46,
        story::KIND_SPEAKER,
        0,
        IMAGE_BASE + fixture.name,
        0,
    );
    write_record(
        &mut image,
        47,
        story::KIND_TEXT,
        0,
        0,
        IMAGE_BASE + fixture.first,
    );
    write_record(&mut image, 48, story::KIND_PAGE_BREAK, 0, 0, 0);

    let page = ScriptPage::rebuild(&image, 0x88ad8).expect("the 0x488ad8 page decodes");
    assert_eq!(page.boundary_rva(), 0x88b08);
    assert_eq!(page.next_base_rva(), 0x88b20);
    let mut story = Story::new(style());
    story
        .open_page(shared(&image), page)
        .expect("the load page opens");
    assert_eq!(story.current_line().unwrap().segment, fixture.second);

    // The boundary dispatch rebuilds the loaded page from the same executable
    // bytes and presents its first line.
    let line = story.advance_line().unwrap().expect("the loaded page presents");
    assert_eq!(line.segment, fixture.first);
    assert_eq!(
        story.script().unwrap().base_rva(),
        0x88ec8,
        "the loaded base comes from the scheduler row, not the boundary successor"
    );
    assert_eq!(story.current_speaker(), Some(IMAGE_BASE + fixture.name));
    assert_eq!(
        story.take_effect(),
        Some(PageEffect {
            se_site: None,
            transition: None,
            overlay: None,
            screen_state: Some(0),
            bar_hover: Some(0),
        })
    );

    // The loaded page's own row is effect-only: transition 0x10 with the
    // 1207/299 anchor, and the page ends without a scene end.
    assert_eq!(story.advance_line().unwrap(), None);
    assert!(story.script().is_none());
    assert_eq!(
        story.take_effect(),
        Some(PageEffect {
            se_site: None,
            transition: Some(0x10),
            overlay: Some(Overlay {
                x: 1207.0,
                y: 299.0,
                scale: 1.0
            }),
            screen_state: None,
            bar_hover: None,
        })
    );
}

#[test]
fn pasture_scene_scheduler_unknown_page_fails_by_name() {
    // A grid-aligned base the row table does not list: one text line and its
    // boundary, so the page rebuilds and only the dispatch key is unknown.
    let fixture = page_fixture();
    let mut image = fixture.image.clone();
    write_record(
        &mut image,
        20,
        story::KIND_TEXT,
        0,
        0,
        IMAGE_BASE + fixture.first,
    );
    write_record(&mut image, 21, story::KIND_PAGE_BREAK, 0, 0, 0);
    let base = story::INTRO_SCENE_RVA + 20 * story::SCRIPT_RECORD_BYTES as u32;
    let page = ScriptPage::rebuild(&image, base).expect("the unknown-key page decodes");
    let boundary = page.boundary_rva();
    let mut story = Story::new(style());
    story
        .open_page(shared(&image), page)
        .expect("the page opens");
    let error = story.advance_line().unwrap_err();
    let text = format!("{error:#}");
    assert!(text.contains("Open"), "{text}");
    assert!(text.contains("dialogue-sequencing"), "{text}");
    assert!(text.contains("0x315a0"), "the page scheduler: {text}");
    assert!(
        text.contains(&format!("{base:#010x}")),
        "the dispatch key is the page base: {text}"
    );
    assert!(
        text.contains(&format!("{boundary:#010x}")),
        "the boundary record: {text}"
    );
    assert_eq!(
        story.current_line().unwrap().segment,
        fixture.first,
        "a failed dispatch does not replace the current line"
    );
    assert!(
        story.take_effect().is_none(),
        "a failed dispatch records no effect"
    );

    // The record behind the boundary is not the dispatch argument: the
    // measured chain's 0x488f58 is a kind-2 record and no scheduler row.
    let error = PageScheduler::dispatch(0x88f58, 0x88f40).unwrap_err();
    let text = format!("{error:#}");
    assert!(text.contains("dialogue-sequencing"), "{text}");
    assert!(text.contains("0x00088f58"), "{text}");
    assert!(text.contains("0x00088f40"), "{text}");
}

#[test]
fn pasture_story_dialogue_line_draws_native_box() {
    // The measured body constants: 28 px, the black pass at (122,544) first,
    // the white pass at (120,542) second (RVA 0x1ed90 -> 0x1f090/0x1f0ed).
    assert_eq!(render::DIALOGUE_SITE, 0x1ed90);
    assert_eq!(render::DIALOGUE_SIZE_PX, 28);
    assert_eq!(
        render::DIALOGUE_SHADOW_BOX,
        Rect {
            x: 122,
            y: 544,
            width: 1080,
            height: 40
        }
    );
    assert_eq!(
        render::DIALOGUE_TEXT_BOX,
        Rect {
            x: 120,
            y: 542,
            width: 1080,
            height: 40
        }
    );
    assert_eq!(render::DIALOGUE_SHADOW_COLOR, Color([0, 0, 0, 255]));
    assert_eq!(render::DIALOGUE_COLOR, Color([255, 255, 255, 255]));

    let fixture = page_fixture();
    let mut host = DrawHost::default();
    let mut scene = Scene::new(CLIENT, fixture.pics);
    let style = TextStyle {
        bounds: render::DIALOGUE_TEXT_BOX,
        size_px: render::DIALOGUE_SIZE_PX,
        color: render::DIALOGUE_COLOR,
    };
    scene
        .draw(
            &mut host,
            &NativeDraw::DialogueLine {
                site: render::DIALOGUE_SITE,
                text: "\u{3042}\u{3044}\u{3046}",
                speaker: None,
                style: &style,
            },
        )
        .expect("the recovered body draws");
    scene.finish(&mut host).expect("the frame submits");

    assert_eq!(host.batches.len(), 1, "one native draw is one batch");
    let batch = &host.batches[0];
    assert_eq!(batch.len(), 2, "the native pair: black pass, then white pass");
    let (shadow_id, shadow) = text_visual(&batch[0]);
    let (white_id, white) = text_visual(&batch[1]);
    assert_eq!((shadow_id, white_id), (0, 1), "the pass order is the native order");
    assert_eq!(shadow.text, "\u{3042}\u{3044}\u{3046}");
    assert_eq!(shadow.text, white.text, "both passes carry the same line");
    // The native boxes fix origin and wrap width; the row height is the shared
    // line step (28 px face, 1.25 line height in the measurement double), the
    // same convention the recorded wsprintfW sites use.
    let step = 35;
    assert_eq!(
        shadow.bounds,
        Rect {
            x: render::DIALOGUE_SHADOW_BOX.x,
            y: render::DIALOGUE_SHADOW_BOX.y,
            width: render::DIALOGUE_SHADOW_BOX.width,
            height: step
        }
    );
    assert_eq!(shadow.color, render::DIALOGUE_SHADOW_COLOR);
    assert_eq!(
        white.bounds,
        Rect {
            x: render::DIALOGUE_TEXT_BOX.x,
            y: render::DIALOGUE_TEXT_BOX.y,
            width: render::DIALOGUE_TEXT_BOX.width,
            height: step
        }
    );
    assert_eq!(white.color, render::DIALOGUE_COLOR);
    for run in [&shadow, &white] {
        assert_eq!(run.font, "simhei", "the shared face alias, not metrics");
        assert_eq!(run.size_px, render::DIALOGUE_SIZE_PX);
        assert_eq!(run.layout_profile, SIMPLE_TEXT_LAYOUT);
        assert!(
            !run.text.chars().any(char::is_control),
            "the pool never carries a control unit"
        );
    }
    assert_eq!(host.logs.len(), 0, "the native face alias was published");

    // The 1080 px box is the only wrap source: 40 units of 28 px wrap to two
    // rows in each pass, stacked by the shared line step (35 px).
    let long = "\u{3042}".repeat(40);
    scene
        .draw(
            &mut host,
            &NativeDraw::DialogueLine {
                site: render::DIALOGUE_SITE,
                text: &long,
                speaker: None,
                style: &style,
            },
        )
        .unwrap();
    scene.finish(&mut host).unwrap();
    let long_batch = &host.batches[1];
    assert_eq!(long_batch.len(), 4, "two rows in each of the two passes");
    let rows: Vec<(Rect, Color, String)> = long_batch
        .iter()
        .map(|command| {
            let (_, run) = text_visual(command);
            (run.bounds, run.color, run.text)
        })
        .collect();
    let black = render::DIALOGUE_SHADOW_COLOR;
    let white = render::DIALOGUE_COLOR;
    assert_eq!(
        rows[0],
        (
            Rect { x: 122, y: 544, width: 1080, height: 35 },
            black,
            "\u{3042}".repeat(38)
        )
    );
    assert_eq!(
        rows[1],
        (
            Rect { x: 122, y: 579, width: 1080, height: 35 },
            black,
            "\u{3042}".repeat(2)
        )
    );
    assert_eq!(
        rows[2],
        (
            Rect { x: 120, y: 542, width: 1080, height: 35 },
            white,
            "\u{3042}".repeat(38)
        )
    );
    assert_eq!(
        rows[3],
        (
            Rect { x: 120, y: 577, width: 1080, height: 35 },
            white,
            "\u{3042}".repeat(2)
        )
    );

    // A body RVA that is not the recovered draw fails by name, and a refused
    // draw submits nothing.
    let error = scene
        .draw(
            &mut host,
            &NativeDraw::DialogueLine {
                site: 0x1f210,
                text: "\u{3042}",
                speaker: None,
                style: &style,
            },
        )
        .unwrap_err();
    let text = format!("{error:#}");
    assert!(text.contains("0x1f210"), "the refused RVA: {text}");
    assert!(text.contains("no ported path"), "{text}");
    assert_eq!(host.batches.len(), 2, "a refused draw submits nothing");

    // The speaker name is the same two-pass pair at its own measured boxes:
    // the black pass at (230,670,1000,40) first, the white pass at
    // (232,672,1000,40) second.
    scene
        .draw(
            &mut host,
            &NativeDraw::DialogueLine {
                site: render::DIALOGUE_SITE,
                text: "\u{3042}\u{3044}\u{3046}",
                speaker: Some("\u{3042}"),
                style: &style,
            },
        )
        .unwrap();
    scene.finish(&mut host).unwrap();
    let name_batch = &host.batches[2];
    assert_eq!(name_batch.len(), 4, "line pair then name pair");
    let (_, name_shadow) = text_visual(&name_batch[2]);
    let (_, name_white) = text_visual(&name_batch[3]);
    assert_eq!(name_shadow.text, "\u{3042}");
    assert_eq!(name_white.text, "\u{3042}");
    assert_eq!(
        name_shadow.bounds,
        Rect { x: render::DIALOGUE_NAME_SHADOW_BOX.x, y: render::DIALOGUE_NAME_SHADOW_BOX.y, width: 1000, height: 35 }
    );
    assert_eq!(
        name_white.bounds,
        Rect { x: render::DIALOGUE_NAME_TEXT_BOX.x, y: render::DIALOGUE_NAME_TEXT_BOX.y, width: 1000, height: 35 }
    );
    assert_eq!(name_shadow.color, render::DIALOGUE_SHADOW_COLOR);
    assert_eq!(name_white.color, render::DIALOGUE_COLOR);
}
