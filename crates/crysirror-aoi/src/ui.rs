//! The title menu's two native structures: the ground record table and the
//! `_MTaskAgsexButton` panel.
//!
//! Evidence is the 03.11 design gate (`openspec` leaf 03-aoi-adapter, §3):
//!
//! * the ground work block at `ground + 0x33a0` holds 500 rows of `0x1e8`
//!   bytes; `+0x1c8` is the name `_AoiStrcmp` compares, `+0x1d9`..`+0x1db` are
//!   three bytes clamped by `_AoiMathLimit` to `0..6`/`0..3`/`0..4`. `0x70`
//!   creates a row, `0x71` counts by name, `0x77` reads the three attributes;
//! * the `_MTaskAgsexButtonInit` panel holds `0x34`-byte entries; `EntrySp`
//!   adds a sprite entry, `DataDefault` gives an unbound slot its default
//!   data, and the poll segment dispatches the entry's bound action.
//!
//! Only the fields this leaf consumes are kept. Nothing here renders or mixes:
//! the caller submits the shared `Command::PutVisual`/`PlayAudio` family, and
//! the sprite extents come from the shared decoder's `ImageSurface`.
//!
//! Two values stay native facts without an adapter meaning:
//!
//! * which entry event plays which of the two `_MTaskAgsexButtonInit` sounds
//!   (`se003.wav`, `se004a.wav`) is not established — no sound is submitted;
//! * the panel's hit geometry lives behind a vtable (`design gate §7`) — the
//!   adapter tests the decoded extent stacked in entry order and publishes
//!   that as a model, never as the native rectangle.

use anyhow::{Context, Result, bail, ensure};
use crysirror_core::state::Rect;

/// Rows in the native ground record table (`ground + 0x33a0`, `0x1e8` each).
pub const RECORD_SLOTS: usize = 500;
/// `0x4010de`: the ground history table at `+0x2fe4` holds 500 line offsets
/// (`rep stosd` of `-1` on the first append); the character area starts at
/// `+4` and the write cursor `+0x2fe0` wraps at `0x2fda` bytes. All offsets
/// are relative to `ground+0x3f5ec`, the base both the appender and
/// `0x401217` receive, not `ground`.
pub const LOG_LINES: usize = 500;
/// `0x401000`: markup text is cut into `0x30`-byte lines before the append.
/// The adapter counts characters instead of GBK bytes (model; the native
/// cut is a byte count).
pub const LOG_LINE_CHARS: usize = 0x30;
/// `_MTaskAgsexButtonEntrySp` call sites in `0x409f11`: `tit_a01`..`a05` plus
/// the seven `_AgsDebugIs()` entries. The panel materialises all of them with
/// `DataDefault`, so a slot the retail build does not fill stays a default row.
pub const PANEL_SLOTS: usize = 12;
/// `_AoiMathLimit` bounds of the three record attributes (`+0x1d9`..`+0x1db`).
pub const ATTRIBUTE_LIMITS: [(u8, u8); 3] = [(0, 6), (0, 3), (0, 4)];

/// One `0x1e8`-byte ground record, keeping the fields `0x70`/`0x71`/`0x77` use.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Record {
    /// `+0x1c8`, compared with `_AoiStrcmp` (exact, byte-for-byte).
    pub name: String,
    /// `+0x1d9`/`+0x1da`/`+0x1db`, each clamped by `_AoiMathLimit` on write.
    pub attributes: [u8; 3],
}

