// SPDX-License-Identifier: MPL-2.0
//! The save stream: its 0x28-byte header and the prefix of its body this port
//! carries.
//!
//! `LoadSaveManager` (`root.getLoadSaveManager`, handler `0x4267C0`) serializes
//! the session with one writer pair: `0x416EC0` writes the header and the
//! session words, `0x417690` writes the map/list block, and `0x4171C0` reads a
//! stream back (`0x417F60` restores the prefix). `setTemporaryInterruptionData`
//! (`0x446A30`) is the same writer into a `0x3700000`-byte buffer it keeps at
//! `[0x502FB4]+0x2C8` (length) and `+0x2CC` (data), which the script-error path
//! hands back to the reader.
//!
//! # The header (`0x416EE4..0x416F62`, one 0x28-byte block)
//!
//! | offset | bytes |
//! | --- | --- |
//! | `0x00` | `SAVS`: `0x416EEA..0x416F11` take one byte out of every UTF-16 unit of the literal at `0x4E2574` |
//! | `0x04` | the project record's first sixteen bytes, `[[0x503270]..+0xF]` (`0x416F1D`) |
//! | `0x14` | the session's sixteen-byte save stamp, `[0x502FB4]+0x571EC` (`0x416F39`); `0x496A80` fills it with a `SYSTEMTIME` from `GetLocalTime` (`0x4C50FC`) |
//! | `0x24` | `u32 0x524`, the writing build's version (`0x416F31`) |
//!
//! The reader takes the same 0x28 bytes in one block (`0x4171E2`), compares the
//! magic against the same literal (`0x417F7F` → `0x4918D0`, mode 0, table index
//! 1), and, only when `header+0x24 >= 0x455`, compares `header+0x04..+0x14`
//! with the project's first sixteen bytes (`0x417204`, `0x417215`); a stream
//! below that version skips the compare instead of failing it. `0x417268`
//! copies the stamp back into `[0x502FB4]+0x571EC`.
//!
//! # The body prefix (`0x417690`, read back by `0x417FD4..0x41802B`)
//!
//! | body offset | field |
//! | --- | --- |
//! | `0x00` | `u32` map id (`0x4176AE`; the reader stores it at `[0x502FB4]+0`) |
//! | `0x04` | `u32` step (`0x4176BD`) |
//! | `0x08` | `u32` `[0x503178]`, the elapsed play time in milliseconds (`0x4176A8`) |
//! | `0x0C` | `u32` `[0x502FB4]+0x4`, the difficulty id (`0x417FF4`) |
//! | `0x10` | `u32` `[0x502FB4]+0x8`, zero when `step == 6` (`0x417FFA`) |
//! | `0x14` | `u32` `[0x502FB4]+0xC`, zero when `step == 6` (`0x418007`) |
//! | `0x18` | `u32` `[0x502FB4]+0x10` (`0x418014`) |
//! | `0x1C` | `u32` `[0x502FB4]+0x14` (`0x418021`) |
//! | `0x20` | the custom object's text: `u32` byte count, then that many UTF-16LE bytes including the terminator; `0` for a null object (`0x41773A..0x417793`) |
//! | `0x24` | `0x190` bytes copied verbatim from `[0x502FB4]+0x18` (`0x4177B5`, `0x418125`) |
//! | ... | `u32 [0x503118]` (the session random state), then the `+0x1FC`/`+0x200` lists, the six `+0x224..+0x238` lists, `[0x502FEC]` and two writers on `+0x240`, all through `0x4966D0` |
//!
//! and after that, back in `0x416EC0`: two flags (`0x416FB9`, `0x41702A`; the
//! second lands in `[0x502FB4]+0x4F1DC`), `[0x502FB4]+0x4F1E0`,
//! `+0x56FA4`, the five map words `+0x250..+0x260`, the nine map-state words
//! `+0x268..+0x288`, the installed record's `+0x8` id and eight
//! `+0x294..+0x2B0` lists.
//!
//! # What this port carries
//!
//! Only the fields the port actually holds as session state: the map id, the
//! step and the elapsed play time. The eight session words, the custom object's
//! [`uneval`](https://en.wikipedia.org/wiki/Uneval) text, the 0x190 table and
//! the four list groups are **not** encoded, so a port stream is a byte-exact
//! prefix of the native stream that stops at stream offset `0x34` (the `0x28`
//! header plus the `0x0C` body prefix). [`decode`] refuses a
//! stream that continues past that point by name instead of skipping bytes it
//! cannot restore, and [`decode`] refuses a stream whose fingerprint is not this
//! project's.
//!
//! Two header fields have no source in this port yet, and both are named rather
//! than guessed:
//!
//! * the fingerprint is sixteen zero bytes because the project record itself is
//!   not decoded (`SATD-srpgstudio-project-fields`); the reader compares against
//!   the same sixteen bytes, so a native stream is refused rather than misread;
//! * the save stamp starts at sixteen zero bytes because the shared host
//!   services expose a monotonic millisecond clock only (`HostServices::now_ms`,
//!   no wall-clock date), while `0x496A80` writes a `SYSTEMTIME`; the reader
//!   restores whatever bytes a stream carries.

