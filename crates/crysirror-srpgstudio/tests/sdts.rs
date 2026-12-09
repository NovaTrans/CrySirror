//! `SDTS` container tests. Every fixture is hand-built bytes; no game data is
//! read or stored here.

use std::ffi::OsString;
use std::io::Cursor;
use std::path::PathBuf;

use crysirror_srpgstudio::archive::sdts::{
    DATA_BASE, GROUP_TABLE_LEN, GROUP_TABLE_OFFSET, HEADER_LEN, MAGIC, NAME_LENGTH_OFFSET, Record,
    RecordState, VERSION, read_group, read_header, read_record, read_store, read_store_run,
};
use crysirror_srpgstudio::census::require_game_dir;
use crysirror_srpgstudio::crypto::{derive_envelope_schedule, derive_record_schedule};

fn utf16z(text: &str) -> Vec<u8> {
    let mut bytes: Vec<u8> = text
        .encode_utf16()
        .flat_map(|unit| unit.to_le_bytes())
        .collect();
    bytes.extend_from_slice(&[0, 0]);
    bytes
}

fn store(records: &[(&str, &[u8])]) -> Vec<u8> {
    let mut bytes = (records.len() as u32).to_le_bytes().to_vec();
    for (name, data) in records {
        let name = utf16z(name);
        bytes.extend_from_slice(&(name.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&name);
        bytes.extend_from_slice(&(data.len() as u32).to_le_bytes());
        bytes.extend_from_slice(data);
    }
    bytes
}

/// Point the header's store-run end at the current length of `bytes`.
fn with_payload_end(mut bytes: Vec<u8>) -> Vec<u8> {
    let end = (bytes.len() as u64 - DATA_BASE) as u32;
    bytes[0x14..0x18].copy_from_slice(&end.to_le_bytes());
    bytes
}

/// Header with the given absolute group starts, padded to `HEADER_LEN`.
fn header(groups: &[u64], name: &str) -> Vec<u8> {
    let mut bytes = vec![0u8; HEADER_LEN as usize];
    bytes[0..4].copy_from_slice(&MAGIC);
    bytes[4..8].copy_from_slice(&VERSION.to_le_bytes());
    bytes[0x08..0x0C].copy_from_slice(&0x524u32.to_le_bytes());
    // The `u32` at 0x14 is the end of the store run, relative to DATA_BASE.
    bytes[0x14..0x18].copy_from_slice(&((HEADER_LEN - DATA_BASE) as u32).to_le_bytes());
    for index in 0..GROUP_TABLE_LEN {
        let start = groups
            .get(index)
            .copied()
            .or_else(|| groups.last().copied())
            .unwrap_or(HEADER_LEN);
        let relative = (start - DATA_BASE) as u32;
        let at = GROUP_TABLE_OFFSET as usize + index * 4;
        bytes[at..at + 4].copy_from_slice(&relative.to_le_bytes());
    }
    let name = utf16z(name);
    bytes[NAME_LENGTH_OFFSET as usize..NAME_LENGTH_OFFSET as usize + 4]
        .copy_from_slice(&(name.len() as u32).to_le_bytes());
    bytes[0xF4..0xF4 + name.len()].copy_from_slice(&name);
    bytes
}

/// Two name-indexed stores back to back after the header.
fn two_store_fixture() -> Vec<u8> {
    let first = store(&[
        (
            "base\\base-top.js",
            b"\x0d\x00\x0a\x00if (!Array.indexOf) {",
        ),
        ("base\\base-main.js", b"var root = root;"),
    ]);
    let second = store(&[(
        "CursorEx\\\u{30ab}\u{30fc}\u{30bd}\u{30eb}.png",
        b"\x89PNG\r\n\x1a\n",
    )]);
    let first_at = HEADER_LEN;
    let second_at = HEADER_LEN + first.len() as u64;
    let mut bytes = header(&[first_at, second_at], "genndai32W");
    bytes.extend_from_slice(&first);
    bytes.extend_from_slice(&second);
    with_payload_end(bytes)
}

#[test]
fn test_sdts_header_rejects_wrong_magic_and_version() {
    let mut bad_magic = header(&[HEADER_LEN], "genndai32W");
    bad_magic[0..4].copy_from_slice(b"SDTQ");
    let error = read_header(&mut Cursor::new(bad_magic)).expect_err("magic must be rejected");
    assert!(error.to_string().contains("magic"), "{error}");

    let mut bad_version = header(&[HEADER_LEN], "genndai32W");
    bad_version[4..8].copy_from_slice(&2u32.to_le_bytes());
    let error = read_header(&mut Cursor::new(bad_version)).expect_err("version must be rejected");
    assert!(error.to_string().contains("version"), "{error}");
    assert!(!error.to_string().contains("partial"), "{error}");
}

#[test]
fn srpg_sdts_bad_magic_or_version_rejected() {
    let mut bad_magic = header(&[HEADER_LEN], "genndai32W");
    bad_magic[0..4].copy_from_slice(b"SDTQ");
    assert!(read_header(&mut Cursor::new(bad_magic)).is_err());

    let mut bad_version = header(&[HEADER_LEN], "genndai32W");
    bad_version[4..8].copy_from_slice(&3u32.to_le_bytes());
    assert!(read_header(&mut Cursor::new(bad_version)).is_err());

    let parsed = read_header(&mut Cursor::new(header(&[HEADER_LEN], "genndai32W")))
        .expect("valid header parses");
    assert_eq!(parsed.version, VERSION);
    assert_eq!(parsed.name, "genndai32W");
    assert_eq!(parsed.tag, 0x524);
}

#[test]
fn test_sdts_store_walk_aligns_to_next_store() {
    let bytes = two_store_fixture();
    let mut reader = Cursor::new(bytes.clone());
    let parsed = read_header(&mut reader).expect("header");
    assert_eq!(parsed.groups.len(), GROUP_TABLE_LEN);

    let first = read_store(&mut reader, parsed.groups[0]).expect("first store");
    let expected_second = parsed.groups[0]
        + store(&[
            (
                "base\\base-top.js",
                b"\x0d\x00\x0a\x00if (!Array.indexOf) {",
            ),
            ("base\\base-main.js", b"var root = root;"),
        ])
        .len() as u64;
    assert_eq!(first.end, expected_second);
    assert_eq!(parsed.groups[1], first.end);

    let second = read_store(&mut reader, first.end).expect("second store");
    assert_eq!(second.end as usize, bytes.len());
    assert_eq!(
        second.records[0].name,
        "CursorEx\\\u{30ab}\u{30fc}\u{30bd}\u{30eb}.png"
    );

    let stores = read_store_run(&mut reader, parsed.groups[0], bytes.len() as u64).expect("run");
    assert_eq!(stores.len(), 2);
    assert_eq!(stores[0].records.len(), 2);
    assert_eq!(stores[1].records.len(), 1);
}

#[test]
fn srpg_sdts_walks_store_to_exact_end() {
    let bytes = two_store_fixture();
    let mut reader = Cursor::new(bytes.clone());
    let parsed = read_header(&mut reader).expect("header");
    assert_eq!(parsed.groups[0], HEADER_LEN);
    let stores = read_store_run(&mut reader, parsed.groups[0], bytes.len() as u64).expect("walk");

    assert_eq!(stores.len(), 2);
    assert_eq!(stores[0].records[0].name, "base\\base-top.js");
    assert_eq!(stores[0].records[1].name, "base\\base-main.js");
    let payload = read_record(&mut reader, &stores[0].records[1], None).expect("plain record");
    assert_eq!(payload, b"var root = root;");
    assert_eq!(stores[1].offset, stores[0].end);

    // A run that stops inside the last record is a named alignment error.
    let truncated = bytes.len() as u64 - 1;
    let error = read_store_run(&mut reader, HEADER_LEN, truncated).expect_err("must not align");
    assert!(error.to_string().contains("overran"), "{error}");
}

#[test]
fn srpg_sdts_reads_store_and_decrypts_record() {
    // Record payloads are one RC4 keystream over the whole payload, keyed by the
    // MD5 of 16 bytes of key material. This ciphertext was produced offline from
    // the recovered parameters with synthetic material over a synthetic PNG
    // prefix, so both sides are synthetic.
    const MATERIAL: &[u8; 16] = b"srpg-fixture-k00";
    const STORED: &str = "84b3be151c40f1098db0e5469dc613ddc4d081ebf7a1edae80cc2669fb";
    const PLAINTEXT: &[u8] =
        b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR\x00\x00\x00\x10\x00\x00\x00\x10\x08\x03\x00\x00\x00";

    let stored: Vec<u8> = (0..STORED.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&STORED[at..at + 2], 16).expect("hex"))
        .collect();
    let bytes = {
        let mut bytes = header(&[HEADER_LEN], "genndai32W");
        bytes.extend_from_slice(&store(&[("secret.png", &stored)]));
        with_payload_end(bytes)
    };
    let mut reader = Cursor::new(bytes);
    let parsed = read_header(&mut reader).expect("header");
    let store = read_store(&mut reader, parsed.groups[0]).expect("store");
    let record = &store.records[0];

    // The container itself is state-free: a plain read returns the stored bytes.
    assert_eq!(
        read_record(&mut reader, record, None).expect("stored"),
        stored
    );

    // Marked as a keyed record, the same bytes decrypt to the known plaintext.
    let encrypted = Record {
        name: record.name.clone(),
        offset: record.offset,
        len: record.len,
        state: RecordState::Encrypted,
    };
    let schedule = derive_record_schedule(MATERIAL);
    let plain = read_record(&mut reader, &encrypted, Some(&schedule)).expect("decrypts");
    assert_eq!(plain, PLAINTEXT);
}

