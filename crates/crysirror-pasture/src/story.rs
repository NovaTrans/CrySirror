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
//! The story itself is a static record stream inside the exe `.data` (design
//! `unsupported-engines` 08.15/08.18): 24-byte records stepped on the page's own
//! grid, with the kind word at `+0x00`. A page runs from its base to the `0x16`
//! boundary; the record behind the boundary is only the next page-base
//! candidate. The implemented record kinds are: 0 a text line (`+0x14` a text
//! pointer, `+0x0c` the voice word), 1 a speaker record (`+0x10` the name
//! pointer, `0` is a measured null), 2/`0x0c`/`0x0d` a command (`+0x04` the
//! argument word, semantics unrecovered), 6–9 a choice of 2–5 options (one
//! `+0x14` label pointer per consecutive record) and `0x16` the page boundary.
//! The first scene's table sits at VA `0x488a78`; [`ScriptPage`] rebuilds one
//! page from the user's own executable bytes at run time, and
//! [`Story::open_page`] presents its first line. Nothing textual is embedded
//! here either: a rebuilt step is kind, voice, argument, a speaker pointer or a
//! pool/text-run id.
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
//! * the line advance reads `[page base + index*0x18 + 0x14]` (`0x438d9f`–
//!   `0x438ee3`) and tests the *next* record's kind for `0x16` before it
//!   increments the index (`cmp …,0x16` at RVA `0x38f6f`); the boundary calls
//!   the page scheduler RVA `0x315a0` with the script object only, so the
//!   dispatch key is the *current page base* (`[obj+0x0c]`), not the record
//!   behind the boundary. [`PageScheduler`] carries the measured first-scene
//!   rows: `0x488a78` plays se 7, stores transition 1 with the 440/510
//!   overlay and ends the scene, `0x488ad8` loads `0x488ec8` through
//!   `0x431120`, and `0x488ec8` stores transition `0x10` with the 1207/299
//!   anchor and ends the page. A base outside the row table is the named
//!   `Open` of `dialogue-sequencing` carrying the page base and the boundary
//!   record; the remaining page chain is unrecovered (S8: the owner requires
//!   the complete native behaviour, not a playable subset);
//! * per-scene dialogue sequencing beyond the implemented rows is not
//!   recovered. The text-heavy bodies `0x42c9f`, `0x10000a`, `0x1baa0`,
//!   `0xf1bd` and `0x421d5` (probe §4.3) stay the named `Open`
//!   [`open_scene`] failure, so reaching a scene reports its RVA and
//!   behaviour name instead of skipping it.
//!
//! The only presentation seam is [`TextService::layout`]: this module hands the
//! shared shaper one [`TextRun`] and never shapes or rasterises a glyph itself.
//! It is also handed no [`crysirror_core::service::HostServices`] handle, so no
//! write path exists in this module at all.

use std::{ops::Range, sync::Arc};

use anyhow::{Context, Result, bail, ensure};
use crysirror_core::{
    service::{Glyph, SIMPLE_TEXT_LAYOUT, TextService},
    state::{Color, Rect, TextRun},
    vm::VmYield,
};

use crate::text::{PeImage, TextSegment, TextTable};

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

// ---------------------------------------------------------------------------
// The `.data` script table and its page model (design 08.15)
// ---------------------------------------------------------------------------

/// RVA of the first scene (intro) script table in `.data` (VA `0x488a78`).
///
/// The controller's start arm pushes the VA at RVA `0x82b4` and the script
/// loader at RVA `0x31120` stores it as the script object's current table
/// (`[obj+0x0c]`), so the address is both the new game's entry and the first
/// page's native dispatch key.
pub const INTRO_SCENE_RVA: u32 = 0x88a78;

/// Bytes per script record: `lea ecx,[eax+eax*2]` then `[eax+ecx*8+…]`
/// (RVA `0x438d9c`/`0x438da2`) scales the line index by `3 * 8 = 24`.
pub const SCRIPT_RECORD_BYTES: usize = 0x18;

