//! The `CryptoAPI` parameters this engine uses, recovered statically from
//! `game.exe` 1.316 (`docs/native-api/srpgstudio.md`, "06.2 key derivation").
//!
//! Recovered chain (virtual addresses, image base `0x400000`):
//!
//! ```text
//! 0x4912D0  CryptAcquireContextW(&this->hProv, NULL, NULL, PROV_RSA_FULL=1,
//!                               CRYPT_VERIFYCONTEXT=0xF0000000)
//! 0x4912F0  key from a wide string:  CryptCreateHash(CALG_MD5=0x8003)
//! 0x491347                           CryptHashData(hHash, s, lstrlenW(s), 0)
//! 0x491371                           CryptDeriveKey(hProv, alg, hHash, 0, &hKey)
//! 0x491390  key from a 16-byte buffer: same, with a fixed 0x10-byte hash input
//! 0x4915F1  CryptDecrypt(hKey, 0, TRUE, 0, buffer, &len)   ; one call per buffer
//! ```
//!
//! `lstrlenW` counts UTF-16 *characters* while `CryptHashData` takes a byte
//! count, so the string path hashes only the first half of the literal: for
//! `_dummy` (VA `0x4E2650`) that is `5f 00 64 00 75 00`, six bytes. `alg` is
//! `CALG_RC4` (`0x6801`) when the selector is `-1` and `CALG_RC2` (`0x6602`)
//! otherwise (`0x491358`..`0x49136C`); `dwFlags = 0`, so the CSP defaults apply
//! and the derived key is 128 bit. With `dwFlags = 0` the MD5 digest itself is
//! the key, which the plaintext below confirms.
//!
//! Two schedules exist:
//!
//! * whole-file envelopes (`SUPO`/`SAVS` class): `_dummy`, RC2, CBC with the
//!   provider's all-zero IV, PKCS#7, first 16 stored bytes masked. The recovered
//!   key `MD5(5f 00 64 00 75 00)` turns `environment.evs` back into a `SUPO`
//!   container carrying the `system.dat` body and a UTF-16 JSON payload.
//! * `data.dts` record payloads: RC4 keyed by the MD5 of the 16-byte body of
//!   `system.dat` (`SDAT` + `u32` version + 16 B). The decryptor at `0x495CB0`
//!   (`push -1`, `push [0x503270][0..16]`) is called from the media loaders and
//!   turns each payload into PNG, JPEG, MPEG audio or font bytes; the part
//!   lengths of a record line up exactly with those media blobs.
//! * the `data.dts` data section after the store run: RC4 keyed by the name
//!   literal `_dynamic` (`CreateKey(selector = -1, name = "_dynamic")` at
//!   `0x45CD93`..`0x45CDCA`), one keystream over the whole region.
//!
//! All three key materials ship with the game, so none depends on runtime-only
//! state.

use anyhow::{Context, Result, anyhow, bail};
use cbc::cipher::{BlockModeDecrypt, KeyIvInit, block_padding::Pkcs7};
use md5::{Digest, Md5};
use rc4::{KeyInit as _, StreamCipher};

