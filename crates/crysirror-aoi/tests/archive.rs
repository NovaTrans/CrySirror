//! Fixture-driven tests for mounting, BOX8 and `AOIEV8` splitting.
//!
//! Every byte is synthesized here: no game data enters the repository. The
//! fixture is one VFS holding one BOX8 container with one script, which is the
//! same shape the retail `box.vfs` uses.

use std::fs;
use std::path::PathBuf;

use crysirror_aoi::archive::{BoxArchive, Script, mount_archives};
use crysirror_aoi::census::{BOX8_XOR_KEY, SCRIPT_MAGIC, require_game_dir};
use crysirror_core::state::ClientId;

const CLIENT: ClientId = ClientId(1);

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

    retail_copy();
}

/// The retail copy, when `AOI_CENSUS_GAME` points at it: measured denominators
/// and the deliberate refusal to resolve a name two archives both carry.
fn retail_copy() {
    let dir = match require_game_dir(std::env::var_os("AOI_CENSUS_GAME")) {
        Ok(dir) => dir,
        Err(error) => {
            eprintln!("{error}: skipping the retail-directory half");
            return;
        }
    };
    let mount = mount_archives(&dir, CLIENT).expect("mount the retail copy");
    eprintln!(
        "aoi archive: {} archives, {} rows, {} names, {} duplicated, {} boxes, {} scripts",
        mount.archives(),
        mount.rows(),
        mount.entries(),
        mount.duplicates(),
        mount.boxes().len(),
        mount.scripts()
    );
    assert_eq!(mount.archives(), 19);
    assert_eq!(mount.rows(), 10599);
    assert_eq!(mount.entries(), 10394);
    assert_eq!(mount.duplicates(), 205);
    assert_eq!(mount.boxes().len(), 40);
    assert_eq!(mount.scripts(), 352);

    // `etc.vfs` and `ev.vfs` both carry `ev001a0.iph` with different bodies;
    // which mount the native loader prefers is not established, so the lookup
    // refuses to pick one and the caller names the archive.
    let error = mount
        .read("ev001a0.iph")
        .expect_err("a duplicated name has no established precedence");
    let text = format!("{error}");
    assert!(text.contains("etc.vfs"), "{text}");
    assert!(text.contains("ev.vfs"), "{text}");
    assert!(mount.read_in("etc.vfs", "ev001a0.iph").is_ok());
    assert!(mount.read_in("ev.vfs", "ev001a0.iph").is_ok());
    assert!(mount.read_in("box.vfs", "ev001a0.iph").is_err());
}

/// A truncated entry must be reported by archive *and* entry name, and no
/// truncated body may be mounted.
#[test]
fn test_truncated_vfs_entry_reports_names() {
    let dir = fixture_dir("truncated");
    let mut body = vfs_body(&box_body(false));
    // The header keeps declaring the original length: the file lost 8 bytes of
    // its only entry, so `t.box` now ends past the end of the file.
    body.truncate(body.len() - 8);
    fs::write(dir.join("test.vfs"), &body).expect("write the truncated archive");

    let error = match mount_archives(&dir, ClientId(1)) {
        Ok(_) => panic!("a truncated entry must not mount"),
        Err(error) => error,
    };
    fs::remove_dir_all(&dir).ok();

    let text = format!("{error}");
    assert!(text.contains("test.vfs"), "{text}");
    assert!(text.contains("t.box"), "{text}");
    assert!(text.contains("past the"), "{text}");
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

/// `open` must undo the body XOR: the decrypted bytes are the stored payload
/// and start with the `AOIEV8` magic.
#[test]
fn test_box8_script_decrypts_to_aoiev8_header() {
    let plain = script_body();
    let container = box_body(false);
    const BODY_AT: usize = 40;
    assert_ne!(
        &container[BODY_AT..BODY_AT + SCRIPT_MAGIC.len()],
        SCRIPT_MAGIC.as_slice(),
        "the fixture body must be ciphertext"
    );

    let archive = BoxArchive::parse(std::sync::Arc::from(&container[..]))
        .expect("parse the synthetic BOX8 header");
    let opened = archive.open("t0.txt").expect("open the XORed entry");
    assert!(opened.starts_with(SCRIPT_MAGIC.as_slice()), "{opened:x?}");
    assert_eq!(opened, plain, "the decrypted body is the stored payload");
    // The index names are plaintext in the retail containers, so lookup is
    // case-insensitive rather than XOR-decoded.
    assert_eq!(
        archive.open("T0.TXT").expect("case-insensitive lookup"),
        plain
    );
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

    // Version domain: anything other than `AOIBOX8\0` is not this profile.
    let mut body = box_body(true);
    body[..8].copy_from_slice(b"AOIBOX6\0");
    let error = BoxArchive::parse(std::sync::Arc::from(&body[..]))
        .expect_err("a foreign BOX version is rejected");
    assert!(format!("{error}").contains("AOIBOX8"), "{error}");
}