/// Record kind at `+0x00`: a text line whose `+0x14` addresses a stored text
/// run and whose `+0x0c` word is the voice id.
pub const KIND_TEXT: u32 = 0;
/// Record kind at `+0x00`: a speaker record whose `+0x10` word addresses the
/// speaker's UTF-16 name run (`0` is a measured null pointer, record
/// `0x088c88`). The record is not an abstract scene command: the measured
/// names (`0x452424`, `0x44d7ac`, `0x44d888`) are `.rdata` runs, and the
/// one-unit ones fall below the pool's two-unit admission, so the pointer is
/// read in place.
pub const KIND_SPEAKER: u32 = 1;
/// Record kinds at `+0x00` that carry a command word at `+0x04`: `2` stores it
/// to `obj+0x30` (RVA `0x1eb4b`–`0x1eb5c`; measured values
/// `1/5/6/7/0xb/-1/-11`), `0x0c` sets side state with the word unread (RVA
/// `0x1e961`–`0x1e96f`) and `0x0d` stores it to `obj+0xa8` with a call (RVA
/// `0x3761b`–`0x37686`). Every argument's meaning is unrecovered.
pub const KIND_COMMANDS: [u32; 3] = [2, 0x0c, 0x0d];
/// First choice record kind: `6`–`9` carry `2`–`5` option labels, one `+0x14`
/// pointer per consecutive record (measured run `0x0881d8`–`0x088208`: three
/// kind-7 records, one label each; kind 7 reads `+0x14`/`+0x2c`/`+0x44` from
/// RVA `0x387de`).
pub const KIND_CHOICE_FIRST: u32 = 6;
/// Last choice record kind.
pub const KIND_CHOICE_LAST: u32 = 9;
/// Record kind at `+0x00`: the page boundary (`cmp …,0x16` at RVA `0x38f6f`).
pub const KIND_PAGE_BREAK: u32 = 0x16;

/// Records one page may carry before the boundary is declared missing. The
/// reference's first page holds five; the limit keeps a corrupt stream from
/// scanning the whole image.
pub const PAGE_RECORD_LIMIT: usize = 64;

/// The silent voice sentinel at `+0x0c` (`cmp ebx,-0x65` at RVA `0x438da9`).
/// Any word `<= 0` is silent as well.
pub const VOICE_SENTINEL: i32 = -101;

/// One step of a rebuilt script page: one record of the `.data` stream, or one
/// choice group of 2–5 consecutive records.
///
/// A step keeps kind, voice, argument, speaker pointer and treated-pointer id
/// only — the page holds no text, exactly like the runs it points into. The
/// record address stays derivable from the page base and the step widths, so a
/// step the port cannot run still travels with its RVA.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PageStep {
    /// Kind 1: a speaker record. `name_va` is the `+0x10` name pointer; `0`
    /// is the measured null pointer (record `0x088c88`).
    Speaker {
        /// Speaker name pointer (a `.rdata`/`.trstr` UTF-16 run), or `0`.
        name_va: u32,
    },
    /// Kind 0: a text line. `segment` is the id rebuilt from the `+0x14`
    /// pointer (`value - image base`); `voice` is the `+0x0c` word (`<= 0`
    /// silent).
    TextLine {
        /// Text id the line draws.
        segment: u32,
        /// Voice word; `<= 0` (including [`VOICE_SENTINEL`]) plays nothing.
        voice: i32,
    },
    /// Kinds 2/`0x0c`/`0x0d`: a command. `arg` is the `+0x04` word whose
    /// meaning is unrecovered for every command kind.
    Command {
        /// Record kind that carries the command.
        kind: u32,
        /// The `+0x04` argument word.
        arg: u32,
    },
    /// Kinds 6–9: a choice of 2–5 options. Each option's label pointer is the
    /// `+0x14` word of one record of the group, so `labels.len()` is also the
    /// number of records the step consumed.
    Choice {
        /// Record kind of the group (6/7/8/9 = 2/3/4/5 options).
        kind: u32,
        /// `+0x14` label pointers, in option order.
        labels: Vec<u32>,
    },
    /// Kind `0x16`: the page boundary that ends a page.
    PageBoundary,
}

/// The line a scripted page shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScriptLine {
    /// Pool segment id of the line.
    pub segment: u32,
    /// Voice word (`<= 0` silent).
    pub voice: i32,
}