use anyhow::{Result, ensure};
use std::cell::{Cell, RefCell};

/// The debt entry this module narrows.
pub const SATD_SAVE_FORMAT: &str = "SATD-srpgstudio-save-format";

/// The four ASCII bytes the header starts with (`0x416EEA..0x416F11`).
pub const MAGIC: [u8; 4] = *b"SAVS";

/// The header's length; the reader consumes it in one block (`0x4171E2`).
pub const HEADER_LEN: usize = 0x28;

/// The version word `0x416F31` writes at header `+0x24` (`0x524` = 1.316).
pub const VERSION: u32 = 0x524;

/// The reader's fingerprint gate (`0x417204`): below this the sixteen bytes are
/// skipped instead of compared.
pub const MIN_VERSION: u32 = 0x455;

/// The body prefix's length: the three fields this port carries (`+0x00`,
/// `+0x04`, `+0x08` of the native body).
pub const PREFIX_LEN: usize = 0x0C;

/// The first scene type the setter's own range arm accepts (`0x446A4F`:
/// `scene - 0x14 <= 0xC33C`).
pub const RANGE_FIRST_SCENE: i32 = 0x14;

/// The last scene type that arm accepts (`0x14 + 0xC33C`).
pub const RANGE_LAST_SCENE: i32 = 0xC350;

/// The three named scene types the setter also accepts (`0x446A40..0x446A4D`):
/// `BATTLESETUP` (3), the event scene (4) and `REST` (6).
pub const NAMED_SCENES: [i32; 3] = [3, 4, 6];

thread_local! {
    /// `[0x503178]`: the elapsed play time in milliseconds. `0x44E02C` adds the
    /// frame's delta every frame and `0x4164E9` clears it when a new meta
    /// session starts.
    static ELAPSED_MS: Cell<u32> = const { Cell::new(0) };
    /// `[0x502FB4]+0x571EC`: the sixteen-byte save stamp.
    static STAMP: Cell<[u8; 16]> = const { Cell::new([0; 16]) };
    /// `[0x502FB4]+0x2CC` (the pointer) and `+0x2C8` (its length): the stream
    /// `setTemporaryInterruptionData` keeps for the script-error restart.
    static INTERRUPTION: RefCell<Option<Vec<u8>>> = const { RefCell::new(None) };
}

/// Clear the session cells a new host starts from: no elapsed time, a zero
/// stamp and no stored stream.
pub fn reset() {
    ELAPSED_MS.with(|cell| cell.set(0));
    STAMP.with(|cell| cell.set([0; 16]));
    INTERRUPTION.with(|slot| *slot.borrow_mut() = None);
}

/// Add one frame's elapsed milliseconds to `[0x503178]` (`0x44E02C`).
pub fn add_elapsed(delta_ms: u32) {
    ELAPSED_MS.with(|cell| cell.set(cell.get().saturating_add(delta_ms)));
}

/// `[0x503178]` as the writer reads it (`0x4176A8`).
pub fn elapsed_ms() -> u32 {
    ELAPSED_MS.with(Cell::get)
}

/// `0x4164E9`: a new meta session starts at zero elapsed time.
pub fn clear_elapsed() {
    ELAPSED_MS.with(|cell| cell.set(0));
}

/// The stored stream's byte count, `[0x502FB4]+0x2C8`, or `None` when no stream
/// is stored (`0x446A30` leaves the cell null when the gate is closed).
pub fn interruption_len() -> Option<u32> {
    INTERRUPTION.with(|slot| {
        slot.borrow()
            .as_ref()
            .map(|bytes| u32::try_from(bytes.len()).unwrap_or(u32::MAX))
    })
}

