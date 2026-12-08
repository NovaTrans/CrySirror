//! `dragon.sav\dragon%02d.dat` save-slot containers.
//!
//! The save body `0x4228ec` calls `0x408d60(name, ground+0x33a0, 0x44450)`.
//! `0x408d89` encodes the ground block through
//! `0x434b40(src, size, 0x10001f4, &out, &header, 0, 0)`, locks the encoded
//! handle and XORs every byte with `0x94` (`0x408e38`) before
//! `CreateFileA`/`WriteFile`. The load body `0x408f3f` reads the file through
//! `_AoiVfsCreateFile`/`ReadFile`, XORs it back (`0x408fca`), decodes through
//! `0x438130` and only then accepts the result when the header's decoded
//! length equals `0x44450` (`0x409001`) before copying the ground block out.
//!
//! Container layout (little-endian, header read at `0x4381aa`):
//!
//! ```text
//! 13-byte header  { u32 decoded_len; u32 total_len; u32 block_size; u8 flags }
//! block stream    (flags & 1 == 0): repeated
//!   { u32 payload_len; u8 block_flags } [u32 aux_len when block_flags & 0x10]
//!   payload_len bytes
//! stored payload  (flags & 1 == 1): decoded_len raw bytes (`0x435450`)
//! ```
//!
//! * `decoded_len` is the uncompressed length: `0x434e6d` stores the source
//!   size and `0x409001` compares it with `0x44450`. Only the ground block is
//!   a slot's payload; the adapter refuses any other decoded length.
//! * `total_len` includes the 13-byte header; the decoder requires it to equal
//!   the stream length (`0x4381c4`).
//! * `block_size` is the encoder's block size (`0x4352f8`); the decoder uses
//!   it only to allocate the auxiliary buffer for `flags & 2`
//!   (`0x438295`), so a raw-block stream never reads it.
//! * `flags` bit0 marks a stored object (`0x435450` writes 1: header plus the
//!   raw payload, no block headers); bit1 is OR-ed in when some block uses
//!   the auxiliary buffer (`0x435125`). `0x438130` reads no other bit.
//! * `block_flags` low nibble is the sub-code id: 0 copies the payload into
//!   the output (`0x438408`), 1 dispatches `0x438d10`/`0x438f69` and 2
//!   dispatches `0x438990`/`0x438adf`. Bit `0x20` selects the second variant
//!   of that dispatch pair and bit `0x10` routes the payload through the
//!   shared auxiliary buffer (`0x438730` merge into the output).
//!
//! The sub-code bodies are not ported (the 03.15 design gate records their
//! algorithms as unknown). [`SlotContainer::decode`] reads the stored form
//! and block streams whose blocks are raw copies; every other sub-code fails
//! by name and nothing is written halfway. [`SlotContainer::encode`] writes
//! the block stream the native encoder starts from: `0x400`-byte blocks on
//! the raw-copy fallback (`0x43550b` seeds each block with sub-code 0 and
//! replaces it only when a sub-code produced a shorter payload; for the
//! `0x44450` ground block the `0x10001f4` level yields
//! `0x400`-clamped blocks, `0x434d40`).

use anyhow::{Context, Result, ensure};
use crysirror_core::path::{Mount, VfsPath};

/// Directory the slot files live in (`0x4491d8`: `dragon.sav\dragon%02d.dat`).
pub const SLOT_DIRECTORY: &str = "dragon.sav";

/// The ten rows one `GameSave` page shows (`0x421f23`: `page*0xa + i`).
pub const SLOT_SLOTS: usize = 10;

/// The ten page tabs `sav_%c01..c10` address (`0x4227c6`: a tab hit stores
/// its index in `ground+0x34`).
pub const SLOT_PAGES: usize = 10;

/// One hundred slots: ten pages of ten rows. The occupancy bytes live at
/// `work+0x10 .. work+0x74` (one per slot, before the `work+0x74` loaded
/// flag) and `0x4228ec` writes `dragon%02d.dat` with `work+0xc = page*10+row`.
pub const SLOT_TOTAL: usize = SLOT_PAGES * SLOT_SLOTS;

/// Native file path of one slot (`dragon%02d.dat`), relative to the save
/// namespace. The slot index is `page*10 + row` (`0x422321`/`0x422354`),
/// 0-based: `0x4228ec` prints `work+0xc` through `0x4491d8` unchanged.
pub fn slot_entry(slot: usize) -> Result<String> {
    ensure!(
        slot < SLOT_TOTAL,
        "save slot {slot} is outside the ten-page, {SLOT_TOTAL}-slot table"
    );
    Ok(format!("{SLOT_DIRECTORY}/dragon{slot:02}.dat"))
}

