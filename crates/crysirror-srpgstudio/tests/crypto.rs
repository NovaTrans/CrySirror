//! Key-derivation tests: the recovered `CryptoAPI` parameters of `game.exe` 1.316.
//!
//! Two schedules are pinned here, both confirmed by structured plaintext rather
//! than by inspection: the whole-file envelope schedule (`_dummy`, RC2) and the
//! `data.dts` record schedule (RC4 keyed by the `system.dat` body).

use std::fs::File;
use std::path::PathBuf;

use crysirror_srpgstudio::archive::sdts::{GROUP_TABLE_LEN, read_group, read_header, read_record};
use crysirror_srpgstudio::census::GAME_DIR_ENV;
use crysirror_srpgstudio::crypto::{
    KeyAlg, MASK_A, MASK_B, MATERIAL_DUMMY, decrypt, decrypt_record, derive,
    derive_envelope_schedule, derive_record_schedule, record_material, unmask_first_block,
};

/// Stored form of `KAT_PLAINTEXT` under the envelope schedule, produced offline:
/// `openssl enc -rc2-128 -provider legacy -K 5d18…0428 -iv 000…0`, then the first
/// 16 bytes masked with [`MASK_A`].
const ENVELOPE_STORED: &str = "93e8e2203f1f2279ada6c008cd161a4b080527474d6b5edf";
const ENVELOPE_PLAINTEXT: &[u8] = b"sdts-fixture-0001";

/// One record payload under the recovered record schedule, produced offline from
/// synthetic material (`MD5(b"srpg-fixture-k00")`) over a synthetic PNG prefix.
const RECORD_MATERIAL: &[u8; 16] = b"srpg-fixture-k00";
const RECORD_STORED: &str = "84b3be151c40f1098db0e5469dc613ddc4d081ebf7a1edae80cc2669fb";
const RECORD_PLAINTEXT: &[u8] =
    b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR\x00\x00\x00\x10\x00\x00\x00\x10\x08\x03\x00\x00\x00";

fn hex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&text[at..at + 2], 16).expect("hex"))
        .collect()
}

#[test]
fn test_crypto_md5_matches_rfc1321_vectors() {
    // RFC 1321 appendix A.5: the digest is the derived key, so this pins the hash.
    assert_eq!(
        derive(b"", KeyAlg::Rc2, Some(MASK_A)).key_hex(),
        "d41d8cd98f00b204e9800998ecf8427e"
    );
    assert_eq!(
        derive(b"abc", KeyAlg::Rc2, Some(MASK_A)).key_hex(),
        "900150983cd24fb0d6963f7d28e17f72"
    );
    assert_eq!(
        derive(b"message digest", KeyAlg::Rc2, Some(MASK_A)).key_hex(),
        "f96b697d7cb7938d525a2f31aaf161d0"
    );
}

#[test]
fn test_crypto_dummy_material_derives_envelope_schedule() {
    // CryptHashData hashes lstrlenW("_dummy") = 6 *bytes* of the wide literal.
    assert_eq!(MATERIAL_DUMMY, [0x5F, 0x00, 0x64, 0x00, 0x75, 0x00]);
    let schedule = derive_envelope_schedule();
    assert_eq!(schedule.alg, KeyAlg::Rc2);
    assert_eq!(schedule.mask, Some(MASK_A));
    assert_eq!(schedule.key_hex(), "5d18c0f6b9d2b5f0decc1c54cac30428");
    // The two envelope masks differ in exactly one byte (game.exe 0x495B3C / 0x495C10).
    let differing: Vec<usize> = (0..16).filter(|&i| MASK_A[i] != MASK_B[i]).collect();
    assert_eq!(differing, vec![12]);
}

#[test]
fn test_crypto_selector_maps_to_algid() {
    // game.exe 0x491358: selector == -1 -> CALG_RC4, anything else -> CALG_RC2.
    assert_eq!(KeyAlg::from_selector(-1), KeyAlg::Rc4);
    assert_eq!(KeyAlg::from_selector(0), KeyAlg::Rc2);
    assert_eq!(KeyAlg::from_selector(2), KeyAlg::Rc2);
    assert_eq!(KeyAlg::Rc4.alg_id(), 0x6801);
    assert_eq!(KeyAlg::Rc2.alg_id(), 0x6602);
}

