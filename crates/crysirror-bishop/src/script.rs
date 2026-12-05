// SPDX-License-Identifier: MIT
//! Bishop `BSXScript` containers (`bishop-bsx-3.3`).
//!
//! `data/bsxx.dat` (4,573,162 B in the sample, SHA-256 `2693ce50…`) is the one
//! compiled script container the engine loads. It is **not** a Lua chunk: the
//! file carries no `\x1bLua\x51`/`\x1bLua\x53`/`\x1bLJ` signature, no plain
//! `function`/`local` text, and every Lua front end rejects it. `boot.lua` is
//! the only Lua source in the engine; it lives in `data/embed.bsa` and runs on
//! the shared `crysirror_lua` VM (see [`crate::vm`]).
//!
//! ## Layout
//!
//! | Offset | Content | Evidence |
//! | --- | --- | --- |
//! | 0x00 | `BSXScript 3.3\0\0\0` | census E21-5/E27-6 |
//! | 0x10 | payload start (`0x400`) | census E27-6, header values |
//! | 0x14 | `3`; 0x18 `0x56`; 0x1C `1`; 0x24 `0`; 0x28 `0xA`; 0x2C `0x100` | measured, meaning unassigned |
//! | 0x20 | directory end (`0xA8`) | the next two tables end here |
//! | 0x30 | 10 × (u32, u32); 0x80 → `0xA8` 5 × (u32, u32) | measured; the pairs are **not** all spans |
//! | payload start | the scenario stream, ending at the first directory offset (`0x169369`) | measured: `0x169369 = 0x400 + 1,478,505` |
//!
//! The two directory tables are *not* decoded: in the sample the first pair is
//! `(0x169369, 0x90DE)` — the stream end and the 37,086-entry instruction
//! offset count of the table at `0x205AC0` — while the last pair
//! `(0x229E40, 0x2E73E6)` leaves the 4,573,162-byte file. Reading them as
//! `(offset, size)` spans is therefore wrong, and the name tables (2,010 label
//! names, 18,209 object-name offsets) have no decoded link from a name to a
//! stream range. `SATD-bishop-pack-directory` records the gap; this module
//! exposes only the region the machine executes.
//!
//! Only `bishop-bsx-3.3` is accepted. Any other header version fails by name so
//! an unclassified container never reaches the record machine.

use anyhow::{Context, Result, ensure};

/// The one container profile with evidence in this sample.
pub const PROFILE: &str = "bishop-bsx-3.3";
/// Name of the executable region inside [`ScriptPack::chunks`].
pub const CODE_CHUNK: &str = "code";

const MAGIC: &[u8] = b"BSXScript ";
const HEADER_LEN: usize = 16;
const SUPPORTED_VERSION: &str = "3.3";
const TABLE_HEADER_LEN: usize = 0x30;
const DIRECTORY_START: usize = 0x30;
const PAIR_LEN: usize = 8;
/// `u32` @0x10: first byte of the scenario stream.
const PAYLOAD_START_FIELD: usize = 0x10;
/// `u32` @0x20: end of the two directory tables.
const DIRECTORY_END_FIELD: usize = 0x20;

/// One named region of a script container.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScriptChunk {
    pub name: String,
    pub bytes: Vec<u8>,
}

/// An opened `BSXScript` container. `profile` is the canonical profile id, not
/// the header text: an accepted container always reports [`PROFILE`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScriptPack {
    pub profile: &'static str,
    pub chunks: Vec<ScriptChunk>,
}

impl ScriptPack {
    /// The named region, if this pack carries it.
    pub fn chunk(&self, name: &str) -> Option<&[u8]> {
        self.chunks
            .iter()
            .find(|chunk| chunk.name == name)
            .map(|chunk| chunk.bytes.as_slice())
    }
}

/// Opens a `BSXScript` container and exposes the executable region.
///
/// The stream ends where the first directory pair begins; that pair's first
/// field is `0x169369` in the sample, exactly `0x400 + 1,478,505`, the census
/// extent of the scenario stream. A container without directory pairs uses the
/// end of the file.
pub fn open_script_pack(bytes: &[u8]) -> Result<ScriptPack> {
    ensure!(bytes.len() >= HEADER_LEN, "BSXScript header is truncated");
    ensure!(
        bytes.starts_with(MAGIC),
        "BSXScript signature mismatch: {:?}",
        &bytes[..MAGIC.len().min(bytes.len())]
    );
    let version = &bytes[MAGIC.len()..HEADER_LEN];
    let end = version
        .iter()
        .position(|&byte| byte == 0)
        .context("BSXScript version field is not NUL-terminated")?;
    let version = std::str::from_utf8(&version[..end]).context("BSXScript version is not ASCII")?;
    ensure!(
        version == SUPPORTED_VERSION,
        "unsupported BSXScript profile {version}"
    );
    ensure!(
        bytes.len() >= TABLE_HEADER_LEN,
        "BSXScript table header is truncated"
    );
    let payload_start = field(bytes, PAYLOAD_START_FIELD) as usize;
    let directory_end = field(bytes, DIRECTORY_END_FIELD) as usize;
    ensure!(
        (TABLE_HEADER_LEN..=bytes.len()).contains(&payload_start),
        "BSXScript payload start 0x{payload_start:x} leaves the {}-byte container",
        bytes.len()
    );
    ensure!(
        (DIRECTORY_START..=bytes.len()).contains(&directory_end),
        "BSXScript directory end 0x{directory_end:x} leaves the {}-byte container",
        bytes.len()
    );
    ensure!(
        (directory_end - DIRECTORY_START) % PAIR_LEN == 0,
        "BSXScript directory extent 0x{:x} is not a whole number of {PAIR_LEN}-byte pairs",
        directory_end - DIRECTORY_START
    );
    let code_end = if directory_end > DIRECTORY_START {
        let first = field(bytes, DIRECTORY_START) as usize;
        ensure!(
            (payload_start..=bytes.len()).contains(&first),
            "BSXScript code region 0x{payload_start:x}..0x{first:x} leaves the {}-byte container",
            bytes.len()
        );
        first
    } else {
        bytes.len()
    };
    let code = bytes[payload_start..code_end].to_vec();
    Ok(ScriptPack {
        profile: PROFILE,
        chunks: vec![ScriptChunk {
            name: CODE_CHUNK.to_string(),
            bytes: code,
        }],
    })
}

fn field(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}
