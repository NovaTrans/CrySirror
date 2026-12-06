// Copyright (c) 2026 CrySirror contributors. MIT; see LICENSE.
//! Story presentation for the implemented title archive (`prison-i386-2026-06`).
//!
//! A dialogue line is a pool segment addressed by its RVA-derived id
//! ([`crate::text::TextTable`]), formatted with the segment's own `%d`/`%s`
//! conversions, shaped by the shared text service, wrapped to the fixed display
//! width and then waited on with [`VmYield::WaitForInput`]. No text is stored
//! here: a line is an id plus borrowed values, and a page keeps the id and the
//! glyph geometry only.
//!
//! Evidence (static read of the installed binary; the program is never
//! executed):
//!
//! * the pool carries no `\n` and no control unit anywhere (census in
//!   `docs/native-api/pasture.md` §4.3, reproduced by
//!   [`crate::text::scan_pool`]), so a row break can only come from the fixed
//!   display width. The shaper is therefore asked for [`SIMPLE_TEXT_LAYOUT`],
//!   the profile whose `simple-horizontal-unwrapped-v1` counterpart is
//!   documented as carrying the same metrics *without* automatic width
//!   wrapping (`crysirror_core::service`);
//! * the choice menu is a hit-rectangle list: the native screens test the
//!   pointer with `PtInRect` against each entry (menu bodies `0x2b990`,
//!   `0x2f7a0` and `0x17780`). An entry's label is another pool id, never a
//!   stored string, because no text enters the repository;
//! * per-scene dialogue sequencing is not recovered. The text-heavy bodies
//!   `0x42c9f`, `0x10000a`, `0x1baa0`, `0xf1bd` and `0x421d5` (probe §4.3)
//!   stay the named `Open` [`open_scene`] failure, so reaching a scene reports
//!   its RVA and behaviour name instead of skipping it (S8: the owner requires
//!   the complete native behaviour, not a playable subset).
//!
//! The only presentation seam is [`TextService::layout`]: this module hands the
//! shared shaper one [`TextRun`] and never shapes or rasterises a glyph itself.
//! It is also handed no [`crysirror_core::service::HostServices`] handle, so no
//! write path exists in this module at all.

use std::ops::Range;

use anyhow::{Context, Result, bail};
use crysirror_core::{
    service::{Glyph, SIMPLE_TEXT_LAYOUT, TextService},
    state::{Color, Rect, TextRun},
    vm::VmYield,
};

use crate::text::{TextSegment, TextTable};

/// Behaviour name the profile's `Open` rows report next to their RVA.
pub const SCENE_BEHAVIOUR: &str = "dialogue display and per-scene text sequencing";

/// Dialogue scene bodies whose per-scene sequencing is unrecovered (probe §4.3,
/// `0x42c9f` 8 references, `0x10000a` 4, `0x1baa0` 4, `0xf1bd` 3, `0x421d5` 3).
pub const DIALOGUE_SCENES: [u32; 5] = [0x42c9f, 0x10000a, 0x1baa0, 0xf1bd, 0x421d5];

/// One pixel in 26.6 fixed point: 64 units per pixel, the unit of [`Glyph`]
/// positions.
const FIXED_ONE: i64 = 64;

/// The failure a scene body is reached with: a named `Open` carrying the RVA and
/// the behaviour name for the profile's dialogue bodies, and a named miss for
/// any other body.
pub fn open_scene(rva: u32) -> anyhow::Error {
    if DIALOGUE_SCENES.contains(&rva) {
        anyhow::anyhow!(
            "Open: {SCENE_BEHAVIOUR} is unrecovered for scene {rva:#010x}: the text-heavy body \
             needs its dialogue order before the scene can run (probe §4.3)"
        )
    } else {
        anyhow::anyhow!(
            "unknown dialogue scene {rva:#010x}: it is not one of the profile's dialogue bodies \
             {DIALOGUE_SCENES:?} ({SCENE_BEHAVIOUR}, probe §4.3)"
        )
    }
}

/// One `wsprintfW` substitution a line supplies for its segment's conversions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FormatValue<'a> {
    /// A `%d` conversion.
    Int(i32),
    /// A `%s` conversion; the text must carry no control unit, since the pool
    /// never carries one and a newline would make the row break source-driven.
    Text(&'a str),
}