/// Capability path of one slot in the client's writable save namespace.
pub fn slot_path(slot: usize) -> Result<VfsPath> {
    VfsPath::new(Mount::Save, &slot_entry(slot)?)
        .with_context(|| format!("save slot {slot} capability path"))
}

/// Capability path of the `dragon.sav` directory itself.
pub fn slot_directory() -> Result<VfsPath> {
    VfsPath::new(Mount::Save, SLOT_DIRECTORY).context("dragon.sav capability path")
}

/// Per-byte XOR applied to the whole encoded container (`0x408e38` write,
/// XOR `0x408fca` read).
pub const SLOT_XOR_KEY: u8 = 0x94;

/// Decoded length of the slot payload: one ground block (`0x44450`).
pub const GROUND_BLOCK_LEN: usize = 0x44450;

/// `{ u32 decoded_len; u32 total_len; u32 block_size; u8 flags }`.
pub const SLOT_HEADER_LEN: usize = 13;

/// `{ u32 payload_len; u8 block_flags }` before each block payload.
pub const BLOCK_HEADER_LEN: usize = 5;

/// Encoder block size for the ground block: `ceil(0x44450 / 501)` is 559,
/// clamped up to `0x400` at `0x434d40`.
pub const SLOT_BLOCK_SIZE: usize = 0x400;

/// `flags` bit0: the payload is stored raw after the header (`0x435450`).
pub const SLOT_FLAG_STORED: u8 = 0x01;

/// `flags` bit1: at least one block uses the auxiliary buffer (`0x435125`).
pub const SLOT_FLAG_AUX: u8 = 0x02;

/// `block_flags` bit4: the payload goes through the auxiliary buffer.
pub const BLOCK_FLAG_AUX: u8 = 0x10;

/// `block_flags` bit5: the alternate variant of the block's sub-code.
pub const BLOCK_FLAG_ALT: u8 = 0x20;

/// The 13-byte container header as the decoder reads it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SlotHeader {
    /// Uncompressed length; a slot carries exactly [`GROUND_BLOCK_LEN`].
    pub decoded_len: u32,
    /// Encoded length including this header (`0x4381c4`).
    pub total_len: u32,
    /// Encoder block size (`0x4352f8`); sizes the auxiliary buffer only.
    pub block_size: u32,
    /// Container flags: bit0 stored, bit1 auxiliary buffer in use.
    pub flags: u8,
}

/// One `dragon%02d.dat` slot: the header and the decoded ground block.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SlotContainer {
    header: SlotHeader,
    ground: Vec<u8>,
}

impl SlotContainer {
    /// Decode a slot file: XOR `0x94` over the whole file, parse the header
    /// and read the stored payload or the raw-copy block stream.
    ///
    /// Every structural mismatch fails by name before any payload is
    /// returned: a header shorter than 13 bytes, a `total_len` that is not
    /// the file length, a decoded length other than `0x44450`, header flag
    /// bits `0x438130` does not read, a block that runs past the container,
    /// and any block not on the raw-copy sub-code. Compressed blocks
    /// (sub-code 1/2 or the `0x20` alternate) and auxiliary-buffer blocks are
    /// native forms whose bodies are not ported; they fail with the block
    /// index and the form instead of decoding garbage.
    pub fn decode(file: &[u8]) -> Result<Self> {
        ensure!(
            file.len() >= SLOT_HEADER_LEN,
            "save slot container is {} bytes; the 13-byte header is missing",
            file.len()
        );
        let plain: Vec<u8> = file.iter().map(|byte| byte ^ SLOT_XOR_KEY).collect();
        let header = SlotHeader {
            decoded_len: le_u32(&plain, 0)?,
            total_len: le_u32(&plain, 4)?,
            block_size: le_u32(&plain, 8)?,
            flags: plain[0xc],
        };
        ensure!(
            header.total_len as usize == plain.len(),
            "save slot container declares {} bytes but the file holds {}",
            header.total_len,
            plain.len()
        );
        ensure!(
            header.decoded_len as usize == GROUND_BLOCK_LEN,
            "save slot container decodes to {} bytes; the ground block is exactly 0x44450",
            header.decoded_len
        );
        ensure!(
            header.flags & !(SLOT_FLAG_STORED | SLOT_FLAG_AUX) == 0,
            "save slot container flags {:#04x} include bits 0x438130 does not read",
            header.flags
        );
        let payload = &plain[SLOT_HEADER_LEN..];
        let ground = if header.flags & SLOT_FLAG_STORED != 0 {
            ensure!(
                payload.len() == GROUND_BLOCK_LEN,
                "stored save slot container holds {} payload bytes, not the 0x44450 ground block",
                payload.len()
            );
            payload.to_vec()
        } else {
            read_blocks(payload)?
        };
        ensure!(
            ground.len() == GROUND_BLOCK_LEN,
            "save slot blocks decode to {} bytes; the ground block is exactly 0x44450",
            ground.len()
        );
        Ok(Self { header, ground })
    }

