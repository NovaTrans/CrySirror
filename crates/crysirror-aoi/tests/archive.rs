//! Fixture-driven tests for mounting, BOX8 and `AOIEV8` splitting.
//!
//! Every byte is synthesized here: no game data enters the repository. The
//! fixture is one VFS holding one BOX8 container with one script, which is the
//! same shape the retail `box.vfs` uses.

use std::fs;
use std::path::PathBuf;

use crysirror_aoi::archive::{BoxArchive, Script, mount_archives};
use crysirror_aoi::census::{BOX8_XOR_KEY, SCRIPT_MAGIC};
use crysirror_core::state::ClientId;

/// `0x05` (advance), `0x07` + immediate 250 (wait 250 ms), `0x06`.
const CODE: [u8; 9] = [0x05, 0x07, 0x10, 0xfa, 0x00, 0x00, 0x00, 0x06, 0x06];
const STRINGS: [&[u8]; 2] = [b"title.iph", b"line one"];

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
    put_u32(&mut out, STRINGS.len() as u32);
    out.extend_from_slice(&CODE);
    for text in STRINGS {
        out.extend_from_slice(text);
        out.push(0);
    }
    out
}

fn box_body(store_plain: bool) -> Vec<u8> {
    let script: Vec<u8> = if store_plain {
        script_body()
    } else {
        script_body()
            .iter()
            .map(|byte| byte ^ BOX8_XOR_KEY)
            .collect()
    };
    let mut out = Vec::new();
    out.extend_from_slice(b"AOIBOX8\0");
    put_u32(&mut out, 1);
    out.extend_from_slice(&[0u8; 4]);
    let mut name = [0u8; 16];
    name[..6].copy_from_slice(b"t0.txt");
    out.extend_from_slice(&name);
    put_u32(&mut out, 40);
    put_u32(&mut out, script.len() as u32);
    out.extend_from_slice(&script);
    out
}

fn vfs_body(payload: &[u8]) -> Vec<u8> {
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
    out.truncate(48);
    out.extend_from_slice(payload);
    let len = out.len() as u32;
    out[12..16].copy_from_slice(&len.to_le_bytes());
    out
}

fn fixture_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "crysirror-aoi-archive-{tag}-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create fixture directory");
    dir
}

#[test]
fn test_mount_archives_lists_all_vfs_entries() {
    let dir = fixture_dir("mount");
    fs::write(dir.join("test.vfs"), vfs_body(&box_body(false))).expect("write fixture archive");

    let mount = mount_archives(&dir, ClientId(1)).expect("mount the fixture");
    fs::remove_dir_all(&dir).ok();

    assert_eq!(mount.archives(), 1);
    assert_eq!(mount.entries(), 1);
    assert_eq!(mount.boxes().len(), 1);
    assert_eq!(mount.scripts(), 1);

    let script = mount.script("t.box", "t0.txt").expect("open the script");
    assert_eq!(script.code.as_ref(), CODE.as_slice());
    assert_eq!(script.text(0).as_deref(), Some("title.iph"));
    assert_eq!(script.text(1).as_deref(), Some("line one"));
    // The BOX layer decrypted the body: a raw read still carries ciphertext.
    let raw = mount.read("t.box").expect("read the container");
    assert_eq!(raw[40] ^ BOX8_XOR_KEY, b'A');

    // The drawn asset name resolves through the shared VFS reader by storing
    // the same entry name; an unknown name fails visibly.
    let error = mount.read("missing.iph").expect_err("unknown name fails");
    assert!(format!("{error}").contains("missing.iph"), "{error}");
}

#[test]
fn test_script_with_wrong_string_count_fails_visibly() {
    let dir = fixture_dir("strings");
    let mut body = script_body();
    // Drop the second string without updating the declared count.
    body.truncate(body.len() - 9);
    fs::write(dir.join("test.vfs"), vfs_body(&box_body(false))).expect("write fixture archive");
    let mount = mount_archives(&dir, ClientId(1)).expect("mount the fixture");
    fs::remove_dir_all(&dir).ok();

    let error = Script::parse("t.box/t0.txt", &body).expect_err("count mismatch is rejected");
    let text = format!("{error}");
    assert!(text.contains("declares 2 strings"), "{text}");
    assert!(text.contains("heap holds 1"), "{text}");
    // The mounted fixture itself is still valid.
    assert!(mount.script("t.box", "t0.txt").is_ok());
}

#[test]
fn test_corrupt_box_index_rejected() {
    let mut body = box_body(true);
    body[8..12].copy_from_slice(&1_000_000u32.to_le_bytes());
    let error = BoxArchive::parse(std::sync::Arc::from(&body[..]))
        .expect_err("an out-of-range index is rejected");
    assert!(
        format!("{error}").contains("runs past the container"),
        "{error}"
    );

    // An entry whose stored range exceeds the container is rejected too.
    let mut body = box_body(true);
    let size_at = 16 + 16 + 4;
    body[size_at..size_at + 4].copy_from_slice(&0x1000u32.to_le_bytes());
    let error = BoxArchive::parse(std::sync::Arc::from(&body[..]))
        .expect_err("an out-of-range entry is rejected");
    assert!(format!("{error}").contains("past the container"), "{error}");
}