/// The records of one `.data` script page, rebuilt at run time from the user's
/// own `game.exe` bytes.
///
/// The rebuild reads 24-byte records from `base_rva` until the page boundary:
/// the admitted kinds are [`KIND_TEXT`], [`KIND_SPEAKER`], [`KIND_COMMANDS`],
/// [`KIND_CHOICE_FIRST`]–[`KIND_CHOICE_LAST`] and [`KIND_PAGE_BREAK`], every
/// text/name/label pointer must address a stored UTF-16 run, and the boundary
/// must appear within [`PAGE_RECORD_LIMIT`] records. The record behind the
/// boundary is not part of the page: it is only the next page-base candidate
/// of the stream, exactly as the native loader takes its base from the
/// scheduler (`[obj+0x0c]`), not from the boundary's successor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScriptPage {
    base_rva: u32,
    steps: Vec<PageStep>,
}

impl ScriptPage {
    /// Rebuild the page at `base_rva` from the executable's `.data` records.
    ///
    /// A record outside the image, an unknown kind, a pointer outside the
    /// readable text sections (a runtime buffer), a text run with a unit the
    /// pool repertoire rejects and a boundary that never comes all fail by
    /// name with the record RVA.
    pub fn rebuild(exe_bytes: &[u8], base_rva: u32) -> Result<Self> {
        let image = PeImage::parse(exe_bytes)?;
        let image_base = image.image_base();
        let mut steps = Vec::new();
        let mut rva = base_rva;
        let mut records = 0usize;
        loop {
            if records >= PAGE_RECORD_LIMIT {
                bail!(
                    "script page at {base_rva:#010x} has no page boundary (kind \
                     {KIND_PAGE_BREAK:#x}) within {PAGE_RECORD_LIMIT} records: the stream around \
                     {rva:#010x} is not the implemented archive's page shape"
                );
            }
            let read = |offset: u32| {
                image.read_u32(exe_bytes, rva + offset).with_context(|| {
                    format!("script record {rva:#010x} lies outside the executable image")
                })
            };
            let kind = read(0x00)?;
            let arg = read(0x04)?;
            let voice = read(0x0c)? as i32;
            let name = read(0x10)?;
            let text = read(0x14)?;
            match kind {
                KIND_TEXT => {
                    let segment = text.checked_sub(image_base).with_context(|| {
                        format!(
                            "script record {rva:#010x} text pointer {text:#010x} is below the \
                             image base {image_base:#010x}; ids are VA - image base"
                        )
                    })?;
                    check_text_run(&image, exe_bytes, text).with_context(|| {
                        format!("script record {rva:#010x} text pointer {text:#010x}")
                    })?;
                    steps.push(PageStep::TextLine { segment, voice });
                    records += 1;
                }
                KIND_SPEAKER => {
                    // A null name pointer is measured data (record 0x088c88),
                    // not a missing pointer: the record carries no name.
                    if name != 0 {
                        check_text_run(&image, exe_bytes, name).with_context(|| {
                            format!("script record {rva:#010x} speaker pointer {name:#010x}")
                        })?;
                    }
                    steps.push(PageStep::Speaker { name_va: name });
                    records += 1;
                }
                kind if KIND_COMMANDS.contains(&kind) => {
                    steps.push(PageStep::Command { kind, arg });
                    records += 1;
                }
                kind if (KIND_CHOICE_FIRST..=KIND_CHOICE_LAST).contains(&kind) => {
                    let count = usize::try_from(kind - KIND_CHOICE_FIRST + 2)
                        .context("choice option count")?;
                    let mut labels = Vec::with_capacity(count);
                    for option in 0..count {
                        let label_rva = rva + option as u32 * SCRIPT_RECORD_BYTES as u32;
                        let label = image.read_u32(exe_bytes, label_rva + 0x14).with_context(
                            || {
                                format!(
                                    "script record {label_rva:#010x} of the choice group at \
                                     {rva:#010x} lies outside the executable image"
                                )
                            },
                        )?;
                        check_text_run(&image, exe_bytes, label).with_context(|| {
                            format!(
                                "script record {label_rva:#010x} choice label pointer {label:#010x}"
                            )
                        })?;
                        labels.push(label);
                    }
                    steps.push(PageStep::Choice { kind, labels });
                    records += count;
                    rva += count as u32 * SCRIPT_RECORD_BYTES as u32;
                    continue;
                }
                KIND_PAGE_BREAK => {
                    steps.push(PageStep::PageBoundary);
                    return Ok(Self { base_rva, steps });
                }
                other => bail!(
                    "script record {rva:#010x} carries kind {other:#x}: the page rebuild admits \
                     only {KIND_TEXT} (text line), {KIND_SPEAKER} (speaker), {KIND_COMMANDS:#x?} \
                     (commands), {KIND_CHOICE_FIRST}..={KIND_CHOICE_LAST} (choices) and \
                     {KIND_PAGE_BREAK:#x} (page boundary)"
                ),
            }
            rva += SCRIPT_RECORD_BYTES as u32;
        }
    }