    /// Encode a ground block the way `0x408d89` writes a slot: the 13-byte
    /// header, then `0x400`-byte blocks on the raw-copy fallback, then the
    /// bytewise XOR `0x94`.
    ///
    /// The native encoder (`0x434b40`) would attempt the two LZ sub-codes per
    /// block and keep one only when it is shorter; those bodies are not
    /// ported, so every block stays on sub-code 0, which the native decoder
    /// accepts as a plain copy (`0x438408`). The payload must be exactly
    /// [`GROUND_BLOCK_LEN`]: a slot holds the ground block and nothing else.
    pub fn encode(ground: &[u8]) -> Result<Vec<u8>> {
        ensure!(
            ground.len() == GROUND_BLOCK_LEN,
            "a save slot carries one 0x44450-byte ground block, not {} bytes",
            ground.len()
        );
        let blocks = ground.len().div_ceil(SLOT_BLOCK_SIZE);
        let total = SLOT_HEADER_LEN + BLOCK_HEADER_LEN * blocks + ground.len();
        ensure!(
            total <= u32::MAX as usize,
            "save slot container exceeds u32 length"
        );
        let mut plain = Vec::with_capacity(total);
        plain.extend_from_slice(&(GROUND_BLOCK_LEN as u32).to_le_bytes());
        plain.extend_from_slice(&(total as u32).to_le_bytes());
        plain.extend_from_slice(&(SLOT_BLOCK_SIZE as u32).to_le_bytes());
        plain.push(0);
        for chunk in ground.chunks(SLOT_BLOCK_SIZE) {
            plain.extend_from_slice(&(chunk.len() as u32).to_le_bytes());
            plain.push(0);
            plain.extend_from_slice(chunk);
        }
        Ok(plain.into_iter().map(|byte| byte ^ SLOT_XOR_KEY).collect())
    }

    pub fn header(&self) -> &SlotHeader {
        &self.header
    }

    /// The decoded ground block (`0x44450` bytes).
    pub fn ground(&self) -> &[u8] {
        &self.ground
    }
}

/// Walk the block stream: `0x438130` loops until the stream is exhausted, so
/// every block must fit and the headers must consume it exactly.
fn read_blocks(mut rest: &[u8]) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(GROUND_BLOCK_LEN);
    let mut index = 0usize;
    while !rest.is_empty() {
        ensure!(
            rest.len() >= BLOCK_HEADER_LEN,
            "save slot block {index} header runs past the container end"
        );
        let len = le_u32(rest, 0)? as usize;
        let flags = rest[4];
        let codec = flags & 0x0f;
        ensure!(
            flags & !(0x0f | BLOCK_FLAG_AUX | BLOCK_FLAG_ALT) == 0,
            "save slot block {index} has unknown flag bits {flags:#04x}"
        );
        ensure!(
            len <= rest.len() - BLOCK_HEADER_LEN,
            "save slot block {index} declares {len} payload bytes past the container end"
        );
        ensure!(
            flags & BLOCK_FLAG_AUX == 0,
            "save slot block {index} routes its payload through the auxiliary buffer \
             (flag 0x10, 0x438730 merge); not ported"
        );
        ensure!(
            flags & BLOCK_FLAG_ALT == 0,
            "save slot block {index} uses the alternate sub-code \
             (flag 0x20, 0x4392b0/0x438f69/0x438adf); not ported"
        );
        ensure!(
            codec == 0,
            "save slot block {index} uses container sub-code {codec} \
             (0x438d10/0x438990 family); only the raw copy is decoded"
        );
        out.extend_from_slice(&rest[BLOCK_HEADER_LEN..BLOCK_HEADER_LEN + len]);
        rest = &rest[BLOCK_HEADER_LEN + len..];
        index += 1;
    }
    Ok(out)
}

fn le_u32(bytes: &[u8], at: usize) -> Result<u32> {
    let slice = bytes
        .get(at..at + 4)
        .with_context(|| format!("short read at {at:#x}"))?;
    Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}