/// The ground work block: the 500-row record table and the scalars the
/// `GameStart` task writes into it.
///
/// The block is the session's, not the title task's: `0x422d0e` frame 1
/// clears it at `ground+0x33a0` on a new game, the title assembly reads
/// `+0x19e`/`+0x1a1`/`+0x58`, and `0x70`/`0x71`/`0x77` act on the table. The
/// `Title` task borrows it while it runs; `vm::Machine` owns it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ground {
    /// `ground + 0x19e`: zero creates the second title button (`0x409f11`)
    /// and the two Office save/load keys (`0x41f330`).
    second_button: u8,
    /// `ground + 0x1a1`: non-zero creates the fifth title button.
    omake_button: u8,
    /// `ground + 0x58`: the scenery pair 0/1/2, derived from `+0x1ce`/`+0x1cf`.
    scenery: u8,
    /// `ground + 0x34`: the `GameSave` page (`0x4227c6` stores a tab index,
    /// `0x421f23` reloads it). Outside the `0x44450` save range like
    /// `+0x19e`, so a load keeps the live session's page.
    save_page: u32,
    /// `ground + 0x4704c`: `0x422d0e` frame 1 stores `0x0a` on a new game.
    /// No consumer is decoded in this leaf; the value is carried as written.
    at_4704c: i32,
    /// `ground + 0x47298`: the same frame stores `2`.
    at_47298: i32,
    /// `ground + 0x475fc`: the same frame stores `1`.
    at_475fc: i32,
    /// `ground + 0x47601`: the `work+0x4c` hotspot gate (`0x41fd99`). Its
    /// writer is not decoded; the byte is carried as read.
    at_47601: u8,
    /// `ground + 0x47602`: cleared by the `0x41f8ba` tail; `GameStart(0)`
    /// frame 1 stores `1` (`0x422d0e`) and `0x41f74d` reads it.
    at_47602: u8,
    /// `ground + 0x47606 + i` (i < 9): whether the `0x41f8ba` tail shows
    /// `ofc_b{i}` at `(0xe, 0xf + i*0x31)`. The writer is not decoded; a
    /// loaded save carries the bytes.
    bar_visible: [u8; 9],
    /// `ground + 0x3f588`: the 100-byte status message `0x81` copies
    /// (`0x423a1c` `_AoiStrncpy(..., 0x64)`).
    status: String,
    /// `ground+0x3f5ec` (`+4`..): the message history `0x4010de` appends (the
    /// `0x401000` cutter strips `<`/`>` markup and splits at `0x30` units).
    /// The appender and `0x401217` both receive `ground+0x3f5ec` as the base
    /// (`0x408976`/`0x407fe2`), not `ground`; that base sits inside the
    /// `0x44450` save image, so the history is a save field: `0x4228ec`
    /// writes it, `0x4228af` restores the save-time history and `0x422db0`
    /// clears it with the rest of the block on a new game.
    log: Vec<String>,
    records: Vec<Record>,
}

impl Default for Ground {
    fn default() -> Self {
        // The four source bytes are save fields whose writer is not located
        // (design gate §7: carried as read, never rewritten). A boot that
        // imports no save starts them zeroed: `0x19e` creates the second
        // button, `0x1a1` suppresses the fifth, `0x58` selects scenery pair 0.
        Self {
            second_button: 0,
            omake_button: 0,
            scenery: 0,
            save_page: 0,
            at_4704c: 0,
            at_47298: 0,
            at_475fc: 0,
            at_47601: 0,
            at_47602: 0,
            bar_visible: [0; 9],
            status: String::new(),
            log: Vec::new(),
            records: Vec::new(),
        }
    }
}

impl Ground {
    /// `0x422d0e` frame 1 (`arg == -1`): `0x422db0` clears the `0x11114`
    /// dwords from `ground+0x33a0` — the 500-row record table and the state
    /// behind it, which covers `+0x4704c`..`+0x4760e` and the history struct
    /// at `+0x3f5ec` — then stores `0x0a`/`2`/`1` at the three scalars.
    pub fn reset_for_new_game(&mut self) {
        self.records.clear();
        self.status.clear();
        self.log.clear();
        self.at_47601 = 0;
        self.at_47602 = 0;
        self.bar_visible = [0; 9];
        self.at_4704c = 0x0a;
        self.at_47298 = 2;
        self.at_475fc = 1;
    }

    /// `0x401000` + `0x4010de`: append one markup text to the session history.
    ///
    /// The cutter (1) strips `<`..`>` spans (`0x401041`–`0x401091` keeps a
    /// depth counter, copying only depth-0 bytes) and (2) cuts the remaining
    /// text every `0x30` units (`0x401091`) — the native cut counts bytes and
    /// has no newline split; (3) `0x4010de` appends each piece through the
    /// line table. The adapter keeps the same cut in characters, drops the
    /// oldest line when the 500-line table is full (the native cursor wraps
    /// and invalidates the overwritten entries) and additionally splits at
    /// `\n` so a speaker marker stays its own row (adapter model).
    pub fn append_log(&mut self, text: &str) -> usize {
        let mut flat = String::with_capacity(text.len());
        let mut depth = 0i32;
        for ch in text.chars() {
            match ch {
                '<' => depth += 1,
                '>' => depth = (depth - 1).max(0),
                _ if depth == 0 => flat.push(ch),
                _ => {}
            }
        }
        let mut appended = 0;
        for segment in flat.split('\n') {
            let mut rest = segment;
            while !rest.is_empty() {
                let mut end = rest.len().min(LOG_LINE_CHARS);
                while !rest.is_char_boundary(end) {
                    end -= 1;
                }
                if end == 0 {
                    break;
                }
                self.log.push(rest[..end].to_string());
                rest = &rest[end..];
                appended += 1;
            }
        }
        while self.log.len() > LOG_LINES {
            self.log.remove(0);
        }
        appended
    }