/// `PROV_RSA_FULL`, the provider type acquired at `game.exe` 0x4912D5.
pub const PROV_RSA_FULL: u32 = 1;
/// `CRYPT_VERIFYCONTEXT`, the flags of the same call.
pub const CRYPT_SILENT_VERIFYCONTEXT: u32 = 0xF000_0000;
/// `CALG_MD5`, the hash created at `game.exe` 0x491337 / 0x4913C9.
pub const CALG_MD5: u32 = 0x8003;
/// `CALG_RC2`, selected when the algorithm selector is not `-1` (0x49135C).
pub const CALG_RC2: u32 = 0x6602;
/// `CALG_RC4`, selected when the algorithm selector is `-1` (0x491367).
pub const CALG_RC4: u32 = 0x6801;
/// Block size of the block-cipher branch, in bytes.
pub const RC2_BLOCK: usize = 8;
/// Derived key length in bytes (128 bit).
pub const KEY_LEN: usize = 16;
/// The all-zero IV the provider leaves in place (`CryptDecrypt(..., 0, ...)`).
pub const ZERO_IV: [u8; RC2_BLOCK] = [0u8; RC2_BLOCK];
/// Mask of the whole-file envelope path at `game.exe` 0x495B3C.
pub const MASK_A: [u8; 16] = [
    0x54, 0x94, 0xC1, 0x58, 0xF4, 0x4C, 0x92, 0x1B, 0xAD, 0xE0, 0x9E, 0x3A, 0x49, 0xD1, 0xC9, 0x92,
];
/// Mask of the second envelope path at `game.exe` 0x495C10 (byte 12 differs).
pub const MASK_B: [u8; 16] = [
    0x54, 0x94, 0xC1, 0x58, 0xF4, 0x4C, 0x92, 0x1B, 0xAD, 0xE0, 0x9E, 0x3A, 0x48, 0xD1, 0xC9, 0x92,
];
/// Material actually hashed for the engine envelopes: the first six bytes of the
/// UTF-16 literal `_dummy` (`lstrlenW` returns characters, `CryptHashData` takes
/// bytes, so only half of the literal is hashed).
pub const MATERIAL_DUMMY: [u8; 6] = [0x5F, 0x00, 0x64, 0x00, 0x75, 0x00];
/// Material hashed for the data section: the first eight bytes of the UTF-16
/// literal `_dynamic` (VA `0x4DC6E4`), under the same rule as
/// [`MATERIAL_DUMMY`]. The digest is `004e8ec9234705fbaeb7452cab2e70e5`.
pub const MATERIAL_DYNAMIC: [u8; 8] = [0x5F, 0x00, 0x64, 0x00, 0x79, 0x00, 0x6E, 0x00];
/// Magic of the file whose body keys every `data.dts` record payload.
pub const SYSTEM_MAGIC: [u8; 4] = *b"SDAT";

/// Symmetric algorithm the selector resolves to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyAlg {
    /// `CALG_RC2`, 8-byte blocks, CBC with the provider's all-zero IV.
    Rc2,
    /// `CALG_RC4`, a stream cipher: every buffer restarts the keystream.
    Rc4,
}

impl KeyAlg {
    /// Resolve the selector `game.exe` passes to `CryptDeriveKey` (0x491358).
    pub fn from_selector(selector: i32) -> Self {
        if selector == -1 {
            KeyAlg::Rc4
        } else {
            KeyAlg::Rc2
        }
    }

    /// `ALG_ID` the selector resolves to.
    pub fn alg_id(self) -> u32 {
        match self {
            KeyAlg::Rc2 => CALG_RC2,
            KeyAlg::Rc4 => CALG_RC4,
        }
    }
}

/// A derived key plus the header mask of the class it belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeySchedule {
    /// Algorithm the selector resolved to.
    pub alg: KeyAlg,
    /// `MD5(material)`, used verbatim as the key (128 bit).
    pub key: [u8; KEY_LEN],
    /// Mask applied to the first 16 stored bytes; the record class has none.
    pub mask: Option<[u8; 16]>,
}

impl KeySchedule {
    /// Lowercase hex of the derived key, for evidence logging.
    pub fn key_hex(&self) -> String {
        self.key.iter().map(|byte| format!("{byte:02x}")).collect()
    }
}

/// Derive a key the way `CryptDeriveKey(hProv, alg, MD5(material), 0, &hKey)`
/// does: the digest *is* the 128-bit key.
pub fn derive(material: &[u8], alg: KeyAlg, mask: Option<[u8; 16]>) -> KeySchedule {
    let mut hasher = Md5::new();
    hasher.update(material);
    let digest = hasher.finalize();
    let mut key = [0u8; KEY_LEN];
    key.copy_from_slice(&digest);
    KeySchedule { alg, key, mask }
}

/// Derive the schedule of the engine's whole-file envelopes (`_dummy`, RC2).
pub fn derive_envelope_schedule() -> KeySchedule {
    derive(&MATERIAL_DUMMY, KeyAlg::Rc2, Some(MASK_A))
}

