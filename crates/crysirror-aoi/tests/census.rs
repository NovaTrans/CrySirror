//! Fixture-driven tests for the read-only census.
//!
//! Every byte used here is synthesized in the test: no game data is stored in
//! the repository. The fixture is a minimal VFS holding one BOX8 container
//! with one `AOIEV8` script, which exercises the header readers, the XOR 0x5F
//! decryption and the instruction segmentation together.

use std::fs;
use std::path::PathBuf;

use crysirror_aoi::census::{BOX8_XOR_KEY, SCRIPT_MAGIC, census, require_game_dir};

/// Code section: `06` (no operand), `30` + tagged immediate 5, `02` + u32 0.
const CODE: [u8; 12] = [
    0x06, 0x30, 0x10, 0x05, 0x00, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00, 0x00,
];

fn put_u16(out: &mut Vec<u8>, value: u16) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn put_u32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn script_body() -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(SCRIPT_MAGIC);
    put_u32(&mut out, CODE.len() as u32);
    put_u32(&mut out, 1);
    out.extend_from_slice(&CODE);
    out.extend_from_slice(b"hi\0");
    out
}

fn box_body() -> Vec<u8> {
    let script: Vec<u8> = script_body()
        .iter()
        .map(|byte| byte ^ BOX8_XOR_KEY)
        .collect();
    let mut out = Vec::new();
    out.extend_from_slice(b"AOIBOX8\0");
    put_u32(&mut out, 1);
    out.extend_from_slice(&[0u8; 4]);
    let mut name = [0u8; 16];
    name[..5].copy_from_slice(b"t.txt");
    out.extend_from_slice(&name);
    put_u32(&mut out, 40);
    put_u32(&mut out, script.len() as u32);
    out.extend_from_slice(&script);
    out
}

fn vfs_body() -> Vec<u8> {
    let payload = box_body();
    let mut out = Vec::new();
    out.extend_from_slice(b"VF");
    put_u16(&mut out, 0x0101);
    put_u16(&mut out, 1);
    put_u16(&mut out, 32);
    put_u32(&mut out, 32);
    put_u32(&mut out, 0);
    let mut name = [0u8; 19];
    name[..5].copy_from_slice(b"t.box");
    out.extend_from_slice(&name);
    put_u32(&mut out, 48);
    put_u32(&mut out, payload.len() as u32);
    put_u32(&mut out, payload.len() as u32);
    out.push(0);
    out.extend_from_slice(&payload);
    let len = out.len() as u32;
    out[12..16].copy_from_slice(&len.to_le_bytes());
    out
}

fn fixture_dir() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("crysirror-aoi-census-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create fixture directory");
    dir
}

#[test]
fn test_census_reads_synthetic_vfs_and_box() {
    let dir = fixture_dir();
    let archive = vfs_body();
    fs::write(dir.join("test.vfs"), &archive).expect("write fixture archive");

    let census = census(&dir).expect("census over the fixture");
    fs::remove_dir_all(&dir).ok();

    assert_eq!(census.vfs_archives, 1);
    assert_eq!(census.vfs_entries, 1);
    assert_eq!(census.vfs_len_mismatch, 0);
    assert_eq!(census.boxes, 1);
    assert_eq!(census.box_entries, 1);
    assert_eq!(census.box_scripts, 1);
    assert_eq!(census.script_magic_ok, 1);
    assert_eq!(census.script_magic_other, 0);
    assert_eq!(census.script_string_mismatch, 0);
    assert_eq!(census.script_strings, 1);
    assert_eq!(census.unsegmented_scripts, 0);
    assert_eq!(census.instruction_units, 3);
    assert_eq!(census.opcode_units.get(&0x06), Some(&1));
    assert_eq!(census.opcode_units.get(&0x30), Some(&1));
    assert_eq!(census.opcode_units.get(&0x02), Some(&1));
    assert_eq!(census.entry_ext.get("box"), Some(&1));

    // The stored entry body is ciphertext: the XOR step really ran.
    assert_ne!(archive[88], b'A');
    assert_eq!(b'A' ^ archive[88], BOX8_XOR_KEY);

    let report = census.report();
    assert!(report.contains("vfs_archives=1"), "{report}");
    assert!(report.contains("box_scripts=1"), "{report}");
    assert!(report.contains("opcode_30=1"), "{report}");
}

#[test]
fn test_census_requires_game_dir_env() {
    let error = require_game_dir(None).expect_err("missing variable must fail");
    let text = format!("{error}");
    assert!(text.contains("AOI_CENSUS_GAME"), "{text}");
}