    /// The `MessageWnd` builder (`0x408859`): the speaker line first
    /// (`@` + name, the `0x40179f` name marker), then each `0x30` line, then
    /// the one-space spacer `0x446810` (`0x408c3c`). The option labels
    /// (`work+0xc`) are not appended — they are window rows, not history.
    pub fn append_message_log(&mut self, speaker: Option<&str>, lines: &[String]) {
        if let Some(speaker) = speaker {
            self.append_log(&format!("@{speaker}"));
        }
        for line in lines {
            self.append_log(line);
        }
        if !lines.is_empty() {
            self.append_log(" ");
        }
    }

    /// The session history lines `LogWnd` pages through (`ground+0x2fe4`).
    pub fn log(&self) -> &[String] {
        &self.log
    }

    /// Rebuild a snapshot's history; the caller bounds the line count.
    pub(crate) fn set_log(&mut self, log: Vec<String>) {
        self.log = log;
        while self.log.len() > LOG_LINES {
            self.log.remove(0);
        }
    }

    /// `ground + 0x3f588`: the 100-byte status message `0x81` copies.
    pub fn status(&self) -> &str {
        &self.status
    }

    /// `0x423a1c`: `_AoiStrncpy(ground+0x3f588, ptr, 0x64)` — at most 100
    /// bytes. The copy stops on a character boundary so a multibyte GBK
    /// character is never split in the adapter's UTF-8 view.
    pub fn set_status(&mut self, text: &str) {
        const LIMIT: usize = 0x64;
        let mut end = text.len().min(LIMIT);
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        self.status.clear();
        self.status.push_str(&text[..end]);
    }

    /// `ground + 0x4704c`, as `0x422d0e` frame 1 leaves it.
    pub fn at_4704c(&self) -> i32 {
        self.at_4704c
    }

    /// `ground + 0x47298`, as `0x422d0e` frame 1 leaves it.
    pub fn at_47298(&self) -> i32 {
        self.at_47298
    }

    /// `ground + 0x475fc`, as `0x422d0e` frame 1 leaves it.
    pub fn at_475fc(&self) -> i32 {
        self.at_475fc
    }
}

impl Ground {
    /// `ground+0x19e == 0`: the second title button is created.
    pub fn second_button_enabled(&self) -> bool {
        self.second_button == 0
    }

    /// `ground+0x1a1 != 0`: the fifth (omake) title button is created.
    pub fn omake_button_enabled(&self) -> bool {
        self.omake_button != 0
    }

    /// `ground+0x58`: 0/1/2, the `tit_b` pair the background and assembly
    /// segments draw.
    pub fn scenery(&self) -> u8 {
        self.scenery % 3
    }

    /// `ground+0x34`: the `GameSave` page a tab hit stored (`0x4227c6`).
    pub fn save_page(&self) -> u32 {
        self.save_page
    }

    /// `0x4227c6`: a `sav_%c01..c10` tab hit stores its index in
    /// `ground+0x34`; the window refresh `0x421f23` reads it back.
    pub fn set_save_page(&mut self, page: u32) {
        self.save_page = page;
    }

    pub fn records(&self) -> &[Record] {
        &self.records
    }

    /// The raw work-block bytes this model keeps (`+0x19e`, `+0x1a1`, `+0x58`).
    pub(crate) fn state(&self) -> [u8; 3] {
        [self.second_button, self.omake_button, self.scenery]
    }

    /// The three `0x422d0e` scalars, in address order (`+0x4704c`,
    /// `+0x47298`, `+0x475fc`).
    pub(crate) fn scalars(&self) -> [i32; 3] {
        [self.at_4704c, self.at_47298, self.at_475fc]
    }