/// The stored stream, `[0x502FB4]+0x2CC`.
pub fn interruption() -> Option<Vec<u8>> {
    INTERRUPTION.with(|slot| slot.borrow().clone())
}

/// Store a serialized stream the way `0x446AF6..0x446B0A` stores it: the
/// previous buffer is freed and the new one's length and bytes replace it.
pub fn store_interruption(bytes: Vec<u8>) {
    INTERRUPTION.with(|slot| *slot.borrow_mut() = Some(bytes));
}

/// The scene types the setter accepts (`0x446A3A..0x446A5D`).
pub fn savable_scene(scene_type: i32) -> bool {
    NAMED_SCENES.contains(&scene_type)
        || (RANGE_FIRST_SCENE..=RANGE_LAST_SCENE).contains(&scene_type)
}

/// The header a `setTemporaryInterruptionData` call writes on this host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SaveHeader {
    /// Header `+0x04`: the project record's first sixteen bytes.
    pub fingerprint: [u8; 16],
    /// Header `+0x14`: the session's save stamp (`[0x502FB4]+0x571EC`).
    pub stamp: [u8; 16],
    /// Header `+0x24`: the writing build's version.
    pub version: u32,
}

impl SaveHeader {
    /// The project fingerprint this port knows: sixteen zero bytes, because the
    /// project record's `+0x00..+0x0F` is not decoded
    /// (`SATD-srpgstudio-project-fields`). Never a hash of anything else: a
    /// native stream is refused by the compare rather than accepted as this
    /// project's.
    pub const FINGERPRINT: [u8; 16] = [0; 16];

    /// The header `0x416EC0` writes: the magic, this project's fingerprint, the
    /// session stamp and the build version.
    pub fn current() -> Self {
        Self {
            fingerprint: Self::FINGERPRINT,
            stamp: STAMP.with(Cell::get),
            version: VERSION,
        }
    }

    /// Encode the 0x28 bytes in the writer's order (`0x416F46..0x416F5D`).
    pub fn encode(&self) -> [u8; HEADER_LEN] {
        let mut out = [0u8; HEADER_LEN];
        out[0..4].copy_from_slice(&MAGIC);
        out[4..0x14].copy_from_slice(&self.fingerprint);
        out[0x14..0x24].copy_from_slice(&self.stamp);
        out[0x24..0x28].copy_from_slice(&self.version.to_le_bytes());
        out
    }

    /// Decode the 0x28 bytes with the reader's own gates: the magic always
    /// (`0x417F7F`), the fingerprint only from [`MIN_VERSION`] up (`0x417204`).
    pub fn decode(bytes: &[u8]) -> Result<Self> {
        ensure!(
            bytes.len() >= HEADER_LEN,
            "srpgstudio: a save stream needs at least the {HEADER_LEN:#x}-byte header the reader \
             takes in one block at 0x4171E2; this one carries {} byte(s)",
            bytes.len()
        );
        ensure!(
            bytes[0..4] == MAGIC,
            "srpgstudio: this stream does not start with `SAVS` ({:02x?}); 0x417F7F compares those \
             four bytes through 0x4918D0 and a mismatch is the pre-versioned format's arm, which \
             the port does not implement ({SATD_SAVE_FORMAT})",
            &bytes[0..4]
        );
        let mut fingerprint = [0u8; 16];
        fingerprint.copy_from_slice(&bytes[4..0x14]);
        let mut stamp = [0u8; 16];
        stamp.copy_from_slice(&bytes[0x14..0x24]);
        let version = u32::from_le_bytes([
            bytes[0x24],
            bytes[0x25],
            bytes[0x26],
            bytes[0x27],
        ]);
        if version >= MIN_VERSION {
            ensure!(
                fingerprint == Self::FINGERPRINT,
                "srpgstudio: the stream's project fingerprint ({fingerprint:02x?}) is not this \
                 project's ({:02x?}); the port's fingerprint is sixteen zero bytes because the \
                 project record's +0x00..+0x0F is not decoded \
                 (SATD-srpgstudio-project-fields), so a native stream is refused here rather than \
                 misread",
                Self::FINGERPRINT
            );
        }
        Ok(Self {
            fingerprint,
            stamp,
            version,
        })
    }
}

