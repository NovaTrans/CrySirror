//! `pf8` mounting, SHA-1 pad derivation and offset reads.
use crysirror_artemis::pfs::{Pack, Pf8, derive_pad, mount};
use crysirror_core::service::{AssetReader, MemoryAssetReader};
use crysirror_core::state::ClientId;
use crysirror_resource::{Archive, ArchiveFormat, DecodeContext, read_exact_at};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

const PNG_SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";
const PNG_IEND: &[u8] = b"\x00\x00\x00\x00IEND\xae\x42\x60\x82";

/// Builds one synthetic volume: header, records, auxiliary block and payloads
/// obfuscated with `SHA-1(index)`. `slack` inserts unused bytes between the
/// last record and the auxiliary block, which makes `u32@3` inconsistent with
/// the record end without disturbing any record. Names listed in `plaintext`
/// are stored without the pad.
fn build_volume_storing(entries: &[(&str, &[u8])], slack: usize, plaintext: &[&str]) -> Vec<u8> {
    let count = entries.len();
    let records: usize = entries.iter().map(|(name, _)| 16 + name.len()).sum();
    let auxiliary = (count + 1) * 8 + 8;
    let index_size = 4 + records + slack + auxiliary;
    let data_start = 7 + index_size;
    let mut offsets = Vec::with_capacity(count);
    let mut position = data_start;
    for (_, body) in entries {
        offsets.push(position);
        position += body.len();
    }
    let mut index = Vec::with_capacity(index_size);
    index.extend_from_slice(&(count as u32).to_le_bytes());
    for ((name, body), offset) in entries.iter().zip(&offsets) {
        index.extend_from_slice(&(name.len() as u32).to_le_bytes());
        index.extend_from_slice(name.as_bytes());
        index.extend_from_slice(&0u32.to_le_bytes());
        index.extend_from_slice(&(*offset as u32).to_le_bytes());
        index.extend_from_slice(&(body.len() as u32).to_le_bytes());
    }
    assert_eq!(index.len(), 4 + records);
    index.resize(index_size, 0);
    let pad = derive_pad(&index);
    let mut volume = Vec::with_capacity(data_start + position - data_start);
    volume.extend_from_slice(b"pf8");
    volume.extend_from_slice(&(index_size as u32).to_le_bytes());
    volume.extend_from_slice(&index);
    for (name, body) in entries {
        if plaintext.contains(name) {
            volume.extend_from_slice(body);
            continue;
        }
        for (position, byte) in body.iter().enumerate() {
            volume.push(byte ^ pad[position % 20]);
        }
    }
    volume
}

fn build_volume(entries: &[(&str, &[u8])], slack: usize) -> Vec<u8> {
    build_volume_storing(entries, slack, &[])
}

fn volume_dir(volumes: &[(&str, Vec<u8>)]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for (name, bytes) in volumes {
        std::fs::write(dir.path().join(name), bytes).unwrap();
    }
    dir
}