#[test]
fn srpg_sdts_falsified_key_reports_named_error() {
    // A key that cannot apply reports a name, never the stored bytes: the wrong
    // algorithm is refused outright, a missing schedule is a named stop, and an
    // unestablished payload form is refused as well.
    let (bytes, end) = group_fixture();
    let mut reader = Cursor::new(bytes);
    let group = read_group(&mut reader, 0, end).expect("group");
    let bulk = group.records[0].as_record();
    assert_eq!(bulk.state, RecordState::Encrypted);

    let envelope = derive_envelope_schedule();
    let error = read_record(&mut reader, &bulk, Some(&envelope)).expect_err("wrong schedule");
    let text = error.to_string();
    assert!(text.contains("RC4 record schedule"), "{text}");
    assert!(text.contains(bulk.name.as_str()), "{text}");

    let error = read_record(&mut reader, &bulk, None).expect_err("no schedule");
    assert!(error.to_string().contains(bulk.name.as_str()), "{error}");

    let opaque = Record {
        state: RecordState::Opaque,
        ..bulk.clone()
    };
    let error = read_record(
        &mut reader,
        &opaque,
        Some(&derive_record_schedule(&[0u8; 16])),
    )
    .expect_err("opaque stops");
    assert!(
        error.to_string().contains("no established transform"),
        "{error}"
    );
}