/// Substitute `values` into `segment` in order; `%%` emits one `%`.
///
/// The census sees only `%d` and `%s` (11 and 21 segments, probe §4.3), so any
/// other conversion is an unknown call site and fails by name rather than
/// passing through, and the value count must match the conversion count.
pub fn format_segment(segment: &TextSegment, values: &[FormatValue<'_>]) -> Result<String> {
    let id = segment.id();
    let mut out = String::with_capacity(segment.text().len());
    let mut rest = segment.text().chars();
    let mut used = 0usize;
    while let Some(character) = rest.next() {
        if character != '%' {
            out.push(character);
            continue;
        }
        let Some(conversion) = rest.next() else {
            bail!("text segment {id:#010x} ends with a lone '%'");
        };
        match conversion {
            '%' => out.push('%'),
            'd' => {
                match values.get(used) {
                    Some(FormatValue::Int(value)) => out.push_str(&value.to_string()),
                    Some(FormatValue::Text(_)) => bail!(
                        "text segment {id:#010x} conversion {} is %d but the value is text",
                        used + 1
                    ),
                    None => bail!(
                        "text segment {id:#010x} ran out of values at conversion {}",
                        used + 1
                    ),
                }
                used += 1;
            }
            's' => {
                match values.get(used) {
                    Some(FormatValue::Text(value)) => out.push_str(value),
                    Some(FormatValue::Int(_)) => bail!(
                        "text segment {id:#010x} conversion {} is %s but the value is an integer",
                        used + 1
                    ),
                    None => bail!(
                        "text segment {id:#010x} ran out of values at conversion {}",
                        used + 1
                    ),
                }
                used += 1;
            }
            other => bail!("text segment {id:#010x} carries the unknown conversion '%{other}'"),
        }
    }
    if used != values.len() {
        bail!(
            "text segment {id:#010x} has {used} conversions but {} values were supplied",
            values.len()
        );
    }
    if out.chars().any(char::is_control) {
        bail!("text segment {id:#010x} formats to a control unit, which the pool never carries");
    }
    Ok(out)
}

/// One displayed line: the pool id plus the values its conversions consume.
#[derive(Clone, Copy, Debug)]
pub struct Line<'a> {
    /// Segment id (the RVA-derived id from [`TextTable`]).
    pub segment: u32,
    /// Substitutions for the segment's conversions, in order.
    pub values: &'a [FormatValue<'a>],
}

/// Where and how a line is displayed.
///
/// The probe measures no text-area rectangle (its §4.3 wrapping row is a
/// behaviour estimate, not geometry), so the caller supplies the rectangle and
/// this module never invents display geometry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Style {
    /// Host font alias the shared shaper resolves.
    pub font: String,
    /// Em size in pixels.
    pub size_px: u16,
    /// Display rectangle; its width is the fixed wrap width.
    pub bounds: Rect,
    /// Glyph colour.
    pub color: Color,
}

/// One wrapped display row: a half-open glyph range in [`Page::glyphs`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    /// Glyph indices this row covers.
    pub glyphs: Range<usize>,
    /// Baseline of the row in 26.6 units.
    pub baseline_26_6: i32,
    /// Row width from the first glyph origin to the last glyph advance.
    pub advance_26_6: i32,
}

/// One presented page: the segment id and its wrapped rows.
///
/// The formatted text goes to the shaper and is not retained, so a page holds
/// ids and geometry only and never borrows the table it came from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Page {
    /// Segment id the page presents.
    pub segment: u32,
    /// Wrapped rows in display order.
    pub rows: Vec<Row>,
    /// Shared-layout glyphs in logical order.
    pub glyphs: Vec<Glyph>,
}

/// One menu entry: its label is another pool id, never stored text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MenuItem {
    /// Segment id of the entry's label.
    pub label: u32,
    /// Hit rectangle the native `PtInRect` sites test.
    pub rect: Rect,
}

/// The choice menu as the hit-rectangle list the native screens test.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Menu {
    items: Vec<MenuItem>,
}

impl Menu {
    /// A menu with no entry can never be hit, so it is a caller bug rather
    /// than a state: refusing it keeps an empty menu from waiting forever.
    pub fn new(items: Vec<MenuItem>) -> Result<Self> {
        if items.is_empty() {
            bail!("a choice menu needs at least one hit rectangle (bodies 0x2b990/0x2f7a0/0x17780)");
        }
        Ok(Self { items })
    }

    /// Entries in display order.
    pub fn items(&self) -> &[MenuItem] {
        &self.items
    }

    /// The entry under a client point, with `PtInRect` semantics (`0x25bad`):
    /// left and top are inclusive, right and bottom are exclusive.
    pub fn hit(&self, x: i32, y: i32) -> Option<&MenuItem> {
        let (px, py) = (i64::from(x), i64::from(y));
        self.items.iter().find(|item| {
            let left = i64::from(item.rect.x);
            let top = i64::from(item.rect.y);
            let right = left + i64::from(item.rect.width);
            let bottom = top + i64::from(item.rect.height);
            px >= left && px < right && py >= top && py < bottom
        })
    }
}

/// The story stage: presents one line or menu at a time and waits for input.
#[derive(Debug)]
pub struct Story {
    style: Style,
    page: Option<Page>,
    menu: Option<Menu>,
}