fn mount_error(dir: &Path) -> String {
    match mount(dir) {
        Ok(_) => panic!("expected the mount of `{}` to fail", dir.display()),
        Err(error) => format!("{error:#}"),
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// File offset of a record's `offset` field: header, count, the preceding
/// records (16 bytes plus the name each), then length, name and reserved word.
fn offset_field(preceding: &[&str], name: &str) -> usize {
    7 + 4
        + preceding
            .iter()
            .map(|previous| 16 + previous.len())
            .sum::<usize>()
        + 4
        + name.len()
        + 4
}

fn context() -> DecodeContext {
    DecodeContext::new(ClientId(7))
}

fn memory(bytes: Vec<u8>) -> Arc<dyn AssetReader> {
    Arc::new(MemoryAssetReader(Arc::from(bytes)))
}

#[test]
fn test_pfs_header_rejects_wrong_magic() {
    let mut volume = build_volume(&[("a.bin", b"alpha")], 0);
    volume[..3].copy_from_slice(b"pfs");
    assert_eq!(
        Pf8.probe(memory(volume.clone()).as_ref())
            .unwrap()
            .confidence,
        0
    );
    let dir = volume_dir(&[("root.pfs", volume)]);
    let error = mount_error(dir.path());
    assert!(error.contains("root.pfs"), "{error}");
    assert!(error.contains("pf8"), "{error}");
}

#[test]
fn test_pfs_derive_pad_is_sha1_of_index() {
    assert_eq!(
        hex(&derive_pad(b"")),
        "da39a3ee5e6b4b0d3255bfef95601890afd80709"
    );
    assert_eq!(
        hex(&derive_pad(b"abc")),
        "a9993e364706816aba3e25717850c26c9cd0d89d"
    );
    assert_eq!(
        hex(&derive_pad(
            b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"
        )),
        "84983e441c3bd26ebaae4aa1f95129e5e54670f1"
    );
    let index: Vec<u8> = (0..200u32).map(|value| value as u8).collect();
    assert_eq!(
        hex(&derive_pad(&index)),
        "54d11e99127d159799dbce10f51a75e697780478"
    );
    let volume = build_volume(&[("a.bin", b"alpha")], 0);
    assert_eq!(Pf8.probe(memory(volume).as_ref()).unwrap().confidence, 90);
}

#[test]
fn test_pfs_synthetic_volume_derives_pad_from_sha1_index() {
    let mut payload = Vec::new();
    payload.extend_from_slice(PNG_SIGNATURE);
    payload.extend_from_slice(&[0x11; 32]);
    payload.extend_from_slice(&[0x22; 8]);
    payload.extend_from_slice(PNG_IEND);
    assert_eq!(payload.len() % 20, 0);
    let volume = build_volume(&[("image/ev.png", &payload)], 0);
    let dir = volume_dir(&[("root.pfs", volume.clone())]);
    let pack = mount(dir.path()).unwrap();
    assert_eq!(pack.open("image/ev.png").unwrap(), payload);
    // Known plaintext recovers all 20 pad bytes: the eight signature bytes and
    // the twelve trailer bytes cover both halves of a payload that is a
    // multiple of 20 bytes long.
    let offset = pack.entries()[0].metadata["offset"].as_u64().unwrap() as usize;
    let mut recovered = [0u8; 20];
    for (position, byte) in payload.iter().enumerate() {
        let plain = position < 8 || position >= payload.len() - 12;
        if plain {
            recovered[position % 20] = volume[offset + position] ^ byte;
        }
    }
    let index_size = u32::from_le_bytes([volume[3], volume[4], volume[5], volume[6]]) as usize;
    assert_eq!(derive_pad(&volume[7..7 + index_size]), recovered);
}

#[test]
fn test_pfs_mount_overrides_earlier_volumes() {
    let base = build_volume(&[("a.bin", b"base"), ("b.bin", b"base-b")], 0);
    let patch = build_volume(&[("a.bin", b"patched"), ("c.bin", b"patch-c")], 0);
    let dir = volume_dir(&[("root.pfs", base), ("root.pfs.002", patch)]);
    let pack = mount(dir.path()).unwrap();
    assert_eq!(pack.open("a.bin").unwrap(), b"patched");
    assert_eq!(pack.open("b.bin").unwrap(), b"base-b");
    assert_eq!(pack.open("c.bin").unwrap(), b"patch-c");
    assert_eq!(pack.entries().len(), 3);
}

#[test]
fn test_pfs_later_volume_overrides_earlier_name() {
    let base = build_volume(&[("a.bin", b"base")], 0);
    let patch = build_volume(&[("a.bin", b"patched")], 0);
    let dir = volume_dir(&[("root.pfs", base), ("root.pfs.002", patch)]);
    let pack = mount(dir.path()).unwrap();
    let entries: Vec<_> = pack
        .entries()
        .iter()
        .filter(|entry| entry.path == "a.bin")
        .collect();
    assert_eq!(entries.len(), 1, "the overridden name appears once");
    assert_eq!(entries[0].size, b"patched".len() as u64);
    assert_eq!(entries[0].metadata["volume"], "root.pfs.002");
    let id = pack.resolve("a.bin").unwrap();
    let reader = Archive::open(&pack, id, &context()).unwrap();
    let mut bytes = [0u8; 7];
    read_exact_at(reader.as_ref(), 0, &mut bytes).unwrap();
    assert_eq!(&bytes, b"patched");
}

#[test]
fn test_pfs_truncated_entry_reports_volume_and_name() {
    let mut volume = build_volume(&[("trunc.bin", b"0123456789")], 0);
    volume.truncate(volume.len() - 4);
    let dir = volume_dir(&[("root.pfs", volume)]);
    let error = mount_error(dir.path());
    assert!(error.contains("root.pfs"), "{error}");
    assert!(error.contains("trunc.bin"), "{error}");
    assert!(error.contains("past the"), "{error}");
}

#[test]
fn test_pfs_corrupt_directory_fails_with_entry_name() {
    let mut volume = build_volume(&[("a.bin", b"alpha"), ("deep.bin", b"beta")], 0);
    // Point the second record at the directory itself. The record name stays
    // readable, so the failure has to name the volume and the entry.
    let field = offset_field(&["a.bin"], "deep.bin");
    volume[field..field + 4].copy_from_slice(&11u32.to_le_bytes());
    let dir = volume_dir(&[("root.pfs", volume)]);
    let error = mount_error(dir.path());
    assert!(error.contains("root.pfs"), "{error}");
    assert!(error.contains("deep.bin"), "{error}");
    assert!(error.contains("inside the directory"), "{error}");
}

#[test]
fn test_pfs_header_mismatch_fails_visibly() {
    let volume = build_volume(&[("a.bin", b"alpha"), ("b.bin", b"beta")], 8);
    let dir = volume_dir(&[("root.pfs", volume)]);
    let error = mount_error(dir.path());
    assert!(error.contains("root.pfs"), "{error}");
    assert!(error.contains("u32@3"), "{error}");
    assert!(error.contains("b.bin"), "{error}");
}

#[test]
fn test_pfs_decrypts_png_and_lua_payloads() {
    let mut png = Vec::new();
    png.extend_from_slice(PNG_SIGNATURE);
    png.extend_from_slice(&[0x33; 23]);
    png.extend_from_slice(PNG_IEND);
    let lua = b"-- Artemis\nlocal e = ...\nfunction f() return 1 end\n";
    let volume = build_volume(
        &[
            ("asset/filler.bin", b"xxxxx"),
            ("image/b.png", &png),
            ("system/init.lua", lua),
        ],
        0,
    );
    let dir = volume_dir(&[("root.pfs", volume)]);
    let pack = mount(dir.path()).unwrap();
    assert_eq!(pack.open("image/b.png").unwrap(), png);
    assert_eq!(pack.open("system/init.lua").unwrap(), lua);
    assert_eq!(pack.open("image\\b.png").unwrap(), png);
    for (path, plain) in [("image/b.png", &png[..]), ("system/init.lua", &lua[..])] {
        let id = pack.resolve(path).unwrap();
        let entry = &pack.entries()[id as usize];
        let offset = entry.metadata["offset"].as_u64().unwrap();
        assert_ne!(offset % 20, 0, "`{path}` is stored off a pad boundary");
        let reader = Archive::open(&pack, id, &context()).unwrap();
        let mut bytes = vec![0u8; plain.len()];
        read_exact_at(reader.as_ref(), 0, &mut bytes).unwrap();
        assert_eq!(bytes, plain, "{path}");
    }
}

#[test]
fn test_pfs_plaintext_video_entry_fails_with_both_readings() {
    // The sample pack stores `pa/movie/ed.mp4` as a plaintext `ftyp` box while
    // every other payload is pad-obfuscated, and the engine image names no
    // exception rule. Such an entry must fail by name rather than decrypt to
    // garbage; the neighbouring padded entry still reads.
    let mut movie = Vec::new();
    movie.extend_from_slice(&0x18u32.to_be_bytes());
    movie.extend_from_slice(b"ftypisom");
    movie.extend_from_slice(&0u32.to_be_bytes());
    movie.extend_from_slice(b"isommp41");
    let volume = build_volume_storing(
        &[("pa/movie/ed.mp4", &movie), ("a.bin", b"alpha")],
        0,
        &["pa/movie/ed.mp4"],
    );
    let dir = volume_dir(&[("root.pfs", volume)]);
    let pack = mount(dir.path()).unwrap();
    assert_eq!(pack.open("a.bin").unwrap(), b"alpha");
    let error = format!("{:#}", pack.open("pa/movie/ed.mp4").unwrap_err());
    assert!(error.contains("root.pfs"), "{error}");
    assert!(error.contains("pa/movie/ed.mp4"), "{error}");
    assert!(error.contains("ftyp"), "{error}");
    assert!(error.contains("exempts"), "{error}");
    assert!(error.contains("SHA-1(index)"), "{error}");
    let id = pack.resolve("pa/movie/ed.mp4").unwrap();
    let error = match Archive::open(&pack, id, &context()) {
        Ok(_) => panic!("expected the archive path to reject the plaintext entry"),
        Err(error) => format!("{error:#}"),
    };
    assert!(error.contains("pa/movie/ed.mp4"), "{error}");
}

#[test]
fn test_pfs_reopen_yields_identical_directory() {
    let base = build_volume(&[("a.bin", b"base"), ("b.bin", b"base-b")], 0);
    let patch = build_volume(&[("b.bin", b"patched"), ("c.bin", b"patch-c")], 0);
    let dir = volume_dir(&[("root.pfs", base), ("root.pfs.001", patch)]);
    let first = mount(dir.path()).unwrap();
    let second = mount(dir.path()).unwrap();
    assert_eq!(first.entries().len(), second.entries().len());
    for (left, right) in first.entries().iter().zip(second.entries()) {
        assert_eq!(left.id, right.id);
        assert_eq!(left.path, right.path);
        assert_eq!(left.size, right.size);
        assert_eq!(left.metadata, right.metadata);
        assert_eq!(
            first.open(&left.path).unwrap(),
            second.open(&right.path).unwrap()
        );
    }
    assert_eq!(first.open("b.bin").unwrap(), b"patched");
}

/// Read-at view over a real volume file; the gated test inspects the sample
/// volumes without loading them.
struct DiskSource {
    file: Mutex<File>,
    len: u64,
}

fn disk_source(path: &Path) -> Arc<dyn AssetReader> {
    let file = File::open(path).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    let len = file.metadata().unwrap().len();
    Arc::new(DiskSource {
        file: Mutex::new(file),
        len,
    })
}

impl AssetReader for DiskSource {
    fn len(&self) -> crysirror_core::Result<u64> {
        Ok(self.len)
    }
    fn read_at(&self, offset: u64, output: &mut [u8]) -> crysirror_core::Result<usize> {
        if offset >= self.len {
            return Ok(0);
        }
        let count = output.len().min((self.len - offset) as usize);
        let mut file = self.file.lock().unwrap();
        file.seek(SeekFrom::Start(offset)).unwrap();
        let mut done = 0;
        while done < count {
            let read = file.read(&mut output[done..count]).unwrap();
            if read == 0 {
                break;
            }
            done += read;
        }
        Ok(done)
    }
}

fn decrypt_head(pack: &dyn Archive, name: &str, context: &DecodeContext) -> (String, [u8; 4]) {
    for suffix in [".png", ".ogg", ".ttf"] {
        let Some(entry) = pack
            .entries()
            .iter()
            .find(|entry| entry.path.to_ascii_lowercase().ends_with(suffix))
        else {
            continue;
        };
        let reader = Archive::open(pack, entry.id, context).unwrap();
        let mut head = [0u8; 4];
        read_exact_at(reader.as_ref(), 0, &mut head).unwrap();
        let expected = match suffix {
            ".png" => PNG_SIGNATURE[..4].to_vec(),
            ".ogg" => b"OggS".to_vec(),
            _ => b"OTTO".to_vec(),
        };
        assert!(
            head == expected.as_slice() || (suffix == ".ttf" && head == [0, 1, 0, 0]),
            "{name}: entry `{}` decrypted to {head:02x?}",
            entry.path
        );
        return (entry.path.clone(), head);
    }
    panic!("{name}: no self-identifying entry");
}

/// Gated sample check. `ARTEMIS_CENSUS_GAME` points at the game root; without
/// it the probe counts in `docs/native-api/artemis.md` stay unverified here.
#[test]
fn test_pfs_real_archives_match_probe_counts() {
    let Ok(root) = std::env::var("ARTEMIS_CENSUS_GAME") else {
        eprintln!("test_pfs_real_archives_match_probe_counts: ARTEMIS_CENSUS_GAME is unset");
        return;
    };
    let root = PathBuf::from(root);
    let context = context();
    let counts = [
        ("root.pfs", 658usize),
        ("root.pfs.000", 2234),
        ("root.pfs.001", 10111),
        ("root.pfs.002", 292),
    ];
    let mut records = 0;
    for (name, expected) in counts {
        let path = root.join(name);
        let pack = Pf8
            .open(disk_source(&path), &context)
            .unwrap_or_else(|error| panic!("{name}: {error:#}"));
        assert_eq!(pack.entries().len(), expected, "{name} entry count");
        let (entry, head) = decrypt_head(pack.as_ref(), name, &context);
        records += expected;
        println!("volume {name}: entries={expected} first_verified={entry} head={head:02x?}");
    }
    let pack: Pack = mount(&root).unwrap();
    assert_eq!(pack.entries().len(), 13003, "unique names across the pack");
    assert_eq!(records - pack.entries().len(), 292, "overridden names");
    let first = &pack.entries()[0];
    assert_eq!(first.path, "font/VL-Gothic-Regular.ttf");
    assert_eq!(first.size, 27_462_932);
    assert_eq!(first.metadata["volume"], "root.pfs.002");
    let font = pack.open("font/VL-Gothic-Regular.ttf").unwrap();
    assert_eq!(&font[..4], b"OTTO");
    let id = pack.resolve("image/thumb/ev01.png").unwrap();
    let reader = Archive::open(&pack, id, &context).unwrap();
    let mut head = [0u8; 8];
    read_exact_at(reader.as_ref(), 0, &mut head).unwrap();
    assert_eq!(&head, PNG_SIGNATURE);
    // The one plaintext entry of the pack fails by name, as the `ftyp` probe
    // requires; its stored prefix is a valid `mp42` box.
    let error = format!("{:#}", pack.open("pa/movie/ed.mp4").unwrap_err());
    assert!(
        error.contains("pa/movie/ed.mp4") && error.contains("ftyp"),
        "{error}"
    );
    println!("plaintext entry rejected: pa/movie/ed.mp4 size=91294151");
    println!(
        "pack: volumes=4 unique={} overridden=292 first={} size={} head=OTTO",
        pack.entries().len(),
        first.path,
        first.size
    );
}