    /// The Office bytes this model keeps (`+0x47601`, `+0x47602`,
    /// `+0x47606..+0x4760e`), in address order.
    pub(crate) fn office_bytes(&self) -> [u8; 11] {
        let mut out = [0u8; 11];
        out[0] = self.at_47601;
        out[1] = self.at_47602;
        out[2..].copy_from_slice(&self.bar_visible);
        out
    }

    /// Rebuild a snapshot's ground block; the caller bounds the record count.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn from_parts(
        state: [u8; 3],
        save_page: u32,
        scalars: [i32; 3],
        office: [u8; 11],
        status: String,
        log: Vec<String>,
        records: Vec<Record>,
    ) -> Self {
        let mut bar_visible = [0u8; 9];
        bar_visible.copy_from_slice(&office[2..]);
        Self {
            second_button: state[0],
            omake_button: state[1],
            scenery: state[2],
            save_page,
            at_4704c: scalars[0],
            at_47298: scalars[1],
            at_475fc: scalars[2],
            at_47601: office[0],
            at_47602: office[1],
            bar_visible,
            status,
            log,
            records,
        }
    }

    /// `0x70`: create one row, clamping the three attributes as
    /// `_AoiMathLimit` does.
    pub fn insert(
        &mut self,
        name: String,
        raw: [i32; 3],
        opcode: u8,
        unit: u32,
        pc: usize,
    ) -> Result<usize> {
        ensure!(
            self.records.len() < RECORD_SLOTS,
            "opcode {opcode:#04x} at unit {unit} (pc {pc:#06x}) creates ground record `{name}`; \
             the table holds {RECORD_SLOTS} rows and none is free"
        );
        let mut attributes = [0u8; 3];
        for (index, (slot, value)) in attributes.iter_mut().zip(raw).enumerate() {
            let (low, high) = ATTRIBUTE_LIMITS[index];
            *slot = value.clamp(i32::from(low), i32::from(high)) as u8;
        }
        self.records.push(Record { name, attributes });
        Ok(self.records.len() - 1)
    }

    /// `0x71`: rows whose name equals `name` (`_AoiStrcmp`).
    pub fn count(&self, name: &str) -> usize {
        self.records.iter().filter(|row| row.name == name).count()
    }

    /// `0x77`: the three attributes of the first row named `name`.
    pub fn attributes(&self, name: &str) -> Option<[u8; 3]> {
        self.records
            .iter()
            .find(|row| row.name == name)
            .map(|row| row.attributes)
    }

    /// `ground + 0x47606 + i`: the `0x41f8ba` tail shows `ofc_b{i}` when the
    /// byte is non-zero. A loaded save may carry the bytes; a session that
    /// writes none reads them zeroed.
    pub fn bar_visible(&self, i: usize) -> bool {
        self.bar_visible.get(i).copied().unwrap_or(0) != 0
    }

    /// `ground + 0x47601`: the `0x41fd99` hotspot gate, carried as read.
    pub fn at_47601(&self) -> u8 {
        self.at_47601
    }

    /// `ground + 0x47602`: cleared by the `0x41f8ba` tail, stored as `1` by
    /// `GameStart(0)` frame 1.
    pub fn at_47602(&self) -> u8 {
        self.at_47602
    }

    /// The `0x41f8ba` tail: clears `ground+0x47602`.
    pub fn clear_47602(&mut self) {
        self.at_47602 = 0;
    }

    /// `0x422d0e` frame 1 with `arg == 0` (a load): the block was copied back
    /// by `0x4228af` first; this frame only stores `+0x475fc = 1` and
    /// `+0x47602 = 1` before `0x422d62` allocates the `Office` task.
    pub fn game_start_loaded(&mut self) {
        self.at_475fc = 1;
        self.at_47602 = 1;
    }
}

/// One 0x1e8-byte row's name field (`+0x1c8`..`+0x1d8`, NUL-padded).
const ROW_NAME_AT: usize = 0x1c8;
/// The row's name field is 17 bytes: `+0x1d9` holds the first attribute.
const ROW_NAME_LEN: usize = 0x11;
/// The three `_AoiMathLimit` attribute bytes (`+0x1d9`..`+0x1db`).
const ROW_ATTRIBUTES_AT: usize = 0x1d9;
/// `ground+0x3f588` as an offset from `ground+0x33a0`.
const STATUS_OFFSET: usize = 0x3f588 - 0x33a0;
/// `0x423a1c` copies at most `0x64` bytes into the status field.
const STATUS_LEN: usize = 0x64;

