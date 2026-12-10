// SPDX-License-Identifier: MPL-2.0
//! `SRTS` pool and `SDAT` envelope tests. Fixtures are synthesised here; the
//! game copy is only reached through `SRPG_GAME_DIR` (read-only) and its bytes
//! never enter the repository.

use crysirror_image::{DecoderRegistry, ImageSurface, encode_png_uncompressed};
use crysirror_srpgstudio::archive::sdat::{self, DIGEST_LEN as SDAT_BODY_LEN};
use crysirror_srpgstudio::archive::srts::{self, MediaKind, POOL_COUNT, PoolSet, ResourceRef};
use crysirror_srpgstudio::media;
use std::path::PathBuf;

/// Header prefix the parser requires before the first pool table.
const HEADER: usize = 0x90;

fn two_by_two_png() -> Vec<u8> {
    let surface = ImageSurface {
        width: 2,
        height: 2,
        rgba: vec![
            0x10, 0x20, 0x30, 0xFF, 0x40, 0x50, 0x60, 0xFF, 0x70, 0x80, 0x90, 0xFF, 0xA0, 0xB0,
            0xC0, 0xFF,
        ],
    };
    encode_png_uncompressed(&surface).expect("encode synthetic PNG")
}

/// One structural Ogg page. A real Vorbis stream is exercised on the game copy.
fn ogg_page() -> Vec<u8> {
    let mut page = Vec::new();
    page.extend_from_slice(b"OggS");
    page.push(0); // stream structure version
    page.push(0x02); // beginning of stream
    page.extend_from_slice(&0u64.to_le_bytes()); // granule position
    page.extend_from_slice(&1u32.to_le_bytes()); // serial
    page.extend_from_slice(&0u32.to_le_bytes()); // page sequence
    page.extend_from_slice(&0u32.to_le_bytes()); // page checksum
    page.push(1); // one segment
    page.push(4); // segment length
    page.extend_from_slice(&[0x01, 0x76, 0x6F, 0x72]);
    page
}

fn push_name(out: &mut Vec<u8>, name: &str) {
    let units: Vec<u16> = name.encode_utf16().collect();
    out.extend_from_slice(&((units.len() as u32 + 1) * 2).to_le_bytes());
    for unit in units {
        out.extend_from_slice(&unit.to_le_bytes());
    }
    out.extend_from_slice(&0u16.to_le_bytes());
}

