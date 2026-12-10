// Copyright (c) 2026 CrySirror contributors. MIT; see LICENSE.
//! `system.dat` fidelity, snapshot round trips and the original-`save.dat`
//! import. Game data never enters the repository: every fixture here is
//! synthetic, and the one real file is gated on `PASTURE_TITLE_DIR`.

use crysirror_core::{
    path::{Mount, VfsPath},
    service::{ClientStorage, FileSystem, HostServices},
    state::{ClientId, Command},
};
use crysirror_pasture::{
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

/// Synthetic original `save.dat`: 21 records of `0xC18` bytes. Only the spans
/// the profile fixes carry values (day, onset, cooldown, trust); everything
/// else is a pattern distinct enough to prove it survives verbatim. No game
/// data is involved.
fn synthetic_save_dat() -> Vec<u8> {
    let mut bytes = Vec::with_capacity(save::SAVE_DAT_BYTES);
    for record in 0..save::SAVE_DAT_SLOTS {
        let mut block = [0u8; save::SLOT_BLOCK_BYTES];
        let slot = record as u32;
        // Unproven head word.
        block[..4].copy_from_slice(&(0x1000_0000 + slot).to_le_bytes());
        // The established day word at +8.
        let day = 7 + slot;
        block[save::SLOT_DAY_OFFSET..save::SLOT_DAY_OFFSET + 4].copy_from_slice(&day.to_le_bytes());
        // The established words of record 0 of this record block.
        let at = save::SLOT_RECORDS_OFFSET;
        block[at..at + 4].copy_from_slice(&slot.to_le_bytes());
        block[at + 0x24..at + 0x28].copy_from_slice(&(slot + 3).to_le_bytes());
        block[at + 0x78..at + 0x7C].copy_from_slice(&(100 + slot).to_le_bytes());
        bytes.extend_from_slice(&block);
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
fn pasture_save_dat_import_roundtrips() {
    let files = Arc::new(Mutex::new(Files::default()));
    let mut host = Host {
        files: files.clone(),
    };
    let fixture = synthetic_save_dat();
    assert_eq!(fixture.len(), 65_016);
    assert_eq!(fixture.len(), save::SAVE_DAT_SLOTS * save::SLOT_BLOCK_BYTES);
    let imported = save::import_original(&mut host, CLIENT, &fixture).unwrap();
    assert_eq!(imported.bytes(), &fixture[..]);
    assert_eq!(imported.slot(0).unwrap().len(), save::SLOT_BLOCK_BYTES);
    assert_eq!(
        imported.slot(save::SAVE_DAT_SLOTS - 1).unwrap(),
        &fixture[(save::SAVE_DAT_SLOTS - 1) * save::SLOT_BLOCK_BYTES..]
    );
    assert_eq!(imported.slot_day(4).unwrap(), 11);
    let error = imported.slot(save::SAVE_DAT_SLOTS).unwrap_err();
    assert!(format!("{error:#}").contains("0..21"), "{error:#}");
    // Exactly one write, on the client Save mount, byte-for-byte the image.
    {
        let files = files.lock().unwrap();
        assert_eq!(files.writes.len(), 1);
        assert_eq!(files.writes[0].0, Mount::Save);
        assert_eq!(files.writes[0].1, save::ORIGINAL_SAVE_FILE);
        assert_eq!(files.writes[0].2, fixture);
    }
    // A fresh handle exports the same bytes; a re-import reproduces them.
    let mut host = Host {
        files: files.clone(),
    };
    let exported = save::read_original(&mut host, CLIENT).unwrap().unwrap();
    assert_eq!(exported, imported);
    save::import_original(&mut host, CLIENT, exported.bytes()).unwrap();
    let files = files.lock().unwrap();
    assert_eq!(files.writes.len(), 2);
    assert_eq!(files.writes[1].1, save::ORIGINAL_SAVE_FILE);
    assert_eq!(files.writes[1].2, fixture);
}

#[test]
fn pasture_save_dat_rejects_foreign_length() {
    let files = Arc::new(Mutex::new(Files::default()));
    let mut host = Host {
        files: files.clone(),
    };
    // Prior state that a failed import must leave untouched: one port slot and
    // one accepted original image.
    save::write_slot(&mut host, CLIENT, Slot::Numbered(2), &sample_blob()).unwrap();
    save::import_original(&mut host, CLIENT, &synthetic_save_dat()).unwrap();
    let before = files.lock().unwrap().bytes.clone();
    assert_eq!(before.len(), 2);
    for length in [
        0,
        1,
        save::SAVE_DAT_BYTES - 1,
        save::SAVE_DAT_BYTES + 1,
        2 * save::SAVE_DAT_BYTES,
    ] {
        let bytes = vec![0xA5; length];
        let error = save::import_original(&mut host, CLIENT, &bytes).unwrap_err();
        let text = format!("{error:#}");
        assert!(text.contains("save.dat"), "{text}");
        assert!(text.contains("version"), "{text}");
        assert!(text.contains("65016"), "{text}");
        assert!(text.contains("0x40f56"), "{text}");
    }
    // The bytes-only entry cannot commit a save.dat-shaped buffer either; it
    // names the host-aware entry instead of pretending to import it.
    let fixture = synthetic_save_dat();
    let error = save::import_original_save(&fixture).unwrap_err();
    let text = format!("{error:#}");
    assert!(text.contains("save.dat"), "{text}");
    assert!(text.contains("import_original"), "{text}");
    // Nothing failed wrote: the prior slot and image are exactly as they were.
    let after = files.lock().unwrap();
    assert_eq!(after.bytes, before);
    assert_eq!(after.writes.len(), 2);
}

#[test]
fn pasture_save_dat_unnamed_fields_stay_named_open() {
    // Both tables tile their block exactly once, and every unproven span is a
    // named `Open` that carries the residual SATD id.
    let mut at = 0;
    for span in save::SLOT_SPANS {
        assert_eq!(span.start, at, "{}", span.name);
        assert!(span.end > span.start, "{}", span.name);
        if !span.established {
            assert!(span.name.starts_with("Open:"), "{}", span.name);
            assert!(
                span.name.contains("SATD-pasture-save-import"),
                "{}",
                span.name
            );
        }
        at = span.end;
    }
    assert_eq!(at, save::SLOT_BLOCK_BYTES);
    let mut at = 0;
    for span in save::RECORD_SPANS {
        assert_eq!(span.start, at, "{}", span.name);
        assert!(span.end > span.start, "{}", span.name);
        if !span.established {
            assert!(span.name.starts_with("Open:"), "{}", span.name);
            assert!(
                span.name.contains("SATD-pasture-save-import"),
                "{}",
                span.name
            );
        }
        at = span.end;
    }
    assert_eq!(at, save::RECORD_BYTES);
    // The live block and the 21-record array are disjoint in BSS, which is what
    // lets the save path copy one into the other without overlapping.
    let live_end = save::STATE_BLOCK_VA as usize + save::SLOT_BLOCK_BYTES;
    assert!(live_end <= save::SAVE_DAT_BASE_VA as usize);
    // Unproven bytes survive the import verbatim: fill one Open span with a
    // pattern and read the image back unchanged.
    let mut fixture = synthetic_save_dat();
    let open = save::SLOT_SPANS[0];
    fixture[open.start..open.end].fill(0xDE);
    let files = Arc::new(Mutex::new(Files::default()));
    let mut host = Host {
        files: files.clone(),
    };
    save::import_original(&mut host, CLIENT, &fixture).unwrap();
    let back = save::read_original(&mut host, CLIENT).unwrap().unwrap();
    assert_eq!(back.bytes(), &fixture[..]);
    // `system.dat` remains the one original blob the bytes-only entry admits.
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
        assert_eq!(files.writes[0].1, "pasture_003.sav");
        assert_eq!(files.writes[0].2, blob.snapshot());
        assert_eq!(files.writes[1].1, "pasture_autosave.sav");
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
    let Some(dir) = std::env::var_os("PASTURE_TITLE_DIR") else {
        eprintln!("test_system_table_real_file_parses_261_slots: no PASTURE_TITLE_DIR; not run");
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