/// Offsets of the scalars and Office bytes inside the `0x44450`-byte block
/// (`ground+0x33a0` is block offset 0).
const AT_4704C: usize = 0x4704c - 0x33a0;
const AT_47298: usize = 0x47298 - 0x33a0;
const AT_475FC: usize = 0x475fc - 0x33a0;
const AT_47601: usize = 0x47601 - 0x33a0;

/// `ground+0x3f5ec`, the base the history appender (`0x4010de`, called from
/// `0x408976` with `ground+0x3f5ec`) and `0x401217` both use. Relative to it:
/// `+0` is the initialised marker (`-1` on the first append, `0` before),
/// `+4` the NUL-terminated character area, `+0x2fe0` the write cursor (wraps
/// when `cursor + len + 1 >= 0x2fda`) and `+0x2fe4` the 500 line offsets
/// (`-1` when unused). The whole struct lies inside the `0x44450` image
/// copied by `0x4228af`/`0x422db0`, so a save carries the history.
const LOG_OFFSET: usize = 0x3f5ec - 0x33a0;
const LOG_CURSOR: usize = 0x2fe0;
const LOG_TABLE: usize = 0x2fe4;
const LOG_AREA: usize = 4;
/// `0x401125`: a write that would reach `0x2fda` wraps the cursor to 0 and
/// invalidates the offsets it overwrites; the adapter keeps the newest lines
/// that fit this area.
const LOG_AREA_END: usize = 0x2fda;

impl Ground {
    /// The `0x44450`-byte block image `0x408d60` writes and `0x408f3f` reads:
    /// the fields this model keeps at their native offsets, every other byte
    /// zero. Besides the record table and the status message, the block
    /// carries `+0x4704c`/`+0x47298`/`+0x475fc`/`+0x47601`/`+0x47602`/
    /// `+0x47606` and the history struct at `+0x3f5ec` (see [`LOG_OFFSET`]).
    pub fn to_block(&self) -> Result<Vec<u8>> {
        use crate::save::GROUND_BLOCK_LEN;
        ensure!(
            self.records.len() <= RECORD_SLOTS,
            "the ground table holds {} rows; {RECORD_SLOTS} are saved",
            self.records.len()
        );
        let mut block = vec![0u8; GROUND_BLOCK_LEN];
        for (index, record) in self.records.iter().enumerate() {
            let (name, _, errors) = encoding_rs::GBK.encode(&record.name);
            ensure!(
                !errors,
                "ground record `{}` does not encode as GBK",
                record.name
            );
            ensure!(
                name.len() < ROW_NAME_LEN,
                "ground record `{}` is {} GBK bytes; the +0x1c8 name field holds {}",
                record.name,
                name.len(),
                ROW_NAME_LEN - 1
            );
            let row = index * 0x1e8;
            block[row + ROW_NAME_AT..row + ROW_NAME_AT + name.len()].copy_from_slice(&name);
            block[row + ROW_ATTRIBUTES_AT..row + ROW_ATTRIBUTES_AT + 3]
                .copy_from_slice(&record.attributes);
        }
        let (status, _, errors) = encoding_rs::GBK.encode(&self.status);
        ensure!(!errors, "the ground status does not encode as GBK");
        ensure!(
            status.len() <= STATUS_LEN,
            "the ground status is {} bytes; 0x423a1c copies {STATUS_LEN}",
            status.len()
        );
        block[STATUS_OFFSET..STATUS_OFFSET + status.len()].copy_from_slice(&status);
        block[AT_4704C..AT_4704C + 4].copy_from_slice(&self.at_4704c.to_le_bytes());
        block[AT_47298..AT_47298 + 4].copy_from_slice(&self.at_47298.to_le_bytes());
        block[AT_475FC..AT_475FC + 4].copy_from_slice(&self.at_475fc.to_le_bytes());
        block[AT_47601..AT_47601 + 11].copy_from_slice(&self.office_bytes());
        self.write_log(&mut block)?;
        Ok(block)
    }