impl Story {
    /// A stage that presents in `style`; nothing is shown until [`Story::present`]
    /// or [`Story::open_menu`] runs.
    pub fn new(style: Style) -> Self {
        Self { style, page: None, menu: None }
    }

    /// The page currently waiting for input, if any.
    pub fn page(&self) -> Option<&Page> {
        self.page.as_ref()
    }

    /// The menu currently waiting for input, if any.
    pub fn menu(&self) -> Option<&Menu> {
        self.menu.as_ref()
    }

    /// Presents one line and yields [`VmYield::WaitForInput`].
    ///
    /// The segment is resolved by id in the runtime-rebuilt table, formatted,
    /// laid out by the shared shaper at [`Style::bounds`] width, and split into
    /// the rows the shaper wrapped. A page that the display rectangle cannot
    /// hold fails visibly: silently dropping the tail of a line would hide the
    /// unported page overflow.
    pub fn present(
        &mut self,
        service: &mut dyn TextService,
        table: &TextTable,
        line: Line<'_>,
    ) -> Result<VmYield> {
        let Some(segment) = table.get(line.segment) else {
            bail!(
                "text segment {:#010x} is not in the rebuilt pool",
                line.segment
            );
        };
        let text = format_segment(segment, line.values)?;
        let characters = text.chars().count();
        let run = TextRun {
            text,
            font: self.style.font.clone(),
            size_px: self.style.size_px,
            bounds: self.style.bounds,
            color: self.style.color,
            layout_profile: SIMPLE_TEXT_LAYOUT.to_owned(),
        };
        let glyphs = service.layout(&run)?;
        if glyphs.len() != characters {
            bail!(
                "text segment {:#010x} needs {characters} glyphs but the shared layout returned {}: \
                 the {}x{} display rectangle clips the line and page overflow is unrecovered \
                 (probe §4.3)",
                line.segment,
                glyphs.len(),
                run.bounds.width,
                run.bounds.height
            );
        }
        let rows = wrap_rows(&glyphs, self.style.bounds.width)?;
        self.page = Some(Page { segment: line.segment, rows, glyphs });
        Ok(VmYield::WaitForInput)
    }

    /// Shows `menu` and waits for input, replacing any menu already shown. A
    /// presented page is left untouched: the menu is an added layer, and only
    /// [`Story::resume`] ends a wait.
    pub fn open_menu(&mut self, menu: Menu) {
        self.menu = Some(menu);
    }

    /// Ends the wait when the host reports an input edge. A stray edge consumes
    /// nothing; the return value says whether a page or menu was waiting.
    pub fn resume(&mut self, advance: bool) -> bool {
        if !advance {
            return false;
        }
        let page = self.page.take().is_some();
        let menu = self.menu.take().is_some();
        page || menu
    }
}

/// Split shared-layout glyphs into the rows the shaper wrapped.
///
/// The shaper starts a new row at the display width by moving the baseline and
/// resetting the pen, so either change marks a boundary. A multi-glyph row that
/// still exceeds the fixed width is a shaper contract violation and fails by
/// name instead of being presented wider than its window; a lone glyph wider
/// than the window cannot be broken and is kept as the shaper placed it.
fn wrap_rows(glyphs: &[Glyph], width: u32) -> Result<Vec<Row>> {
    let limit = i64::from(width) * FIXED_ONE;
    let mut rows = Vec::new();
    let mut start = 0usize;
    for index in 1..glyphs.len() {
        let previous = &glyphs[index - 1];
        let current = &glyphs[index];
        if current.y_26_6 != previous.y_26_6 || current.x_26_6 < previous.x_26_6 {
            push_row(glyphs, start, index, limit, &mut rows)?;
            start = index;
        }
    }
    push_row(glyphs, start, glyphs.len(), limit, &mut rows)?;
    Ok(rows)
}

fn push_row(
    glyphs: &[Glyph],
    start: usize,
    end: usize,
    limit: i64,
    rows: &mut Vec<Row>,
) -> Result<()> {
    if start == end {
        return Ok(());
    }
    let first = &glyphs[start];
    let last = &glyphs[end - 1];
    let advance = i64::from(last.x_26_6) + i64::from(last.advance_26_6) - i64::from(first.x_26_6);
    if end - start > 1 && advance > limit {
        bail!(
            "wrapped row {} spans {advance} 26.6 units, wider than the fixed {limit} display: \
             the shared shaper did not wrap it",
            rows.len() + 1
        );
    }
    rows.push(Row {
        glyphs: start..end,
        baseline_26_6: first.y_26_6,
        advance_26_6: i32::try_from(advance).context("row advance exceeds the i32 glyph range")?,
    });
    Ok(())
}