    /// Record address the page was rebuilt from (the scheduler key `[obj+0x0c]`).
    pub const fn base_rva(&self) -> u32 {
        self.base_rva
    }

    /// Steps in table order, from the base through the page boundary.
    pub fn steps(&self) -> &[PageStep] {
        &self.steps
    }

    /// RVA of the record that starts `step_index` (choice steps span
    /// `labels.len()` records).
    fn record_rva(&self, step_index: usize) -> u32 {
        let mut rva = self.base_rva;
        for step in &self.steps[..step_index] {
            let width = match step {
                PageStep::Choice { labels, .. } => labels.len() as u32,
                _ => 1,
            };
            rva += width * SCRIPT_RECORD_BYTES as u32;
        }
        rva
    }

    /// The page boundary record; the rebuild always ends the page at one.
    pub fn boundary_rva(&self) -> u32 {
        self.record_rva(self.steps.len() - 1)
    }

    /// Address of the record behind the boundary: the next page-base
    /// candidate, not an operand of the page scheduler.
    pub fn next_base_rva(&self) -> u32 {
        self.boundary_rva() + SCRIPT_RECORD_BYTES as u32
    }

    /// Index of the first text-line step, if the page presents one.
    pub fn first_line(&self) -> Option<usize> {
        self.steps
            .iter()
            .position(|step| matches!(step, PageStep::TextLine { .. }))
    }
}

/// The sections that carry stored text runs; the pool scan of [`crate::text`]
/// reads the same pair (`docs/native-api/pasture.md` §8).
const TEXT_SECTIONS: [&str; 2] = [".rdata", ".trstr"];

/// Read one NUL-terminated UTF-16LE run at pointer `va` and return its text.
///
/// The native code dereferences text, speaker and label words as strings with
/// no further table, so the pointer must be readable UTF-16 and nothing else:
/// a word outside `.rdata`/`.trstr` (the BSS buffer `0xc4f7150` of record
/// `0x088e38` is such a word) is a runtime pointer, not stored text, and fails
/// by name. The one-unit runs are admitted: the measured line `0x452464` and
/// name `0x452424` are single units, below the pool's two-unit admission, so
/// the presentation reads them in place instead of through the pool.
fn read_run(image: &PeImage, exe_bytes: &[u8], va: u32) -> Result<String> {
    let image_base = image.image_base();
    let rva = va.checked_sub(image_base).with_context(|| {
        format!("text pointer {va:#010x} is below the image base {image_base:#010x}")
    })?;
    for section in TEXT_SECTIONS {
        let (base, data) = image.section_data(exe_bytes, section)?;
        if rva < base {
            continue;
        }
        let offset = (rva - base) as usize;
        if offset >= data.len() {
            continue;
        }
        ensure!(
            offset % 2 == 0,
            "text pointer {va:#010x} is not two-byte aligned inside {section}"
        );
        let mut at = offset;
        let mut text = String::new();
        while at + 2 <= data.len() {
            let unit = u16::from_le_bytes([data[at], data[at + 1]]);
            if unit == 0 {
                ensure!(
                    !text.is_empty(),
                    "text pointer {va:#010x} points at an empty run inside {section}: a line, \
                     name or label carries at least one unit"
                );
                return Ok(text);
            }
            ensure!(
                crate::text::is_text_unit(unit),
                "text pointer {va:#010x} carries unit {unit:#06x}, which is outside the pool's \
                 text repertoire"
            );
            text.push(char::from_u32(u32::from(unit)).with_context(|| {
                format!("text pointer {va:#010x} carries the non-scalar unit {unit:#06x}")
            })?);
            at += 2;
        }
        bail!("text pointer {va:#010x} has no NUL terminator inside {section}");
    }
    bail!(
        "text pointer {va:#010x} lies in no readable `.rdata`/`.trstr` run: it is a runtime \
         buffer address, not stored text"
    )
}