    /// `0x4010de`'s storage in the block: the oldest line first at ascending
    /// character offsets, the table slot `500 - count + i` per line (the
    /// native shift loop leaves the newest line in slot 499) and the cursor
    /// after the last NUL. An empty log writes nothing: the native table is
    /// only initialised to `-1` on the first append (`0x4010e6`).
    fn write_log(&self, block: &mut [u8]) -> Result<()> {
        if self.log.is_empty() {
            return Ok(());
        }
        block[LOG_OFFSET..LOG_OFFSET + 4].copy_from_slice(&(-1i32).to_le_bytes());
        for index in 0..LOG_LINES {
            let at = LOG_OFFSET + LOG_TABLE + index * 4;
            block[at..at + 4].copy_from_slice(&(-1i32).to_le_bytes());
        }
        // Newest lines that fit the 0x2fda-byte area, then laid out oldest
        // first. A native wrap drops every row whose offset the reset cursor
        // overwrites; the surviving set is the newest rows that fit, modulo a
        // row straddling the wrap byte.
        let mut encoded: Vec<Vec<u8>> = Vec::new();
        let mut used = 0usize;
        for line in self.log.iter().rev() {
            let (bytes, _, errors) = encoding_rs::GBK.encode(line);
            ensure!(!errors, "the history line `{line}` does not encode as GBK");
            ensure!(
                bytes.len() + 1 < LOG_AREA_END,
                "the history line is {} GBK bytes; the +4 area wraps at {LOG_AREA_END:#x}",
                bytes.len()
            );
            if used + bytes.len() + 1 >= LOG_AREA_END {
                break;
            }
            used += bytes.len() + 1;
            encoded.push(bytes.into_owned());
        }
        encoded.reverse();
        ensure!(
            encoded.len() <= LOG_LINES,
            "the history holds {} lines; the +0x2fe4 table holds {LOG_LINES}",
            encoded.len()
        );
        let first = LOG_LINES - encoded.len();
        let mut cursor = 0usize;
        for (index, line) in encoded.iter().enumerate() {
            let at = LOG_OFFSET + LOG_AREA + cursor;
            block[at..at + line.len()].copy_from_slice(line);
            let slot = LOG_OFFSET + LOG_TABLE + (first + index) * 4;
            block[slot..slot + 4].copy_from_slice(&(cursor as u32).to_le_bytes());
            cursor += line.len() + 1;
        }
        block[LOG_OFFSET + LOG_CURSOR..LOG_OFFSET + LOG_CURSOR + 4]
            .copy_from_slice(&(cursor as u32).to_le_bytes());
        Ok(())
    }

    /// Read the modelled fields back from a `0x44450`-byte block image.
    ///
    /// The record table's occupied rows are the leading rows carrying a
    /// non-empty name; the native occupied byte is not decoded, so a save
    /// written by this adapter (leading rows, then zero padding) reads back
    /// exactly. `+0x19e`/`+0x1a1`/`+0x58` are outside the copied range and
    /// keep the live session's bytes. The history struct is inside the range,
    /// so the load restores the save-time lines (`0x4228af`).
    pub fn from_block(block: &[u8]) -> Result<Self> {
        use crate::save::GROUND_BLOCK_LEN;
        ensure!(
            block.len() == GROUND_BLOCK_LEN,
            "a save slot block is 0x44450 bytes, not {}",
            block.len()
        );
        let mut records = Vec::new();
        for index in 0..RECORD_SLOTS {
            let row = index * 0x1e8;
            let field = &block[row + ROW_NAME_AT..row + ROW_NAME_AT + ROW_NAME_LEN];
            let end = field
                .iter()
                .position(|byte| *byte == 0)
                .unwrap_or(field.len());
            if end == 0 {
                break;
            }
            let name = encoding_rs::GBK.decode(&field[..end]).0.into_owned();
            let mut attributes = [0u8; 3];
            attributes.copy_from_slice(
                &block[row + ROW_ATTRIBUTES_AT..row + ROW_ATTRIBUTES_AT + 3],
            );
            records.push(Record { name, attributes });
        }
        let field = &block[STATUS_OFFSET..STATUS_OFFSET + STATUS_LEN];
        let end = field
            .iter()
            .position(|byte| *byte == 0)
            .unwrap_or(field.len());
        let status = encoding_rs::GBK.decode(&field[..end]).0.into_owned();
        let scalar = |at: usize| {
            i32::from_le_bytes([block[at], block[at + 1], block[at + 2], block[at + 3]])
        };
        let mut office = [0u8; 11];
        office.copy_from_slice(&block[AT_47601..AT_47601 + 11]);
        let log = Self::read_log(block)?;
        let mut ground = Self::default();
        ground.records = records;
        ground.status = status;
        ground.log = log;
        ground.at_4704c = scalar(AT_4704C);
        ground.at_47298 = scalar(AT_47298);
        ground.at_475fc = scalar(AT_475FC);
        ground.at_47601 = office[0];
        ground.at_47602 = office[1];
        ground.bar_visible.copy_from_slice(&office[2..]);
        Ok(ground)
    }