#[test]
fn test_crypto_mask_is_self_inverse_and_short_buffers_are_untouched() {
    let mut bytes = [0x5Au8; 20];
    let original = bytes;
    assert!(unmask_first_block(&mut bytes, &MASK_A));
    assert_ne!(bytes[..16], original[..16]);
    assert_eq!(bytes[16..], original[16..]);
    assert!(unmask_first_block(&mut bytes, &MASK_A));
    assert_eq!(bytes, original);
    let mut short = [0x11u8; 8];
    assert!(!unmask_first_block(&mut short, &MASK_A));
    assert_eq!(short, [0x11u8; 8]);
}

#[test]
fn test_crypto_envelope_round_trips_known_answer() {
    let schedule = derive_envelope_schedule();
    let plain = decrypt(&schedule, &hex(ENVELOPE_STORED)).expect("RC2-CBC envelope decrypts");
    assert_eq!(plain, ENVELOPE_PLAINTEXT);

    // A length that is not a whole number of RC2 blocks is reported, not guessed.
    let mut broken = hex(ENVELOPE_STORED);
    broken.push(0);
    let error = decrypt(&schedule, &broken).expect_err("unaligned envelope must fail");
    assert!(error.to_string().contains("RC2 block"), "{error}");
}

#[test]
fn test_crypto_record_schedule_round_trips_known_answer() {
    let schedule = derive_record_schedule(RECORD_MATERIAL);
    assert_eq!(schedule.alg, KeyAlg::Rc4);
    assert_eq!(schedule.mask, None);
    let plain = decrypt_record(&schedule, &hex(RECORD_STORED)).expect("record keystream");
    assert_eq!(plain, RECORD_PLAINTEXT);

    // The envelope schedule is refused for record payloads instead of guessing.
    let error = decrypt_record(&derive_envelope_schedule(), &hex(RECORD_STORED))
        .expect_err("envelope schedule must not apply");
    assert!(error.to_string().contains("RC4 record schedule"), "{error}");
}

#[test]
fn test_crypto_record_material_reads_sdat_body() {
    let mut system_dat = b"SDAT".to_vec();
    system_dat.extend_from_slice(&0u32.to_le_bytes());
    system_dat.extend_from_slice(RECORD_MATERIAL);
    assert_eq!(
        record_material(&system_dat).expect("SDAT body"),
        *RECORD_MATERIAL
    );

    let mut wrong_magic = system_dat.clone();
    wrong_magic[0..4].copy_from_slice(b"SDTS");
    assert!(record_material(&wrong_magic).is_err());
    assert!(record_material(&system_dat[..16]).is_err());
}

#[test]
fn sdts_crypto_record_key_decrypts_real_media() {
    let Ok(dir) = std::env::var(GAME_DIR_ENV) else {
        eprintln!("skip: {GAME_DIR_ENV} is not set");
        return;
    };
    let dir = PathBuf::from(dir);
    let system_dat = std::fs::read(dir.join("system.dat")).expect("read system.dat (read only)");
    let schedule = derive_record_schedule(&record_material(&system_dat).expect("SDAT body"));

    let mut file = File::open(dir.join("data.dts")).expect("open data.dts (read only)");
    let header = read_header(&mut file).expect("SDTS header");
    assert_eq!(header.version, 1);
    assert_eq!(header.name, "genndai32W");
    assert_eq!(header.groups.len(), GROUP_TABLE_LEN);

    let group = read_group(&mut file, header.groups[0], header.groups[1]).expect("first group");
    assert_eq!(group.records.len(), 161);
    let first = &group.records[0];
    assert_eq!(first.name, "\u{9ed2}\u{5343}\u{4ee3}\u{5b50}");
    assert_eq!(first.parts, vec![2597, 1486, 0, 1446]);

    let plain = read_record(&mut file, &first.as_record(), Some(&schedule)).expect("decrypts");
    let first_part = &plain[..first.parts[0] as usize];
    assert_eq!(&first_part[..8], b"\x89PNG\r\n\x1a\n");
    // The first part is one complete PNG: its IEND chunk ends exactly at the part
    // boundary, so one keystream covers the whole payload.
    assert_eq!(&first_part[first_part.len() - 8..], b"IEND\xae\x42\x60\x82");
}