/// Check that `va` addresses one stored UTF-16 run (see [`read_run`]).
fn check_text_run(image: &PeImage, exe_bytes: &[u8], va: u32) -> Result<()> {
    read_run(image, exe_bytes, va).map(|_| ())
}

/// Read the stored text run at pointer `va` (a `.rdata`/`.trstr` UTF-16 run).
///
/// This is the presentation-side entry for a speaker name and for a line whose
/// id is outside the rebuilt pool: the measured name `0x452424` and line
/// `0x452464` are single units below the pool's two-unit admission, and the
/// native draw body reads their pointers in place.
pub fn read_text_run(exe_bytes: &[u8], va: u32) -> Result<String> {
    let image = PeImage::parse(exe_bytes)?;
    read_run(&image, exe_bytes, va)
}

/// Read the stored text run addressed by a text id (pointer VA minus the image
/// base), for a line step whose id is not in the rebuilt pool.
pub fn read_text_by_id(exe_bytes: &[u8], segment: u32) -> Result<String> {
    let image = PeImage::parse(exe_bytes)?;
    let va = image.image_base().checked_add(segment).with_context(|| {
        format!(
            "text id {segment:#010x} overflows the image base {:#010x}",
            image.image_base()
        )
    })?;
    read_run(&image, exe_bytes, va)
}

/// One measured overlay anchor of a page-scheduler row (design 08.18 §1).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Overlay {
    /// Anchor x (`0xc4bdfe4` = 440.0, `0xc4be030` = 1207.0).
    pub x: f32,
    /// Anchor y (`0xc4bdfe8` = 510.0, `0xc4be034` = 299.0).
    pub y: f32,
    /// Scale (`0xc4bdff4`/`0xc4be03c` = 1.0).
    pub scale: f32,
}

/// The screen-control writes one page-scheduler row performs.
///
/// The transition renderer is unrecovered, so the port records these words
/// (the delivery table's deferred transition step) instead of drawing them;
/// the `se` trigger, the screen-state store and the hover store are applied by
/// the adapter.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PageEffect {
    /// `call` RVA of the row's `se` trigger: the intro row's `push 7` at
    /// `0x315ce` is the registered site `0x315e9` (`sound\se\7.wav`).
    pub se_site: Option<u32>,
    /// Transition word stored at `0xc4bdf6c` (measured `1` and `0x10`).
    pub transition: Option<u32>,
    /// Overlay anchor and scale the row stores.
    pub overlay: Option<Overlay>,
    /// Game screen-state word stored at `0xc4bdf5c` (measured `0`).
    pub screen_state: Option<u32>,
    /// Command-bar hover word stored at `0xc4bdf88` (measured `0`).
    pub bar_hover: Option<u32>,
}

/// The base of the measured effect literals: a row that writes nothing.
const NO_EFFECT: PageEffect = PageEffect {
    se_site: None,
    transition: None,
    overlay: None,
    screen_state: None,
    bar_hover: None,
};

/// What a scheduler row leaves the script-state word (`0xc4bdf58`) as.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScriptState {
    /// A page loads (`0x431120` stores 1): the page continues on the row's
    /// `next_page`.
    Page,
    /// The row ends the scene: the word stays at the scheduler's entry store 0
    /// and the session returns to the map/command bar (intro `0x488a78`).
    SceneEnd,
    /// The row writes screen-control state only: the word stays 0 and the page
    /// ends without a scene end (row `0x488ec8`).
    EffectOnly,
}

/// One page-scheduler row (`0x315a0`), keyed on the page base.
///
/// The native dispatch is 203 `cmpl $<page VA>, %edx` cases over
/// `edx = [obj+0x0c]` (RVA `0x315c6`–`0x35d09`); the rows below are the
/// measured first-scene keys. A row's effect words come from the case's own
/// instructions, and its `next_page` is the argument the case passes to the
/// loader `0x431120`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PageRow {
    /// Dispatch key: page base VA minus the image base.
    pub page_rva: u32,
    /// The screen-control writes the row performs.
    pub effect: PageEffect,
    /// The page the row loads through `0x431120`, if any.
    pub next_page: Option<u32>,
    /// What the row leaves the script-state word as.
    pub script_state: ScriptState,
}