#[test]
fn srpg_census_requires_game_dir_env() {
    let error = require_game_dir(None).expect_err("unset variable must fail");
    assert!(error.to_string().contains("SRPG_CENSUS_GAME"), "{error}");

    let error = require_game_dir(Some(OsString::new())).expect_err("empty variable must fail");
    assert!(error.to_string().contains("SRPG_CENSUS_GAME"), "{error}");

    let dir = require_game_dir(Some(OsString::from("/nonexistent/game")))
        .expect("a set variable resolves");
    assert_eq!(dir, PathBuf::from("/nonexistent/game"));
}

#[test]
fn srpg_sdts_reopen_is_consistent() {
    let bytes = two_store_fixture();
    let mut reader = Cursor::new(bytes);
    let parsed = read_header(&mut reader).expect("header");
    let store = read_store(&mut reader, parsed.groups[0]).expect("store");
    let first = read_record(&mut reader, &store.records[0], None).expect("first read");
    let second = read_record(&mut reader, &store.records[0], None).expect("second read");
    assert_eq!(first, second);
    assert_eq!(first, b"\x0d\x00\x0a\x00if (!Array.indexOf) {");
}

/// The bulk form: offset-indexed groups with plaintext names and keyed payloads.
fn group_fixture() -> (Vec<u8>, u64) {
    let parts: [&[u32]; 2] = [&[2597, 1486, 0, 1446], &[2756, 2756, 0, 1532]];
    let names = ["\u{9ed2}\u{5343}\u{4ee3}\u{5b50}", "\u{9ce5}\u{578b}"];
    let mut records: Vec<Vec<u8>> = Vec::new();
    for (index, (name, part)) in names.iter().zip(parts.iter()).enumerate() {
        let name = utf16z(name);
        let mut record = (name.len() as u32).to_le_bytes().to_vec();
        record.extend_from_slice(&name);
        record.extend_from_slice(&(index as u32).to_le_bytes());
        record.extend_from_slice(&0u32.to_le_bytes());
        record.extend_from_slice(&(part.len() as u32).to_le_bytes());
        for len in part.iter() {
            record.extend_from_slice(&len.to_le_bytes());
        }
        record.extend_from_slice(&vec![0xA5u8; part.iter().map(|&v| v as usize).sum()]);
        records.push(record);
    }
    let mut bytes = 2u32.to_le_bytes().to_vec();
    let mut offset = 4 + 2 * 4;
    for record in &records {
        bytes.extend_from_slice(&(offset as u32).to_le_bytes());
        offset += record.len() as u32;
    }
    for record in &records {
        bytes.extend_from_slice(record);
    }
    let end = bytes.len() as u64;
    (bytes, end)
}