/// Extract the key material of [`derive_record_schedule`] from `system.dat`.
///
/// `system.dat` is `SDAT` + `u32` version + a 16-byte body; the loader at
/// `game.exe` 0x45D060 reads the body and checks it against an in-binary
/// constant. The body is the material the record decryptor hashes, so it travels
/// with the game and never has to be recovered from runtime state.
pub fn record_material(system_dat: &[u8]) -> Result<[u8; KEY_LEN]> {
    if system_dat.len() != 4 + 4 + KEY_LEN {
        bail!(
            "crypto: system.dat is {} bytes (expected {}: SDAT + version + {KEY_LEN}-byte body)",
            system_dat.len(),
            8 + KEY_LEN
        );
    }
    if system_dat[0..4] != SYSTEM_MAGIC {
        bail!(
            "crypto: system.dat magic {:02x?} is not SDAT",
            &system_dat[0..4]
        );
    }
    let mut body = [0u8; KEY_LEN];
    body.copy_from_slice(&system_dat[8..8 + KEY_LEN]);
    Ok(body)
}

/// Derive the schedule of the `data.dts` record payloads (RC4, no mask).
pub fn derive_record_schedule(material: &[u8]) -> KeySchedule {
    derive(material, KeyAlg::Rc4, None)
}

/// Derive the schedule of the `data.dts` data section (`_dynamic`, RC4, no mask).
///
/// The native reader decrypts that whole region in one `CryptDecrypt` under a key
/// created from the name literal, with the selector `-1` that resolves to RC4
/// (`0x45CD93`..`0x45CDCA`), so a section is one keystream from its first byte.
pub fn derive_data_schedule() -> KeySchedule {
    derive(&MATERIAL_DYNAMIC, KeyAlg::Rc4, None)
}

/// Apply an envelope mask to the first 16 bytes of a buffer (self-inverse).
///
/// Returns `false` when the buffer is shorter than one mask, leaving it untouched.
pub fn unmask_first_block(bytes: &mut [u8], mask: &[u8; 16]) -> bool {
    if bytes.len() < mask.len() {
        return false;
    }
    for (byte, key) in bytes.iter_mut().zip(mask.iter()) {
        *byte ^= *key;
    }
    true
}

/// Decrypt one stored buffer with `schedule`.
///
/// `stored` is the on-disk form: the envelope class masks its first 16 bytes,
/// the record class does not. RC2 payloads are PKCS#7 padded; RC4 payloads are a
/// plain keystream over the exact stored length.
pub fn decrypt(schedule: &KeySchedule, stored: &[u8]) -> Result<Vec<u8>> {
    let mut bytes = stored.to_vec();
    if let Some(mask) = &schedule.mask {
        if !unmask_first_block(&mut bytes, mask) {
            bail!(
                "crypto: payload of {} bytes is shorter than one mask block",
                bytes.len()
            );
        }
    }
    match schedule.alg {
        KeyAlg::Rc2 => {
            if bytes.len() % RC2_BLOCK != 0 {
                bail!(
                    "crypto: payload length {} is not a multiple of the {RC2_BLOCK}-byte RC2 block",
                    bytes.len()
                );
            }
            let decryptor = cbc::Decryptor::<rc2::Rc2>::new_from_slices(&schedule.key, &ZERO_IV)
                .map_err(|_| anyhow!("crypto: RC2 key or IV length rejected"))?;
            let mut buffer = bytes;
            let plain_len = {
                let plain = decryptor
                    .decrypt_padded::<Pkcs7>(&mut buffer)
                    .map_err(|_| anyhow!("crypto: RC2 payload is not CBC/PKCS#7"))?;
                plain.len()
            };
            buffer.truncate(plain_len);
            Ok(buffer)
        }
        KeyAlg::Rc4 => {
            let mut cipher = rc4::Rc4::new_from_slice(&schedule.key)
                .map_err(|_| anyhow!("crypto: RC4 key length rejected"))?;
            cipher.apply_keystream(&mut bytes);
            Ok(bytes)
        }
    }
}

/// Decrypt one `data.dts` record payload.
///
/// The call applies one keystream over the exact stored length. An
/// offset-indexed group record stores several parts and the game encrypted each
/// part separately, so a caller that carries part lengths must call this once
/// per part ([`crate::archive::sdts::read_group_parts`]); one call over the
/// concatenated payload is only the stored form of a single-part record.
pub fn decrypt_record(schedule: &KeySchedule, payload: &[u8]) -> Result<Vec<u8>> {
    if schedule.alg != KeyAlg::Rc4 || schedule.mask.is_some() {
        bail!(
            "crypto: record payloads need the RC4 record schedule (got {:?}, mask {})",
            schedule.alg,
            schedule.mask.is_some()
        );
    }
    decrypt(schedule, payload).context("crypto: record payload")
}