/// The implemented scheduler rows: the measured keys of the first scene chain.
///
/// `0x488a78` is the intro page (se 7, transition 1, overlay 440/510/1.0 after
/// the effect-object clear at `0x315f5`) and ends the scene; `0x488ad8` loads
/// `0x488ec8` and then stores screen state 0 and hover 0; `0x488ec8` stores
/// transition `0x10` with the 1207/299/1.0 overlay. The chain's later bases
/// (e.g. `0x488f58`, a kind-2 record) are not scheduler rows.
pub const PAGE_ROWS: [PageRow; 3] = [
    PageRow {
        page_rva: 0x88a78,
        effect: PageEffect {
            se_site: Some(0x315e9),
            transition: Some(1),
            overlay: Some(Overlay {
                x: 440.0,
                y: 510.0,
                scale: 1.0,
            }),
            ..NO_EFFECT
        },
        next_page: None,
        script_state: ScriptState::SceneEnd,
    },
    PageRow {
        page_rva: 0x88ad8,
        effect: PageEffect {
            screen_state: Some(0),
            bar_hover: Some(0),
            ..NO_EFFECT
        },
        next_page: Some(0x88ec8),
        script_state: ScriptState::Page,
    },
    PageRow {
        page_rva: 0x88ec8,
        effect: PageEffect {
            transition: Some(0x10),
            overlay: Some(Overlay {
                x: 1207.0,
                y: 299.0,
                scale: 1.0,
            }),
            ..NO_EFFECT
        },
        next_page: None,
        script_state: ScriptState::EffectOnly,
    },
];

/// What a page-boundary dispatch does next.
///
/// The native boundary calls the scheduler with the script object only; the
/// row it reaches either loads a page for the same object (`0x431120`), ends
/// the scene, or only writes screen-control state. The port never treats the
/// record behind the boundary as the dispatch argument.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PageDispatch {
    /// The row loads `base_rva`: the page continues there.
    NextPage {
        /// The page base the row loads.
        base_rva: u32,
        /// The row's effect, recorded for the adapter.
        effect: PageEffect,
    },
    /// The row ends the scene: the session returns to the map/command bar.
    SceneEnd {
        /// The row's effect (the intro's se/overlay), recorded for the adapter.
        effect: PageEffect,
    },
    /// The row writes screen-control state only and the page ends.
    EffectOnly {
        /// The row's effect, recorded for the adapter.
        effect: PageEffect,
    },
}

/// The scripted page on screen: the rebuilt page and the step index of the
/// line shown (the native `[obj+0x3c]` line index).
#[derive(Debug)]
struct ScriptCursor {
    page: ScriptPage,
    index: usize,
}

/// The step behind the presented line, classified so the cursor borrow ends
/// before a dispatch mutates the scheduler.
enum NextStep {
    Line,
    Boundary,
    Named { rva: u32, what: String },
    Truncated,
}

/// The page scheduler (`0x315a0`) and the open page's cursor.
///
/// The scheduler holds the page base, the line index and the boundary advance
/// of the presentation walk, and dispatches through the [`PAGE_ROWS`] table.
/// The native revealed count (`0x38f07`) is not carried: the port presents
/// each line whole, so the revealed length is always the full line (README
/// known difference), and storing it would be a second truth.
#[derive(Debug)]
pub struct PageScheduler {
    cursor: Option<ScriptCursor>,
    image: Option<Arc<[u8]>>,
    pending: Option<PageEffect>,
}

impl PageScheduler {
    /// No page open, no executable bytes, no pending effect.
    pub const fn new() -> Self {
        Self {
            cursor: None,
            image: None,
            pending: None,
        }
    }

