// Copyright (c) 2026 CrySirror contributors. MIT; see LICENSE.
//! `system.dat` fidelity, snapshot round trips and the original-`save.dat`
//! refusal. Game data never enters the repository: every fixture here is
//! synthetic, and the one real file is gated on `PRISON_GAME_DIR`.

use crysirror_core::{
    path::{Mount, VfsPath},
    service::{ClientStorage, FileSystem, HostServices},
    state::{ClientId, Command},
};
use crysirror_prison::{
    data::{self, SystemTable},
    save::{self, SaveBlob, Slot},
};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

const CLIENT: ClientId = ClientId(7);

/// Synthetic `system.dat` shaped like the installed sample: slots 0–4 zero,
/// slots 5–260 one (probe §6), all in little endian.
fn synthetic_system_dat() -> Vec<u8> {
    let mut bytes = Vec::with_capacity(data::BLOB_BYTES);
    for slot in 0..data::SLOT_COUNT {
        bytes.extend_from_slice(&u32::from(slot >= 5).to_le_bytes());
    }
    bytes
}

#[derive(Default)]
struct Files {
    /// Every write the port performed: mount, relative path, bytes.
    writes: Vec<(Mount, String, Vec<u8>)>,
    bytes: BTreeMap<String, Vec<u8>>,
}

/// Recording storage: the only writable surface the port is allowed to use.
struct Storage(Arc<Mutex<Files>>);

impl ClientStorage for Storage {
    fn read(&self, path: &VfsPath) -> crysirror_core::Result<Vec<u8>> {
        assert_eq!(path.mount(), Mount::Save);
        self.0
            .lock()
            .unwrap()
            .bytes
            .get(path.relative())
            .cloned()
            .ok_or(crysirror_core::Error::NotFound)
    }
    fn write_atomic(&self, path: &VfsPath, data: &[u8]) -> crysirror_core::Result<()> {
        assert_eq!(path.mount(), Mount::Save);
        let mut files = self.0.lock().unwrap();
        files
            .writes
            .push((path.mount(), path.relative().to_owned(), data.to_vec()));
        files
            .bytes
            .insert(path.relative().to_owned(), data.to_vec());
        Ok(())
    }
    fn remove(&self, _: &VfsPath) -> crysirror_core::Result<()> {
        Err(crysirror_core::Error::ReadOnly)
    }
    fn list(&self, _: Mount, _: &str) -> crysirror_core::Result<Vec<String>> {
        Ok(Vec::new())
    }
}

/// Host double: direct owner file I/O is refused so any write that bypasses
/// `HostServices::storage` would fail the test instead of passing silently.
struct Host {
    files: Arc<Mutex<Files>>,
}

impl FileSystem for Host {
    fn read(&mut self, _: ClientId, _: &VfsPath) -> crysirror_core::Result<Vec<u8>> {
        Err(crysirror_core::Error::Unsupported("save test owner read"))
    }
    fn write_atomic(&mut self, _: ClientId, _: &VfsPath, _: &[u8]) -> crysirror_core::Result<()> {
        Err(crysirror_core::Error::Unsupported("save test owner write"))
    }
}

impl HostServices for Host {
    fn submit(&mut self, _: ClientId, _: &[Command]) -> crysirror_core::Result<()> {
        Err(crysirror_core::Error::Unsupported("save test scene"))
    }
    fn now_ms(&self) -> u64 {
        0
    }
    fn storage(&mut self, client: ClientId) -> crysirror_core::Result<Arc<dyn ClientStorage>> {
        assert_eq!(client, CLIENT);
        Ok(Arc::new(Storage(self.files.clone())))
    }
}

fn sample_blob() -> SaveBlob {
    SaveBlob::new(
        SystemTable::parse(&synthetic_system_dat()).unwrap(),
        vec![0x10, 0x20, 0x30, 0xFF],
    )
}

#[test]
fn test_system_table_roundtrips_261_slots() {
    let blob = synthetic_system_dat();
    assert_eq!(blob.len(), data::BLOB_BYTES);
    let table = SystemTable::parse(&blob).unwrap();
    assert_eq!(table.bytes(), blob);
    assert_eq!(data::SLOT_COUNT, 261);
    assert!(!table.get(4).unwrap());
    assert!(table.get(5).unwrap());
    assert!(table.get(260).unwrap());
    assert!(table.get(data::SLOT_COUNT).is_err());
}

#[test]
fn test_snapshot_restore_resumes_same_state() {
    let blob = sample_blob();
    let first = blob.snapshot();
    let restored = SaveBlob::restore(&first).unwrap();
    assert_eq!(restored, blob);
    let second = restored.snapshot();
    assert_eq!(second, first);
    // Two blobs built from the same state encode to the same bytes.
    assert_eq!(sample_blob().snapshot(), first);
    assert_eq!(save::snapshot_schema(), 1);
}