#[test]
fn test_sdts_group_marks_payloads_encrypted() {
    let (bytes, end) = group_fixture();
    let mut reader = Cursor::new(bytes.clone());
    let group = read_group(&mut reader, 0, end).expect("group");
    assert_eq!(group.records.len(), 2);
    assert_eq!(group.records[0].name, "\u{9ed2}\u{5343}\u{4ee3}\u{5b50}");
    assert_eq!(group.records[0].index, 0);
    assert_eq!(group.records[0].parts, vec![2597, 1486, 0, 1446]);
    assert!(group.records[0].parts.iter().any(|len| len % 8 != 0));
    for record in &group.records {
        assert_eq!(record.state, RecordState::Encrypted);
        // Without a schedule the payload is never returned as if it were plain.
        let error = read_record(&mut reader, &record.as_record(), None).expect_err("no schedule");
        assert!(error.to_string().contains(record.name.as_str()), "{error}");
    }
    // Record 0 header: 4 name_len + 10 name bytes + 12 fixed words + 4 x 4 part lengths.
    assert_eq!(group.records[0].payload_offset, group.offset + 12 + 42);
    assert_eq!(
        group.records[0].payload_offset + group.records[0].payload_len,
        group.offset + 12 + 5571
    );
}

#[test]
fn test_sdts_group_index_must_increase() {
    let (bytes, end) = group_fixture();
    let mut broken = bytes.clone();
    broken[4..8].copy_from_slice(&9000u32.to_le_bytes());
    let mut reader = Cursor::new(broken);
    let error = read_group(&mut reader, 0, end).expect_err("descending index must be rejected");
    assert!(error.to_string().contains("not increasing"), "{error}");
}