    /// Resolve the row a page boundary dispatches to.
    ///
    /// The key is the current page base (`[obj+0x0c]`). A base outside
    /// [`PAGE_ROWS`] is the named `Open` of `dialogue-sequencing` carrying the
    /// page base and the boundary record, exactly as the profile's remaining
    /// page chain stays unrecovered.
    pub fn dispatch(page_rva: u32, boundary_rva: u32) -> Result<PageDispatch> {
        let Some(row) = PAGE_ROWS.iter().find(|row| row.page_rva == page_rva) else {
            let behaviour = crate::rules::behaviour("dialogue-sequencing")
                .expect("the behaviour inventory carries the dialogue-sequencing row");
            let implemented: Vec<String> = PAGE_ROWS
                .iter()
                .map(|row| format!("{:#010x}", row.page_rva))
                .collect();
            bail!(
                "Open: behaviour `{}` at RVA {:#x} is not implemented for page base \
                 {page_rva:#010x}: the boundary record {boundary_rva:#010x} calls the page \
                 scheduler 0x315a0 with the current page base as its key ([obj+0x0c]), and the \
                 implemented rows key {implemented:?} — the remaining page chain is unrecovered",
                behaviour.name,
                behaviour.rva
            );
        };
        match row.script_state {
            ScriptState::Page => match row.next_page {
                Some(base_rva) => Ok(PageDispatch::NextPage {
                    base_rva,
                    effect: row.effect,
                }),
                None => bail!(
                    "page scheduler row {:#010x} declares a page but loads none: the row table \
                     and the loader semantics disagree",
                    row.page_rva
                ),
            },
            ScriptState::SceneEnd => Ok(PageDispatch::SceneEnd { effect: row.effect }),
            ScriptState::EffectOnly => Ok(PageDispatch::EffectOnly { effect: row.effect }),
        }
    }

    /// Present `page` rebuilt from `image` (the user's own executable bytes):
    /// the cursor starts on the page's first text line.
    ///
    /// A page without a text line has nothing to present and fails by name,
    /// and the bytes are kept so a `NextPage` dispatch reopens the loaded page
    /// from the same executable.
    pub fn open(&mut self, image: Arc<[u8]>, page: ScriptPage) -> Result<()> {
        let Some(index) = page.first_line() else {
            bail!(
                "script page at {:#010x} carries no text line: nothing to present",
                page.base_rva()
            );
        };
        self.cursor = Some(ScriptCursor { page, index });
        self.image = Some(image);
        self.pending = None;
        Ok(())
    }

    /// The scripted page on screen, if any.
    pub fn page(&self) -> Option<&ScriptPage> {
        self.cursor.as_ref().map(|cursor| &cursor.page)
    }

    /// The text line on screen.
    pub fn current_line(&self) -> Option<ScriptLine> {
        let cursor = self.cursor.as_ref()?;
        match cursor.page.steps().get(cursor.index)? {
            PageStep::TextLine { segment, voice } => Some(ScriptLine {
                segment: *segment,
                voice: *voice,
            }),
            _ => None,
        }
    }

    /// The speaker name in force at the presented line: the last speaker
    /// record at or before it (`0` is the measured null pointer and clears the
    /// name).
    pub fn current_speaker(&self) -> Option<u32> {
        let cursor = self.cursor.as_ref()?;
        let step = cursor.page.steps()[..=cursor.index]
            .iter()
            .rev()
            .find(|step| matches!(step, PageStep::Speaker { .. }))?;
        match step {
            PageStep::Speaker { name_va } if *name_va != 0 => Some(*name_va),
            _ => None,
        }
    }

    /// Take the effect the last boundary dispatch recorded, if the adapter has
    /// not consumed it yet.
    pub fn take_effect(&mut self) -> Option<PageEffect> {
        self.pending.take()
    }

