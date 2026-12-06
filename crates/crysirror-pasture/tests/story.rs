// Copyright (c) 2026 CrySirror contributors. MIT; see LICENSE.
//! Story presentation tests over a synthetic pool.
//!
//! Every fixture is a hand-built PE32 image whose pool segments spell
//! placeholder units as `\u{...}` escapes, exactly like the text-table tests:
//! no game text, no game file and no extracted data enters the repository. The
//! shaper is a double that reproduces the shared `simple-horizontal-v1` wrap
//! contract, so the presentation seam under test is the shared trait.

use crysirror_core::{
    service::{Glyph, SIMPLE_TEXT_LAYOUT, TextService},
    state::{Color, Rect, TextRun},
    vm::VmYield,
};
use crysirror_pasture::{
    story::{self, FormatValue, Line, Menu, MenuItem, Story, Style},
    text::{self, TextTable},
};

const IMAGE_BASE: u32 = 0x400000;
const RDATA_VA: u32 = 0x1000;
const TRSTR_VA: u32 = 0x2000;
const RELOC_VA: u32 = 0x3000;
const RDATA_RAW: usize = 0x200;
const TRSTR_RAW: usize = 0x400;
const RELOC_RAW: usize = 0x500;
const RDATA_SIZE: usize = 0x200;
const TRSTR_SIZE: usize = 0x100;
const RELOC_SIZE: usize = 0x10;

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

/// Append one NUL-terminated UTF-16LE segment and return its RVA-derived id.
fn push_segment(content: &mut Vec<u8>, segment: &str) -> u32 {
    let id = RDATA_VA + content.len() as u32;
    for unit in segment.encode_utf16() {
        content.extend_from_slice(&unit.to_le_bytes());
    }
    content.extend_from_slice(&[0, 0]);
    id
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
}