#[test]
fn test_snapshot_rejects_corrupt_blob_and_keeps_previous_state() {
    let good = sample_blob();
    let encoded = good.snapshot();
    // A restored blob stands in for live state: no malformed form may replace
    // it, so every rejection leaves the previous value exactly as it was.
    let live = SaveBlob::restore(&encoded).unwrap();
    assert_eq!(live, good);
    let corrupted = |at: usize, value: u8| {
        let mut bytes = encoded.clone();
        bytes[at] = value;
        bytes
    };
    let mut extra = encoded.clone();
    extra.push(0);
    let cases = [
        ("length", encoded[..encoded.len() - 1].to_vec()),
        ("magic", corrupted(0, b'X')),
        ("schema", corrupted(8, 2)),
        ("length", extra),
    ];
    for (expected, bytes) in cases {
        let error = SaveBlob::restore(&bytes).unwrap_err();
        let text = format!("{error:#}");
        assert!(text.contains(expected), "{text}");
        assert_eq!(live, good);
    }
}

#[test]
fn test_system_table_rejects_truncated_blob() {
    let full = synthetic_system_dat();
    let error = SystemTable::parse(&full[..data::BLOB_BYTES - 4]).unwrap_err();
    let text = format!("{error:#}");
    assert!(text.contains("1040"), "{text}");
    assert!(text.contains("1044"), "{text}");
    // An over-long blob is not a `system.dat` either.
    let mut long = full;
    long.push(0);
    let error = SystemTable::parse(&long).unwrap_err();
    assert!(format!("{error:#}").contains("1045"));
}

#[test]
fn test_save_dat_import_is_named_open() {
    let dump = vec![0u8; save::SAVE_DAT_BYTES];
    let error = save::import_save_dat(&dump).unwrap_err();
    let text = format!("{error:#}");
    assert!(text.contains("Open"), "{text}");
    assert!(text.contains("0xc4beca8"), "{text}");
    assert!(text.contains("SATD-prison-save-import"), "{text}");
    // The original-save entry refuses the same bytes for the same reason.
    let error = save::import_original_save(&dump).unwrap_err();
    assert!(
        format!("{error:#}").contains("SATD-prison-save-import"),
        "{error:#}"
    );
    // A wrongly sized dump is not silently read either.
    assert!(save::import_save_dat(&dump[..100]).is_err());
    // `system.dat` remains the one original file the port admits.
    let system = synthetic_system_dat();
    let table = save::import_original_save(&system).unwrap();
    assert_eq!(save::export_original_save(&table), system);
}

#[test]
fn test_unnamed_system_slot_passes_through_verbatim() {
    let mut blob = synthetic_system_dat();
    // Unnamed slots carry words outside the observed {0,1} domain. The
    // 160-byte record field name is reserved for `tests/rules.rs` (08.8.3);
    // this test covers the `system.dat` slot array only.
    for (slot, word) in [
        (7usize, 0xDEAD_BEEFu32),
        (44, 2),
        (105, 0x8000_0000),
        (260, 7),
    ] {
        let at = slot * 4;
        blob[at..at + 4].copy_from_slice(&word.to_le_bytes());
    }
    let mut table = SystemTable::parse(&blob).unwrap();
    assert_eq!(table.bytes(), blob);
    // Writing a named flag leaves every unnamed word exactly as parsed.
    table.set(6, true).unwrap();
    table.set(8, false).unwrap();
    let rewritten = table.bytes();
    for slot in [7usize, 44, 105] {
        let at = slot * 4;
        assert_eq!(&rewritten[at..at + 4], &blob[at..at + 4], "slot {slot}");
    }
    assert!(table.get(7).unwrap());
    assert!(table.get(6).unwrap());
    assert!(!table.get(8).unwrap());
}

#[test]
fn test_snapshot_reopen_is_consistent() {
    let files = Arc::new(Mutex::new(Files::default()));
    let blob = sample_blob();
    let mut host = Host {
        files: files.clone(),
    };
    save::write_slot(&mut host, CLIENT, Slot::Numbered(3), &blob).unwrap();
    save::write_slot(&mut host, CLIENT, Slot::Autosave, &blob).unwrap();
    {
        let files = files.lock().unwrap();
        assert_eq!(files.writes.len(), 2);
        assert_eq!(files.writes[0].0, Mount::Save);
        assert_eq!(files.writes[0].1, "prison_003.sav");
        assert_eq!(files.writes[0].2, blob.snapshot());
        assert_eq!(files.writes[1].1, "prison_autosave.sav");
        assert_eq!(files.writes[1].2, blob.snapshot());
    }
    // A fresh host handle resumes exactly the state that was written.
    let mut host = Host {
        files: files.clone(),
    };
    let reopened = save::read_slot(&mut host, CLIENT, Slot::Numbered(3))
        .unwrap()
        .unwrap();
    assert_eq!(reopened, blob);
    // A slot that was never written is absent, not an error and not empty.
    assert_eq!(
        save::read_slot(&mut host, CLIENT, Slot::Numbered(9)).unwrap(),
        None
    );
}

#[test]
fn test_system_table_real_file_parses_261_slots() {
    let Some(dir) = std::env::var_os("PRISON_GAME_DIR") else {
        eprintln!("test_system_table_real_file_parses_261_slots: no PRISON_GAME_DIR; not run");
        return;
    };
    let path = std::path::Path::new(&dir).join("system").join("system.dat");
    let bytes = std::fs::read(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    assert_eq!(bytes.len(), data::BLOB_BYTES);
    let table = SystemTable::parse(&bytes).unwrap();
    assert_eq!(table.bytes(), bytes);
    for slot in 0..data::SLOT_COUNT {
        let at = slot * 4;
        let word = u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
        assert!(
            word <= 1,
            "slot {slot} = {word:#x} outside the observed {{0,1}} domain"
        );
    }
}