    /// Advances one line on a host confirmation edge.
    ///
    /// Returns the new line, or `None` when no scripted page is open or the
    /// boundary ended it. The native body inspects the *next* record first and
    /// only then increments the line index (`cmp …,0x16` at RVA `0x38f6f`);
    /// crossing the page boundary dispatches the scheduler on the current page
    /// base: a loaded page is rebuilt from the same executable and presents its
    /// first line, a scene end or an effect-only row clears the page and
    /// records the row's effect. A failed advance leaves the current line
    /// untouched.
    pub fn advance(&mut self) -> Result<Option<ScriptLine>> {
        let Some(cursor) = self.cursor.as_ref() else {
            return Ok(None);
        };
        let base_rva = cursor.page.base_rva();
        let index = cursor.index;
        let boundary_rva = cursor.page.boundary_rva();
        let next = match cursor.page.steps().get(index + 1) {
            Some(PageStep::TextLine { .. }) => NextStep::Line,
            Some(PageStep::PageBoundary) => NextStep::Boundary,
            Some(step) => NextStep::Named {
                rva: cursor.page.record_rva(index + 1),
                what: describe_step(step),
            },
            None => NextStep::Truncated,
        };
        match next {
            NextStep::Line => {
                let cursor = self
                    .cursor
                    .as_mut()
                    .expect("the cursor was checked before the step was classified");
                cursor.index = index + 1;
                Ok(self.current_line())
            }
            NextStep::Boundary => match Self::dispatch(base_rva, boundary_rva)? {
                PageDispatch::NextPage {
                    base_rva: loaded,
                    effect,
                } => {
                    let image = self.image.clone().with_context(|| {
                        format!(
                            "the page scheduler at {base_rva:#010x} has no executable bytes: a \
                             page opens from the user's game.exe .data"
                        )
                    })?;
                    let page = ScriptPage::rebuild(&image, loaded).with_context(|| {
                        format!("reopen the page the scheduler row loaded at {loaded:#010x}")
                    })?;
                    let Some(first) = page.first_line() else {
                        bail!(
                            "script page at {loaded:#010x} (loaded by the scheduler row of \
                             {base_rva:#010x}) carries no text line: nothing to present"
                        );
                    };
                    self.cursor = Some(ScriptCursor {
                        page,
                        index: first,
                    });
                    self.pending = Some(effect);
                    Ok(self.current_line())
                }
                PageDispatch::SceneEnd { effect } | PageDispatch::EffectOnly { effect } => {
                    self.cursor = None;
                    self.pending = Some(effect);
                    Ok(None)
                }
            },
            NextStep::Named { rva, what } => bail!(
                "Open: script record {rva:#010x} after the presented line is {what}, whose \
                 consumer body is the named `dialogue-sequencing` work; the line advance 0x38f6f \
                 does not skip it"
            ),
            NextStep::Truncated => bail!(
                "script page at {base_rva:#010x} ends without a page boundary: the rebuild \
                 guarantees one before a page is opened"
            ),
        }
    }
}

/// The named-`Open` description of a step the line advance cannot consume.
fn describe_step(step: &PageStep) -> String {
    match step {
        PageStep::Speaker { .. } => "a speaker record".to_owned(),
        PageStep::Command { kind, arg } => {
            format!("a kind {kind:#x} command record (argument {arg:#x})")
        }
        PageStep::Choice { kind, labels } => format!(
            "a kind {kind:#x} choice record with {} options",
            labels.len()
        ),
        PageStep::TextLine { .. } | PageStep::PageBoundary => {
            unreachable!("line and boundary steps are not named failures")
        }
    }
}

/// The story stage: presents one line or menu at a time and waits for input.
#[derive(Debug)]
pub struct Story {
    style: Style,
    page: Option<Page>,
    menu: Option<Menu>,
    scheduler: PageScheduler,
}

impl Story {
    /// A stage that presents in `style`; nothing is shown until [`Story::present`]
    /// or [`Story::open_menu`] runs.
    pub fn new(style: Style) -> Self {
        Self {
            style,
            page: None,
            menu: None,
            scheduler: PageScheduler::new(),
        }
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

    /// Presents the first text line of `page` rebuilt from `image`, the
    /// scripted page the new-game start loads (`0x488a78`), and keeps the page
    /// for [`Story::advance_line`].
    ///
    /// The whole line is presented at once; the native typewriter (one
    /// revealed unit per tick at RVA `0x38f07`) is a recorded known difference
    /// of the port (README). The executable bytes are kept so a scheduler
    /// dispatch that loads the next page reopens it from the same file.
    pub fn open_page(&mut self, image: Arc<[u8]>, page: ScriptPage) -> Result<()> {
        self.scheduler.open(image, page)
    }

    /// The scripted page on screen, if any.
    pub fn script(&self) -> Option<&ScriptPage> {
        self.scheduler.page()
    }

    /// The text line on screen.
    pub fn current_line(&self) -> Option<ScriptLine> {
        self.scheduler.current_line()
    }

    /// The speaker name in force at the presented line (a stored UTF-16 run
    /// pointer), if any.
    pub fn current_speaker(&self) -> Option<u32> {
        self.scheduler.current_speaker()
    }

    /// Take the effect the last page-boundary dispatch recorded, if the
    /// adapter has not consumed it yet.
    pub fn take_effect(&mut self) -> Option<PageEffect> {
        self.scheduler.take_effect()
    }

    /// Advances one line on a host input edge.
    ///
    /// Returns the new line, or `None` when no scripted page is open or the
    /// boundary ended it. Crossing the page boundary runs the page scheduler
    /// on the current page base ([`PageScheduler::advance`]).
    pub fn advance_line(&mut self) -> Result<Option<ScriptLine>> {
        self.scheduler.advance()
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