    /// `0x4010de`'s storage read back: table offset order is history order
    /// (oldest first), `-1` means unused, and each offset addresses a
    /// NUL-terminated GBK line in the `+4`..`+0x2fda` area. A block whose
    /// marker is not `-1` never appended a line.
    fn read_log(block: &[u8]) -> Result<Vec<String>> {
        let marker = i32::from_le_bytes(
            block[LOG_OFFSET..LOG_OFFSET + 4]
                .try_into()
                .expect("four marker bytes"),
        );
        if marker != -1 {
            return Ok(Vec::new());
        }
        let mut log = Vec::new();
        for index in 0..LOG_LINES {
            let at = LOG_OFFSET + LOG_TABLE + index * 4;
            let offset = i32::from_le_bytes(block[at..at + 4].try_into().expect("four offset bytes"));
            if offset == -1 {
                continue;
            }
            ensure!(
                (0..LOG_AREA_END as i32).contains(&offset),
                "0x4228af: history line {index} offsets {offset}; the +4 area ends at {LOG_AREA_END:#x}"
            );
            let start = LOG_OFFSET + LOG_AREA + offset as usize;
            let limit = LOG_OFFSET + LOG_AREA + LOG_AREA_END;
            let end = block[start..limit]
                .iter()
                .position(|byte| *byte == 0)
                .with_context(|| {
                    format!("0x4228af: history line {index} at +{offset:#x} has no NUL terminator")
                })?;
            let (text, _, errors) = encoding_rs::GBK.decode(&block[start..start + end]);
            ensure!(
                !errors,
                "0x4228af: history line {index} at +{offset:#x} is not GBK text"
            );
            log.push(text.into_owned());
        }
        Ok(log)
    }
}

/// The action the poll segment (`0x40a1a9`) dispatches for a hit entry.
///
/// The five slots are `task + 0x04` .. `task + 0x14` in the design gate's
/// frozen table; the entry bound to a slot carries the native function the
/// slot calls.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuAction {
    /// `+0x04` → `0x422ce0(-1)`: the `GameStart` task.
    GameStart,
    /// `+0x08` → `0x421b10(0)`: the save/load window.
    GameSave,
    /// `+0x0c` → `0x424013(0)`: the system window.
    SystemWnd,
    /// `+0x10` → `_AgsexSystemEnd`: end the session.
    SystemEnd,
    /// `+0x14` → `0x432cab`: the omake menu.
    OmkMain,
}

impl MenuAction {
    /// The `task + N` slot the poll segment reads, in native order.
    pub fn slot(self) -> u32 {
        match self {
            Self::GameStart => 0x04,
            Self::GameSave => 0x08,
            Self::SystemWnd => 0x0c,
            Self::SystemEnd => 0x10,
            Self::OmkMain => 0x14,
        }
    }

    /// Native function the slot calls (design gate §1, poll segment).
    pub fn native(self) -> &'static str {
        match self {
            Self::GameStart => "GameStart 0x422ce0",
            Self::GameSave => "GameSave 0x421b10",
            Self::SystemWnd => "SystemWnd 0x424013",
            Self::SystemEnd => "_AgsexSystemEnd",
            Self::OmkMain => "OmkMain 0x432cab",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::GameStart => "GameStart",
            Self::GameSave => "GameSave",
            Self::SystemWnd => "SystemWnd",
            Self::SystemEnd => "SystemEnd",
            Self::OmkMain => "OmkMain",
        }
    }

    /// Snapshot code (1..=5); 0 means "no action".
    pub fn code(self) -> u8 {
        match self {
            Self::GameStart => 1,
            Self::GameSave => 2,
            Self::SystemWnd => 3,
            Self::SystemEnd => 4,
            Self::OmkMain => 5,
        }
    }

    pub fn from_code(code: u8) -> Option<Self> {
        match code {
            1 => Some(Self::GameStart),
            2 => Some(Self::GameSave),
            3 => Some(Self::SystemWnd),
            4 => Some(Self::SystemEnd),
            5 => Some(Self::OmkMain),
            _ => None,
        }
    }
}