fn push_record(out: &mut Vec<u8>, name: &str, id: u32, parts: &[Vec<u8>]) {
    push_name(out, name);
    out.extend_from_slice(&id.to_le_bytes()); // the record's own id word
    out.extend_from_slice(&0u32.to_le_bytes()); // flag word, meaning open
    out.extend_from_slice(&(parts.len() as u16).to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    for part in parts {
        out.extend_from_slice(&(part.len() as u32).to_le_bytes());
    }
    for part in parts {
        out.extend_from_slice(part);
    }
}

/// Minimal v10 pool: one two-record pool in set A slot 0, every other slot
/// pointing at an empty table.
fn pool_fixture() -> Vec<u8> {
    let mut records = Vec::new();
    let first_len = {
        let mut one = Vec::new();
        push_record(&mut one, "sheet_outdoor", 0, &[two_by_two_png()]);
        let len = one.len() as u32;
        records.extend_from_slice(&one);
        len
    };
    push_record(&mut records, "cursor_sheet", 30, &[ogg_page()]);

    let mut bytes = vec![0u8; HEADER];
    bytes[..4].copy_from_slice(b"SRTS");
    bytes[4..8].copy_from_slice(&10u32.to_le_bytes());

    let table = bytes.len() as u32;
    bytes.extend_from_slice(&2u32.to_le_bytes()); // record count
    bytes.extend_from_slice(&(2 * 4 + 4u32).to_le_bytes()); // first record follows the table
    bytes.extend_from_slice(&(2 * 4 + 4u32 + first_len).to_le_bytes());
    bytes.extend_from_slice(&records);
    let empty = bytes.len() as u32;
    bytes.extend_from_slice(&0u32.to_le_bytes());

    for set in PoolSet::ALL {
        for slot in 0..set.slots() {
            let field = set.header_offset() + 4 * usize::from(slot);
            let target = if set == PoolSet::A && slot == 0 {
                table
            } else {
                empty
            };
            bytes[field..field + 4].copy_from_slice(&target.to_le_bytes());
        }
    }
    let logical = bytes.len() as u32;
    bytes[8..12].copy_from_slice(&logical.to_le_bytes());
    bytes
}

fn divisions(pool: &srts::Srts<'_>, kind: MediaKind) -> usize {
    pool.records()
        .iter()
        .flat_map(|record| &record.parts)
        .filter(|part| part.kind == kind)
        .count()
}

/// First division of `kind` in file order, the way a caller addresses a pool.
fn first_of(pool: &srts::Srts<'_>, kind: MediaKind) -> ResourceRef {
    *pool
        .records()
        .iter()
        .flat_map(|record| &record.parts)
        .find(|part| part.kind == kind)
        .unwrap_or_else(|| panic!("fixture has no {} division", kind.label()))
}

#[test]
fn srpg_rts_index_locates_synthetic_resource() {
    let bytes = pool_fixture();
    let pool = srts::parse(&bytes).expect("parse synthetic SRTS");
    assert_eq!(pool.logical_size() as usize, bytes.len());
    assert_eq!(pool.pools().len(), POOL_COUNT);
    assert_eq!(pool.records().len(), 2);
    assert_eq!(pool.pools()[0].set, PoolSet::A);
    assert_eq!(pool.pools()[0].slot, 0);
    assert_eq!(pool.pools()[0].records, 0..2);
    // The other 32 slots address empty tables and contribute no record.
    assert!(pool.pools()[1..].iter().all(|p| p.records.is_empty()));

    let png = pool.open_resource(&first_of(&pool, MediaKind::Png));
    assert_eq!(png.expect("png division"), two_by_two_png().as_slice());
    let ogg = pool.open_resource(&first_of(&pool, MediaKind::Ogg));
    assert_eq!(ogg.expect("ogg division"), ogg_page().as_slice());

    assert_eq!(pool.records()[0].name, "sheet_outdoor");
    assert_eq!(pool.records()[1].name, "cursor_sheet");
    // The id word right after the name is contract: it names the resource, not
    // the pool position (the two records carry 0 and 30 while their ordinals
    // are 0 and 1).
    assert_eq!(pool.records()[0].id, 0);
    assert_eq!(pool.records()[1].id, 30);
    assert_eq!(pool.records()[1].index, 1);
    assert_eq!(pool.records()[1].parts[0].kind, MediaKind::Ogg);
    // Divisions address disjoint payloads inside the pool buffer, in file order.
    let png_part = pool.records()[0].parts[0];
    let ogg_part = pool.records()[1].parts[0];
    assert!(png_part.offset + png_part.len <= ogg_part.offset);
    assert!(ogg_part.offset + ogg_part.len <= pool.logical_size());
}

#[test]
fn srpg_rts_decodes_png_via_shared_decoder() {
    let bytes = pool_fixture();
    let pool = srts::parse(&bytes).expect("parse synthetic SRTS");
    let png = pool
        .open_resource(&first_of(&pool, MediaKind::Png))
        .expect("png division");
    let surface = media::decode_image(&DecoderRegistry::default(), png)
        .expect("shared decoder accepts the pooled PNG");
    assert_eq!((surface.width, surface.height), (2, 2));
    assert_eq!(surface.rgba.len(), 16);
    assert_eq!(surface.rgba[0], 0x10);
    assert_eq!(surface.rgba[15], 0xFF);
}

#[test]
fn srpg_rts_truncated_index_rejected() {
    let mut bytes = pool_fixture();
    let beyond = (bytes.len() as u32 + 0x40).to_le_bytes();
    bytes[PoolSet::A.header_offset()..PoolSet::A.header_offset() + 4].copy_from_slice(&beyond);
    let message = srts::parse(&bytes)
        .expect_err("pointer beyond the file must fail")
        .to_string();
    assert!(message.contains("pool pointer"), "{message}");
    assert!(message.contains("0x0c"), "{message}");
    assert!(message.contains("beyond"), "{message}");
}

#[test]
fn srpg_rts_reopen_is_consistent() {
    let bytes = pool_fixture();
    let first = srts::parse(&bytes).expect("first parse");
    let second = srts::parse(&bytes).expect("second parse");
    assert_eq!(first.logical_size(), second.logical_size());
    assert_eq!(first.records(), second.records());
    assert_eq!(first.pools(), second.pools());
    assert_eq!(
        first
            .open_resource(&first_of(&first, MediaKind::Png))
            .expect("png"),
        second
            .open_resource(&first_of(&second, MediaKind::Png))
            .expect("png")
    );
    assert_eq!(
        (first.pools().len(), first.records().len()),
        (POOL_COUNT, 2)
    );
}

#[test]
fn srpg_rts_rejects_wrong_magic_and_version() {
    let mut bytes = pool_fixture();
    bytes[..4].copy_from_slice(b"SDTS");
    let message = srts::parse(&bytes)
        .expect_err("wrong magic must fail")
        .to_string();
    assert!(message.contains("magic"), "{message}");
    assert!(message.contains("SRTS"), "{message}");

    let mut bytes = pool_fixture();
    bytes[4..8].copy_from_slice(&11u32.to_le_bytes());
    let message = srts::parse(&bytes)
        .expect_err("wrong version must fail")
        .to_string();
    assert!(message.contains("version 11"), "{message}");
    assert!(message.contains("expected 10"), "{message}");
}

#[test]
fn srpg_rts_record_overrun_rejected() {
    let mut bytes = pool_fixture();
    // The last division ends exactly on the logical size; claim one byte more
    // than the pool holds. Its length word sits immediately before the payload.
    let part = first_of(&srts::parse(&bytes).unwrap(), MediaKind::Ogg);
    let length_word = part.offset as usize - 4;
    bytes[length_word..length_word + 4].copy_from_slice(&(part.len + 0x1000).to_le_bytes());
    let message = srts::parse(&bytes)
        .expect_err("division past the logical size must fail")
        .to_string();
    assert!(message.contains("overruns"), "{message}");
}

#[test]
fn srpg_mp3_division_reports_shared_codec_gap() {
    let mut bytes = pool_fixture();
    // Turn the Ogg division into an MP3 one and re-parse: the pool must still
    // address it, and only the shared audio service may refuse it.
    let ogg = first_of(&srts::parse(&bytes).unwrap(), MediaKind::Ogg);
    let start = ogg.offset as usize;
    bytes[start..start + 4].copy_from_slice(b"ID3\x04");
    let pool = srts::parse(&bytes).expect("parse pool with an mp3 division");
    let mp3 = first_of(&pool, MediaKind::Mp3);
    assert_eq!(mp3.len, ogg.len);
    let payload = pool.open_resource(&mp3).expect("mp3 bytes stay readable");
    let message = match media::open_audio(payload) {
        Ok(_) => panic!("no shared decoder accepts mp3"),
        Err(error) => error.to_string(),
    };
    assert!(message.contains("shared codec gap"), "{message}");
    assert!(message.contains(media::MP3_SATD), "{message}");
}

#[test]
fn srpg_sdat_reads_digest_field() {
    const BODY: [u8; SDAT_BODY_LEN] = [
        0x00, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xAA, 0xBB, 0xCC, 0xDD, 0xEE,
        0xFF,
    ];
    let mut bytes = Vec::with_capacity(sdat::LEN);
    bytes.extend_from_slice(&sdat::MAGIC);
    bytes.extend_from_slice(&sdat::VERSION.to_le_bytes());
    bytes.extend_from_slice(&BODY);

    let system = sdat::read_sdat(&bytes).expect("parse SDAT v0");
    assert_eq!(system.digest(), &BODY);
    assert_eq!(system.digest().len(), SDAT_BODY_LEN);
    assert_eq!(system.digest()[0], 0x00);
    assert_eq!(system.digest()[SDAT_BODY_LEN - 1], 0xFF);

    // The body is carried verbatim: a single flipped byte moves exactly that
    // position and nothing else.
    let mut flipped = BODY;
    flipped[7] = 0x5A;
    let mut edited = bytes.clone();
    edited[8 + 7] = 0x5A;
    let parsed = sdat::read_sdat(&edited).expect("parse flipped body");
    assert_eq!(parsed.digest(), &flipped);
    assert_ne!(parsed.digest(), &BODY);
}

#[test]
fn srpg_sdat_rejects_wrong_magic_version_and_length() {
    let body = [0u8; SDAT_BODY_LEN];
    let envelope = |magic: &[u8; 4], version: u32| {
        let mut bytes = Vec::with_capacity(sdat::LEN);
        bytes.extend_from_slice(magic);
        bytes.extend_from_slice(&version.to_le_bytes());
        bytes.extend_from_slice(&body);
        bytes
    };

    let message = sdat::read_sdat(&envelope(b"SDTS", sdat::VERSION))
        .expect_err("wrong magic must fail")
        .to_string();
    assert!(message.contains("magic"), "{message}");
    assert!(message.contains("SDAT"), "{message}");

    let message = sdat::read_sdat(&envelope(&sdat::MAGIC, 1))
        .expect_err("version 1 must fail")
        .to_string();
    assert!(message.contains("version 1"), "{message}");
    assert!(message.contains("expected 0"), "{message}");

    let mut short = envelope(&sdat::MAGIC, sdat::VERSION);
    short.pop();
    let message = sdat::read_sdat(&short)
        .expect_err("23 bytes must fail")
        .to_string();
    assert!(message.contains("23"), "{message}");
    assert!(message.contains("24"), "{message}");
}

/// Real-copy check. Read-only: the pool is parsed and a picture plus an Ogg
/// stream are handed to the shared services; nothing is written back.
#[test]
fn srpg_rts_real_pool_opens_png_and_ogg() {
    let Some(dir) = std::env::var_os("SRPG_GAME_DIR") else {
        eprintln!("skip srpg_rts_real_pool_opens_png_and_ogg: SRPG_GAME_DIR is not set");
        return;
    };
    let path = PathBuf::from(dir).join("runtime.rts");
    let bytes = std::fs::read(&path).expect("read runtime.rts");
    let pool = srts::parse(&bytes).expect("parse runtime.rts");
    assert_eq!(pool.pools().len(), POOL_COUNT);
    assert_eq!(pool.records().len(), 628);
    assert_eq!(divisions(&pool, MediaKind::Png), 1308);
    assert_eq!(divisions(&pool, MediaKind::Ogg), 157);
    assert_eq!(divisions(&pool, MediaKind::Mp3), 0);
    // The record walk lands exactly on the logical size: the last division of
    // the last record ends there and the four bytes that follow are zero pad
    // (their meaning is open, so only the bound is asserted).
    let last = pool
        .records()
        .last()
        .expect("records")
        .parts
        .last()
        .expect("parts");
    assert_eq!(last.offset + last.len, pool.logical_size());
    assert!(bytes.len() as u32 >= pool.logical_size());

    let png = pool
        .open_resource(&first_of(&pool, MediaKind::Png))
        .expect("pool png 0");
    let surface = media::decode_image(&DecoderRegistry::default(), png)
        .expect("shared image service decodes the pooled PNG");
    assert!(surface.width > 0 && surface.height > 0);
    assert_eq!(
        surface.rgba.len(),
        surface.width as usize * surface.height as usize * 4
    );

    let ogg = pool
        .open_resource(&first_of(&pool, MediaKind::Ogg))
        .expect("pool ogg 0");
    let source = media::open_audio(ogg).expect("shared audio service opens the pooled Ogg");
    assert!(source.sample_rate() > 0);
    assert!(source.frame_count().unwrap_or(0) > 0);
}