/// The three body fields this port holds as session state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Checkpoint {
    /// Body `+0x00`: the map id the script passes (`mapInfo.getId()`).
    pub map_id: u32,
    /// Body `+0x04`: the step the script passes (`root.getBaseScene()`).
    pub step: u32,
    /// Body `+0x08`: `[0x503178]`, the elapsed play time.
    pub elapsed_ms: u32,
}

impl Checkpoint {
    /// Serialize header + prefix exactly as `0x416EC0` lays them out, and stop
    /// where the port's decode stops.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(HEADER_LEN + PREFIX_LEN);
        out.extend_from_slice(&SaveHeader::current().encode());
        out.extend_from_slice(&self.map_id.to_le_bytes());
        out.extend_from_slice(&self.step.to_le_bytes());
        out.extend_from_slice(&self.elapsed_ms.to_le_bytes());
        out
    }

    /// Read a stream back.
    ///
    /// The returned header is restored into the session stamp the way
    /// `0x417268` does. A stream that continues past [`PREFIX_LEN`] fails by
    /// name: the native body's next field is the difficulty id at `+0x0C`, and
    /// the port holds no difficulty id (`SATD-srpgstudio-save-format`).
    pub fn decode(bytes: &[u8]) -> Result<Self> {
        let header = SaveHeader::decode(bytes)?;
        let body = &bytes[HEADER_LEN..];
        ensure!(
            body.len() >= PREFIX_LEN,
            "srpgstudio: the save stream ends {} byte(s) into the body; the port's writer always \
             emits the {PREFIX_LEN:#x}-byte prefix ({SATD_SAVE_FORMAT})",
            body.len()
        );
        ensure!(
            body.len() == PREFIX_LEN,
            "srpgstudio: the save stream carries {} byte(s) past the decoded prefix; the native \
             body continues with the five session words [0x502FB4]+0x04..+0x14 \
             (0x417FF4..0x418028), the custom object's uneval text (0x46F9D0), the 0x190-byte \
             table at [0x502FB4]+0x18, [0x503118] and the four list groups through 0x4966D0, \
             none of which this port holds ({SATD_SAVE_FORMAT})",
            body.len() - PREFIX_LEN
        );
        STAMP.with(|cell| cell.set(header.stamp));
        Ok(Self {
            map_id: u32::from_le_bytes([body[0], body[1], body[2], body[3]]),
            step: u32::from_le_bytes([body[4], body[5], body[6], body[7]]),
            elapsed_ms: u32::from_le_bytes([body[8], body[9], body[10], body[11]]),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The header's field offsets, byte for byte: `SAVS`, sixteen fingerprint
    /// bytes, sixteen stamp bytes, the version word (`0x416F46..0x416F5D`).
    #[test]
    fn srpg_save_header_lays_out_the_writers_fields() {
        let header = SaveHeader {
            fingerprint: [7; 16],
            stamp: [9; 16],
            version: VERSION,
        };
        let bytes = header.encode();
        assert_eq!(bytes.len(), HEADER_LEN);
        assert_eq!(&bytes[0..4], b"SAVS");
        assert_eq!(&bytes[4..0x14], &[7; 16]);
        assert_eq!(&bytes[0x14..0x24], &[9; 16]);
        assert_eq!(
            u32::from_le_bytes([bytes[0x24], bytes[0x25], bytes[0x26], bytes[0x27]]),
            VERSION
        );
        // A foreign fingerprint is refused at this version (the gate test below
        // covers the compare); the port's own header reads back byte for byte.
        let error = SaveHeader::decode(&bytes).expect_err("a foreign fingerprint must not decode");
        assert!(format!("{error:#}").contains("fingerprint"), "{error:#}");
        let own = SaveHeader {
            fingerprint: SaveHeader::FINGERPRINT,
            stamp: [9; 16],
            version: VERSION,
        };
        let read = SaveHeader::decode(&own.encode()).expect("the writer's own header reads back");
        assert_eq!(read, own);
    }

    /// A stream whose magic is not `SAVS` fails by name instead of being read.
    #[test]
    fn srpg_save_stream_without_the_magic_fails_by_name() {
        let mut bytes = SaveHeader::current().encode().to_vec();
        bytes[0] = b'X';
        let error = SaveHeader::decode(&bytes).expect_err("a foreign magic must not decode");
        let text = format!("{error:#}");
        assert!(text.contains("SAVS"), "{text}");
        assert!(text.contains(SATD_SAVE_FORMAT), "{text}");
    }

    /// The fingerprint gate applies from `0x455` up and is skipped below it
    /// (`0x417204`).
    #[test]
    fn srpg_save_fingerprint_gate_follows_the_version() {
        let mut header = SaveHeader {
            fingerprint: [1; 16],
            stamp: [0; 16],
            version: MIN_VERSION,
        };
        let error = SaveHeader::decode(&header.encode()).expect_err("a foreign fingerprint fails");
        assert!(format!("{error:#}").contains("fingerprint"), "{error:#}");
        header.version = MIN_VERSION - 1;
        assert!(
            SaveHeader::decode(&header.encode()).is_ok(),
            "below the gate the reader skips the compare instead of failing it"
        );
    }

    /// The three prefix fields come back with their own values.
    #[test]
    fn srpg_save_checkpoint_round_trips_the_prefix() {
        reset();
        add_elapsed(1_234);
        let checkpoint = Checkpoint {
            map_id: 17,
            step: 3,
            elapsed_ms: elapsed_ms(),
        };
        let bytes = checkpoint.encode();
        assert_eq!(bytes.len(), HEADER_LEN + PREFIX_LEN);
        assert_eq!(&bytes[HEADER_LEN..HEADER_LEN + 4], &17u32.to_le_bytes());
        assert_eq!(&bytes[HEADER_LEN + 4..HEADER_LEN + 8], &3u32.to_le_bytes());
        assert_eq!(
            &bytes[HEADER_LEN + 8..],
            &1_234u32.to_le_bytes(),
            "the third word is [0x503178] as the session holds it"
        );
        let read = Checkpoint::decode(&bytes).expect("the port's own stream reads back");
        assert_eq!(read, checkpoint);
    }

    /// A stream that continues past the decoded prefix fails by name: the
    /// native body's next field is the difficulty id the port does not hold.
    #[test]
    fn srpg_save_stream_past_the_prefix_fails_by_name() {
        let mut bytes = Checkpoint {
            map_id: 1,
            step: 3,
            elapsed_ms: 0,
        }
        .encode();
        bytes.extend_from_slice(&0u32.to_le_bytes());
        let error = Checkpoint::decode(&bytes).expect_err("an undecoded tail must not be skipped");
        let text = format!("{error:#}");
        assert!(text.contains("0x4966D0"), "{text}");
        assert!(text.contains(SATD_SAVE_FORMAT), "{text}");
    }

    /// A truncated stream fails by name too, so a half-written buffer never
    /// reads as a checkpoint.
    #[test]
    fn srpg_save_truncated_stream_fails_by_name() {
        let mut bytes = Checkpoint {
            map_id: 1,
            step: 3,
            elapsed_ms: 0,
        }
        .encode();
        bytes.truncate(HEADER_LEN + 4);
        let error = Checkpoint::decode(&bytes).expect_err("a truncated body must not decode");
        assert!(format!("{error:#}").contains(SATD_SAVE_FORMAT), "{error:#}");
    }

    /// The setter's scene gate: types 3, 4, 6 and `[0x14, 0xC350]`
    /// (`0x446A40..0x446A5D`).
    #[test]
    fn srpg_save_scene_gate_matches_the_setters_arms() {
        for scene in [3, 4, 6, 0x14, 0xC350] {
            assert!(savable_scene(scene), "scene {scene:#x} is savable");
        }
        for scene in [0, 1, 2, 5, 7, 0x13, 0xC351] {
            assert!(!savable_scene(scene), "scene {scene:#x} is not savable");
        }
    }

    /// The stored stream keeps its length and bytes, and `reset` clears them.
    #[test]
    fn srpg_save_interruption_buffer_keeps_its_length() {
        reset();
        assert_eq!(interruption_len(), None);
        let bytes = Checkpoint {
            map_id: 2,
            step: 6,
            elapsed_ms: 5,
        }
        .encode();
        store_interruption(bytes.clone());
        assert_eq!(interruption_len(), Some(0x34));
        assert_eq!(interruption().as_deref(), Some(bytes.as_slice()));
        reset();
        assert_eq!(interruption_len(), None);
        assert_eq!(elapsed_ms(), 0);
    }
}