/// One `0x34`-byte panel entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UiEntry {
    /// Entry index `i` the `0x4211c0(entry, i)` call binds.
    pub id: u8,
    /// Bare archive entry the `EntrySp` call added; `None` for a `DataDefault`
    /// slot the retail build does not fill.
    pub sprite: Option<String>,
    /// The dispatch slot the entry is bound to.
    pub action: Option<MenuAction>,
    /// The visual object's display bit (`+0x200`).
    pub display: bool,
    /// Decoded surface extent; the only geometry the shared decoder provides.
    pub extent: Rect,
}

/// The `_MTaskAgsexButtonInit` panel the `Title` task assembles.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UiPanel {
    entries: Vec<UiEntry>,
    assembled: bool,
}

impl Default for UiPanel {
    fn default() -> Self {
        Self {
            // `DataDefault`: every slot starts as an unbound default row, so
            // an index from `0x4211c0` always names a slot.
            entries: (0..PANEL_SLOTS)
                .map(|id| UiEntry {
                    id: id as u8,
                    sprite: None,
                    action: None,
                    display: false,
                    extent: Rect {
                        x: 0,
                        y: 0,
                        width: 0,
                        height: 0,
                    },
                })
                .collect(),
            assembled: false,
        }
    }
}

impl UiPanel {
    pub fn entries(&self) -> &[UiEntry] {
        &self.entries
    }

    /// Entries an `EntrySp` call actually bound (the rest are `DataDefault`).
    pub fn active(&self) -> usize {
        self.entries
            .iter()
            .filter(|entry| entry.sprite.is_some())
            .count()
    }

    /// True once the assembly segment ran; the poll segment reads the panel.
    pub fn assembled(&self) -> bool {
        self.assembled
    }

    /// `_MTaskAgsexButtonEntrySp(panel, sprite)` + `0x4211c0(entry, i)`.
    pub fn bind(&mut self, sprite: String, action: MenuAction, extent: Rect) -> Result<()> {
        let Some(entry) = self.entries.iter_mut().find(|entry| entry.sprite.is_none()) else {
            bail!("the title panel holds {PANEL_SLOTS} entries and every slot is bound");
        };
        entry.sprite = Some(sprite);
        entry.action = Some(action);
        entry.display = true;
        entry.extent = extent;
        Ok(())
    }

    pub fn mark_assembled(&mut self) {
        self.assembled = true;
    }

    /// Rebuild a snapshot's panel; the caller bounds the entry count.
    pub(crate) fn from_parts(entries: Vec<UiEntry>, assembled: bool) -> Self {
        Self { entries, assembled }
    }

    /// The bound entries' actions in slot order.
    ///
    /// This is the port's keyboard row order for the title menu
    /// ([`crate::native::TitleTask::navigate`]): the same entries [`Self::hit`]
    /// can dispatch, with the `DataDefault` slots and the unbound rows
    /// (`display == false`) left out, so a direction step never lands on a row
    /// the retail build does not publish.
    pub fn actions(&self) -> Vec<MenuAction> {
        self.entries
            .iter()
            .filter(|entry| entry.display)
            .filter_map(|entry| entry.action)
            .collect()
    }

    /// `_MTaskAgsexButtonRun`: the action of the entry under the pointer.
    ///
    /// The native rectangle comparison was not located (design gate §7), so
    /// the adapter tests the decoded extent stacked in entry order. A slot the
    /// retail build does not bind (`DataDefault`) never reports a hit.
    pub fn hit(&self, x: i32, y: i32) -> Option<MenuAction> {
        self.entries.iter().find_map(|entry| {
            let action = entry.action?;
            let inside = entry.display
                && x >= entry.extent.x
                && y >= entry.extent.y
                && x < entry.extent.x.saturating_add(entry.extent.width as i32)
                && y < entry.extent.y.saturating_add(entry.extent.height as i32);
            inside.then_some(action)
        })
    }
}
