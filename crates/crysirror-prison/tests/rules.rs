// Copyright (c) 2026 CrySirror contributors. MIT; see LICENSE.
//! Batch-A rules contracts: the 160-byte record block, the day counter with its
//! save deadline, the inventory's named `Open` failures, and a replay over the
//! merged layers.
//!
//! Every fixture is synthetic; the game data stays in the installation.
//!
//! Section layout matches `src/rules.rs`: batch A below, batch B (08.8.2) and
//! batch C (08.8.3) append after the marked lines at the end.

use crysirror_core::{
    path::{Mount, VfsPath},
    service::{ClientStorage, FileSystem, HostServices, InputFrame},
    state::{ClientId, Command},
};
use crysirror_prison::{
    data::{self, SystemTable},
    rules::{
        self, BEHAVIOURS, Behaviour, CountingHook, DayLoop, GameState, OpenRecordHook, Record,
        RecordBlock, RuleOp, ScreenOp, Size, Status, Transcript, offset,
    },
    save::{self, Slot},
    vm::Machine,
};
use std::sync::{Arc, Mutex};

const CLIENT: ClientId = ClientId(11);

// ---------------------------------------------------------------------------
// Batch A fixtures
// ---------------------------------------------------------------------------

/// Synthetic `system.dat`: slots 0–4 zero, slots 5–260 one (probe §6 shape).
fn synthetic_system() -> SystemTable {
    let mut bytes = Vec::with_capacity(data::BLOB_BYTES);
    for slot in 0..data::SLOT_COUNT {
        bytes.extend_from_slice(&u32::from(slot >= 5).to_le_bytes());
    }
    SystemTable::parse(&bytes).unwrap()
}

#[derive(Default)]
struct Files {
    writes: Vec<(Mount, String, Vec<u8>)>,
    bytes: std::collections::BTreeMap<String, Vec<u8>>,
}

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

/// Host double. Direct owner file I/O is refused, so a write that bypassed
/// `HostServices::storage` would fail the test instead of passing silently.
struct Host {
    files: Arc<Mutex<Files>>,
}

impl FileSystem for Host {
    fn read(&mut self, _: ClientId, _: &VfsPath) -> crysirror_core::Result<Vec<u8>> {
        Err(crysirror_core::Error::Unsupported("rules test owner read"))
    }
    fn write_atomic(&mut self, _: ClientId, _: &VfsPath, _: &[u8]) -> crysirror_core::Result<()> {
        Err(crysirror_core::Error::Unsupported("rules test owner write"))
    }
}

impl HostServices for Host {
    fn submit(&mut self, _: ClientId, _: &[Command]) -> crysirror_core::Result<()> {
        Err(crysirror_core::Error::Unsupported("rules test scene"))
    }
    fn now_ms(&self) -> u64 {
        0
    }
    fn storage(&mut self, client: ClientId) -> crysirror_core::Result<Arc<dyn ClientStorage>> {
        assert_eq!(client, CLIENT);
        Ok(Arc::new(Storage(self.files.clone())))
    }
}

fn host() -> (Host, Arc<Mutex<Files>>) {
    let files = Arc::new(Mutex::new(Files::default()));
    (
        Host {
            files: files.clone(),
        },
        files,
    )
}

fn boot() -> GameState<CountingHook> {
    GameState::new(synthetic_system(), CountingHook::default())
}

// ---------------------------------------------------------------------------
// Batch A tests
// ---------------------------------------------------------------------------

#[test]
fn test_record_layout_stride_is_160_bytes() {
    // The loop at 0x27c50: `mov esi,0xC4BC65C` (0x27c4b), `add esi,0xA0`
    // (0x27ce8), `cmp esi,0xC4BCE7C` (0x27cef).
    assert_eq!(rules::RECORD_STRIDE, 160);
    assert_eq!(rules::RECORD_COUNT, 13);
    assert_eq!(rules::RECORD_BASE, 0xC4_BC65C);
    assert_eq!(rules::RECORD_END, 0xC4_BCE7C);
    assert_eq!(rules::RECORD_END - rules::RECORD_BASE, 0x820);
    assert_eq!(rules::RECORD_BLOCK_BYTES, 0x820);
    assert_eq!(
        rules::RECORD_STRIDE * rules::RECORD_COUNT,
        rules::RECORD_BLOCK_BYTES
    );

    // Every byte a field does not name survives a pass verbatim.
    let mut bytes = vec![0u8; rules::RECORD_BLOCK_BYTES];
    for (i, byte) in bytes.iter_mut().enumerate() {
        *byte = (i % 251) as u8;
    }
    let block = RecordBlock::parse(&bytes).unwrap();
    assert_eq!(block.bytes(), bytes);
    assert!(RecordBlock::parse(&bytes[..bytes.len() - 1]).is_err());
    assert!(Record::parse(&bytes[..159]).is_err());
    assert_eq!(
        Record::parse(&bytes[..160]).unwrap().bytes()[..],
        bytes[..160]
    );

    let mut state = boot();
    {
        let record = state.records_mut().get_mut(3).unwrap();
        // Gate closed: the record takes the cooldown step only (0x27c50 jle).
        record.set_word(offset::GATE, 0).unwrap();
        record.set_word(offset::COOLDOWN, 2).unwrap();
        // An unnamed word the pass never touches.
        record.set_word(-0x44, 0xDEAD_BEEFu32 as i32).unwrap();
    }
    let report = state.pass().unwrap();
    assert_eq!(report.visited, rules::RECORD_COUNT);
    assert_eq!(
        report.gated,
        rules::RECORD_COUNT,
        "every record starts gated"
    );
    assert_eq!(report.advanced, 0);
    assert_eq!(report.cooldowns, 1);
    assert_eq!(report.hook_calls, 0);
    let record = state.records().get(3).unwrap().clone();
    assert_eq!(
        record.word(offset::COOLDOWN).unwrap(),
        1,
        "[esi-0x2C] decrements"
    );
    assert_eq!(
        record.word(-0x44).unwrap() as u32,
        0xDEAD_BEEF,
        "unnamed word untouched"
    );

    // The decrement stops at zero (`cmp [esi-0xC],eax` / `jg` pattern at 0x27c8b
    // is the same clamp shape; the cooldown itself is `jle 0x27cdd` guarded).
    for _ in 0..3 {
        state.pass().unwrap();
    }
    assert_eq!(
        state
            .records()
            .get(3)
            .unwrap()
            .word(offset::COOLDOWN)
            .unwrap(),
        0
    );
    assert_eq!(state.passes(), 4);

    // The advance path needs a positive gate and both head words (0x27c5a,
    // 0x27c5f); it increments the step word (0x27c78) and calls 0x29480.
    let mut hook = CountingHook::default();
    let mut block = RecordBlock::zeroed();
    {
        let record = block.get_mut(0).unwrap();
        record.set_word(offset::GATE, 1).unwrap();
        record.set_word(offset::HEAD, 1).unwrap();
        record.set_word(offset::HEAD_NEXT, 1).unwrap();
        record.set_word(offset::STEP, 7).unwrap();
    }
    let report = block.advance(&mut hook).unwrap();
    assert_eq!(
        (report.advanced, report.gated, report.hook_calls),
        (1, 12, 1)
    );
    assert_eq!(hook.calls, 1);
    assert_eq!(block.get(0).unwrap().word(offset::STEP).unwrap(), 8);

    // A record that fails the head test is cleared on the clear path (0x27cc8).
    let mut block = RecordBlock::zeroed();
    {
        let record = block.get_mut(1).unwrap();
        record.set_word(offset::GATE, 1).unwrap();
        record.set_word(offset::KIND, 2).unwrap();
        record.set_word(offset::RESET, 5).unwrap();
        record.set_word(offset::SLOT, 9).unwrap();
    }
    let report = block.advance(&mut hook).unwrap();
    assert_eq!((report.advanced, report.cleared), (0, 1));
    for field in [offset::KIND, offset::RESET, offset::SLOT] {
        assert_eq!(
            block.get(1).unwrap().word(field).unwrap(),
            0,
            "field {field}"
        );
    }
}

#[test]
fn test_day_loop_advances_and_autosaves_at_60s() {
    // The counter and the deadline: `mov eax,[0xC4BC320]; inc eax; mov
    // [0xC4BC320],eax` (0x27b17–0x27b22) and `cmp [0xC4BC320],0x3C` /
    // `jge` (0x27cfb–0x27d03).
    assert_eq!(rules::DAY_COUNTER, 0xC4_BC320);
    assert_eq!(
        rules::DAY_COUNTER - 0xC4BC318,
        8,
        "day is +8 of the state block"
    );
    assert_eq!(rules::AUTOSAVE_DEADLINE, 60);
    assert_eq!(rules::DAYS_PER_WEEK, 7);
    assert_eq!(rules::DAY_MILESTONE, 36);

    // The labels the HUD and the slot builder produce (RVA 0x50910, 0x508d0,
    // 0x508fc).
    assert_eq!(rules::day_label(1), "DAY   1");
    assert_eq!(rules::day_label(60), "DAY   60");
    assert_eq!(rules::slot_label(1, true), "DATA  1  -AUTOSAVE-");
    assert_eq!(rules::slot_label(3, false), "DATA  3");
    // 21 slot records of 0xC18 bytes are the 0xFDF8 `save.dat` the save leaf
    // already refuses to read (0x30ae3 / 0x40f56).
    assert_eq!(rules::SAVE_SLOT_BYTES, 0xC18);
    assert_eq!(rules::SAVE_DAT_SLOTS, 21);
    assert_eq!(
        rules::SAVE_SLOT_BYTES * rules::SAVE_DAT_SLOTS,
        save::SAVE_DAT_BYTES
    );

    // Day 1: the counter advances, the HUD carries it, and the autosave slot is
    // written through the client's Save namespace.
    let (mut host, files) = host();
    let mut state = boot();
    let (first, slot) = state.advance_day(&mut host, CLIENT).unwrap();
    assert_eq!(first.day, 1);
    assert_eq!(first.hud, "DAY   1");
    assert!(
        first.scheduled,
        "day < 0x3C runs the schedule pass (0x27b26)"
    );
    assert!(first.deadline_open);
    assert_eq!(slot, Some(Slot::Autosave));
    {
        let files = files.lock().unwrap();
        assert_eq!(files.writes.len(), 1);
        assert_eq!(files.writes[0].0, Mount::Save);
        assert_eq!(files.writes[0].1, "prison_autosave.sav");
    }

    // The weekly flag is `day > 7 && day % 7 == 1` (0x27b67–0x27b8c): silent
    // through day 7, set on day 8, and set again on the day-36 milestone.
    let mut weekly = Vec::new();
    let mut milestones = Vec::new();
    let mut last = first;
    while state.day().day() < rules::AUTOSAVE_DEADLINE {
        let (change, slot) = state.advance_day(&mut host, CLIENT).unwrap();
        if change.weekly {
            weekly.push(change.day);
        }
        if change.milestone {
            milestones.push(change.day);
        }
        let expected = if change.deadline_open {
            Some(Slot::Autosave)
        } else {
            None
        };
        assert_eq!(
            slot, expected,
            "day {} writes iff the gate is open",
            change.day
        );
        last = change;
    }
    assert_eq!(last.day, rules::AUTOSAVE_DEADLINE);
    assert_eq!(weekly, vec![8, 15, 22, 29, 36, 43, 50, 57]);
    assert_eq!(milestones, vec![rules::DAY_MILESTONE]);
    assert_eq!(state.day().day(), 60);

    // At the deadline the gate at 0x27cfb closes: the counter has reached 0x3C,
    // so `jge` skips the full-state write.
    assert!(!last.deadline_open);
    assert!(!last.scheduled);
    let writes_before = files.lock().unwrap().writes.len();
    assert_eq!(writes_before, 59, "days 1..59 wrote, day 60 did not");
    let (after, slot) = state.advance_day(&mut host, CLIENT).unwrap();
    assert_eq!(after.day, 61);
    assert_eq!(slot, None);
    assert_eq!(files.lock().unwrap().writes.len(), writes_before);

    // The written autosave resumes the same state: the day counter and the
    // record block come back from the slot.
    let mut reopened = boot();
    let blob = save::read_slot(&mut host, CLIENT, Slot::Autosave)
        .unwrap()
        .unwrap();
    assert_eq!(
        blob.system,
        synthetic_system(),
        "the save carries system.dat"
    );
    reopened.restore_port(&blob.port).unwrap();
    assert_eq!(reopened.day().day(), 59);
    assert_eq!(
        reopened.port_bytes(),
        blob.port,
        "the port section round-trips"
    );
    assert!(
        reopened.restore_port(&blob.port[..3]).is_err(),
        "a short port section fails by name"
    );
}

#[test]
fn test_open_behaviour_fails_with_rva() {
    // Every unimplemented row refuses by name and RVA instead of standing in.
    let open: Vec<Behaviour> = BEHAVIOURS
        .iter()
        .copied()
        .filter(Behaviour::is_open)
        .collect();
    assert!(
        !open.is_empty(),
        "the inventory keeps unimplemented rows visible"
    );
    for row in &open {
        let text = format!("{:#}", row.require_implemented().unwrap_err());
        assert!(text.contains("Open"), "{text}");
        assert!(text.contains(row.name), "{text}");
        if row.rva == 0 {
            assert!(text.contains("census row"), "{text}");
        } else {
            assert!(text.contains(&format!("{:#x}", row.rva)), "{text}");
        }
    }
    // Implemented rows pass, and batch A owns the day/HUD and the slot rows;
    // batch C (08.8.3) appended its four flipped rows without renumbering.
    let implemented: Vec<&str> = BEHAVIOURS
        .iter()
        .filter(|row| !row.is_open())
        .map(|row| row.name)
        .collect();
    assert_eq!(
        implemented,
        vec![
            "day-progression-autosave-hud",
            "trust-screen",
            "dark-web-items",
            "outbreak-counters",
            "gallery-unlock",
            "save-slot-blobs",
        ]
    );
    for name in &implemented {
        rules::behaviour(name)
            .unwrap()
            .require_implemented()
            .unwrap();
    }
    assert_eq!(
        rules::behaviour("patient-records").unwrap().status,
        Status::Open
    );
    assert_eq!(rules::behaviour("patient-records").unwrap().size, Size::L);

    // An unknown row name is its own failure, not a silent "no behaviour".
    let text = format!("{:#}", rules::behaviour("trust-threshold").unwrap_err());
    assert!(text.contains("trust-threshold"), "{text}");

    // The per-record update the pass calls at 0x29480 has no implementation, so
    // a record that reaches it fails by name and call site.
    let mut state = GameState::new(synthetic_system(), OpenRecordHook);
    {
        let record = state.records_mut().get_mut(2).unwrap();
        record.set_word(offset::GATE, 1).unwrap();
        record.set_word(offset::HEAD, 1).unwrap();
        record.set_word(offset::HEAD_NEXT, 1).unwrap();
    }
    let text = format!("{:#}", state.pass().unwrap_err());
    assert!(text.contains("Open"), "{text}");
    assert!(text.contains("0x29480"), "{text}");
    assert!(text.contains("record 2"), "{text}");

    // The day counter's own deadline is implemented, so it does not fail.
    assert!(
        rules::behaviour("day-progression-autosave-hud")
            .unwrap()
            .require_implemented()
            .is_ok()
    );
}

/// Script for the batch-A replay: passes and days, batch B/C append more ops.
fn script() -> Vec<RuleOp> {
    let mut ops = vec![RuleOp::Pass, RuleOp::Day, RuleOp::Pass, RuleOp::Pass];
    ops.push(RuleOp::Day);
    ops.extend([RuleOp::Pass; 6]);
    ops.push(RuleOp::Day);
    ops
}

fn started_state() -> GameState<CountingHook> {
    let mut state = boot();
    for index in 0..rules::RECORD_COUNT {
        let record = state.records_mut().get_mut(index).unwrap();
        let base = index as u8;
        record.set_word(offset::GATE, i32::from(base % 2)).unwrap();
        record.set_word(offset::HEAD, 1).unwrap();
        record.set_word(offset::HEAD_NEXT, 1).unwrap();
        record
            .set_word(offset::COOLDOWN, i32::from(base % 3))
            .unwrap();
        record
            .set_word(offset::TRIGGER, i32::from(base % 2))
            .unwrap();
        record.set_word(offset::TIMER, i32::from(base % 4)).unwrap();
        record
            .set_word(-0x44, 0x0101_0101 * i32::from(base + 1))
            .unwrap();
    }
    state
}

fn run(state: &mut GameState<CountingHook>, ops: &[RuleOp]) -> (Transcript, Vec<u8>) {
    let (mut host, files) = host();
    let transcript = rules::replay(state, ops, &mut host, CLIENT).unwrap();
    let writes = files.lock().unwrap().writes.len();
    assert_eq!(writes, ops.iter().filter(|op| **op == RuleOp::Day).count());
    (transcript, state.port_bytes())
}

#[test]
fn test_rules_batch_a_replay_is_deterministic() {
    let ops = script();
    let first = run(&mut started_state(), &ops);
    let second = run(&mut started_state(), &ops);
    assert_eq!(
        first, second,
        "same start state and script, same transcript"
    );
    assert_eq!(first.0.lines.len(), ops.len());
    assert!(first.0.text().contains("day 1 "), "{}", first.0.text());
    assert!(first.0.text().contains("DATA  1  -AUTOSAVE-"));

    // The transcript really reflects the state: a different start state over the
    // same script produces a different trace.
    let mut other = started_state();
    for index in 0..rules::RECORD_COUNT {
        other
            .records_mut()
            .get_mut(index)
            .unwrap()
            .set_word(offset::GATE, 0)
            .unwrap();
    }
    let third = run(&mut other, &ops);
    assert_ne!(first.0, third.0, "a gated block is not the same trace");

    // The machine is the production entry: an admitted tick runs one record pass
    // through `TickHooks::advance_rules`.
    let mut host = Host {
        files: Arc::new(Mutex::new(Files::default())),
    };
    let mut machine = Machine::new(started_state());
    let frame = InputFrame {
        buttons_down: 0,
        buttons_pressed: 0,
        pointer_x: 0,
        pointer_y: 0,
    };
    for _ in 0..3 {
        machine.step(&mut host, frame, 64).unwrap();
    }
    assert_eq!(machine.ticks(), 3);
    assert_eq!(machine.hooks().passes(), 3, "one admitted tick, one pass");
    assert!(
        machine
            .hooks()
            .records()
            .get(1)
            .unwrap()
            .word(offset::STEP)
            .unwrap()
            > 0
    );
    assert_eq!(DayLoop::new().day(), 0);
}

// --- batch B (08.8.2) appends its tests below this line ---

// --- batch C (08.8.3) appends its tests below this line ---

// ---------------------------------------------------------------------------
// Batch C tests: the trust gate, the verbatim block, the screen replay
// ---------------------------------------------------------------------------

#[test]
fn test_trust_threshold_gates_at_100() {
    // `cmp $0x64, 0xC4BC684(%eax)` / `jl` at 0x28984–0x2898b; the same word
    // and immediate drive `cmovge` at 0x2891a–0x28924.
    assert_eq!(rules::trust::OFFSET, 0x28);
    assert_eq!(rules::trust::NATIVE_ADDR, 0xC4_BC684);
    assert_eq!(
        rules::trust::NATIVE_ADDR,
        rules::RECORD_BASE + rules::trust::OFFSET as u32,
        "the word is record base + 0x28"
    );
    assert_eq!(rules::trust::THRESHOLD, 100);
    assert_eq!(rules::trust::SCREEN_RVA, 0x42C9F);
    assert_eq!(rules::trust::PANEL_RVA, 0x23000);
    assert_eq!(rules::trust::LABELS.len(), 3);

    // Signed comparison: 99 is below, 100 opens the gate, negatives never do.
    assert!(!rules::trust::qualifies(0));
    assert!(!rules::trust::qualifies(99));
    assert!(rules::trust::qualifies(100));
    assert!(rules::trust::qualifies(101));
    assert!(rules::trust::qualifies(i32::MAX));
    assert!(!rules::trust::qualifies(-1));
    assert!(
        !rules::trust::qualifies(i32::MIN),
        "`jl` is signed, not `jb`"
    );

    let mut state = boot();
    state
        .records_mut()
        .get_mut(5)
        .unwrap()
        .set_word(rules::trust::OFFSET, 99)
        .unwrap();
    let below = state.trust_view(5).unwrap();
    assert_eq!((below.record, below.trust, below.qualifies), (5, 99, false));
    state
        .records_mut()
        .get_mut(5)
        .unwrap()
        .set_word(rules::trust::OFFSET, 100)
        .unwrap();
    let at = state.trust_view(5).unwrap();
    assert_eq!((at.trust, at.qualifies), (100, true));

    // Out of range fails by name instead of reading a neighbour.
    assert!(state.trust_view(rules::RECORD_COUNT).is_err());

    // The inventory row the screen belongs to is implemented now.
    let row = rules::behaviour("trust-screen").unwrap();
    assert_eq!(row.rva, rules::trust::SCREEN_RVA);
    assert_eq!(row.status, Status::Implemented);
    row.require_implemented().unwrap();
}

#[test]
fn test_unnamed_record_field_passes_through_verbatim() {
    // The trust word sits at byte 0x78 of the structure: [esi+0x28] plus the
    // 0x50 the pass's base pointer sits at (see `RECORD_BASE_OFFSET`).
    let mut record = Record::zeroed();
    record
        .set_word(rules::trust::OFFSET, 0x0201_0403u32 as i32)
        .unwrap();
    assert_eq!(
        &record.bytes()[0x78..0x7C],
        &[0x03, 0x04, 0x01, 0x02],
        "trust word lands at byte 0x78"
    );
    assert_eq!(
        &record.bytes()[0x80..0x84],
        &[0, 0, 0, 0],
        "the step word at +0x30 is a different word"
    );

    // Batch C adds one named word and renames none: no two offsets overlap.
    let mut offsets = vec![
        offset::GATE,
        offset::KIND,
        offset::MODE,
        offset::COOLDOWN,
        offset::SLOT,
        offset::RESET,
        offset::PENDING_A,
        offset::PENDING_B,
        offset::TIMER,
        offset::BRANCH,
        offset::TRIGGER,
        offset::COUNTER,
        offset::HEAD,
        offset::HEAD_NEXT,
        offset::STEP,
        rules::trust::OFFSET,
    ];
    offsets.sort_unstable();
    for pair in offsets.windows(2) {
        assert!(
            pair[1] - pair[0] >= 4,
            "offsets {} and {} overlap",
            pair[0],
            pair[1]
        );
    }
    // The onset HUD counts the very word the batch-A pass gates on; batch C
    // names the use, it does not rename batch A's field.
    assert_eq!(rules::outbreak::ONSET_WORD, offset::GATE);
    assert_eq!(rules::outbreak::ONSET_WORD + rules::RECORD_BASE_OFFSET, 0);

    // A patterned block survives a whole screen script byte for byte.
    let mut bytes = vec![0u8; rules::RECORD_BLOCK_BYTES];
    for (i, byte) in bytes.iter_mut().enumerate() {
        *byte = (i % 241) as u8;
    }
    let mut state = boot();
    for index in 0..rules::RECORD_COUNT {
        let start = index * rules::RECORD_STRIDE;
        let parsed = Record::parse(&bytes[start..start + rules::RECORD_STRIDE]).unwrap();
        *state.records_mut().get_mut(index).unwrap() = parsed;
        // Give the onset counter a value both format branches can take.
        state
            .records_mut()
            .get_mut(index)
            .unwrap()
            .set_word(offset::GATE, index as i32 % 12)
            .unwrap();
    }
    let before = state.records().bytes();
    let mut probe = Record::zeroed();
    {
        let record = state.records().get(4).unwrap();
        for field in [0x20, 0x44, rules::trust::OFFSET] {
            probe.set_word(field, record.word(field).unwrap()).unwrap();
        }
    }

    let ops = [
        ScreenOp::Trust(0),
        ScreenOp::Trust(4),
        ScreenOp::Trust(12),
        ScreenOp::Onset(0),
        ScreenOp::Onset(10),
        ScreenOp::DarkWeb,
        ScreenOp::Gallery,
        ScreenOp::Outing,
    ];
    let transcript = rules::replay_screens(&state, &ops).unwrap();
    assert_eq!(transcript.lines.len(), ops.len());

    assert_eq!(
        state.records().bytes(),
        before,
        "batch C reads the block, it never writes it"
    );
    let record = state.records().get(4).unwrap();
    for field in [0x20, 0x44, rules::trust::OFFSET] {
        assert_eq!(
            record.word(field).unwrap(),
            probe.word(field).unwrap(),
            "word {field} came back verbatim"
        );
    }
    // The unnamed words really carry data, so the comparison above is not a
    // row of zeros agreeing with a row of zeros.
    assert_ne!(record.word(0x20).unwrap(), 0);
    assert_ne!(record.word(0x44).unwrap(), 0);
    assert_eq!(
        state.records().get(4).unwrap().word(offset::GATE).unwrap(),
        4,
        "the onset word keeps the value the test set"
    );
}

/// Start state for the screen script: trust 80, 90, 100, 110 ... and onset
/// counts 0..11 across the block.
fn screen_state() -> GameState<CountingHook> {
    let mut state = boot();
    for index in 0..rules::RECORD_COUNT {
        let base = index as i32;
        let record = state.records_mut().get_mut(index).unwrap();
        record
            .set_word(rules::trust::OFFSET, 80 + base * 10)
            .unwrap();
        record.set_word(offset::GATE, base % 12).unwrap();
    }
    state
}

fn screen_script() -> Vec<ScreenOp> {
    vec![
        ScreenOp::Trust(0),
        ScreenOp::Trust(1),
        ScreenOp::Trust(2),
        ScreenOp::Onset(0),
        ScreenOp::Onset(11),
        ScreenOp::DarkWeb,
        ScreenOp::Gallery,
        ScreenOp::Outing,
        ScreenOp::Trust(12),
    ]
}

#[test]
fn test_rules_batch_c_replay_is_deterministic() {
    let ops = screen_script();
    let first = rules::replay_screens(&screen_state(), &ops).unwrap();
    let second = rules::replay_screens(&screen_state(), &ops).unwrap();
    assert_eq!(
        first, second,
        "same state and script, same screen transcript"
    );
    assert_eq!(first.lines.len(), ops.len());

    // The trace carries the measured words, so it is not a constant.
    let text = first.text();
    assert!(
        text.contains("trust record 0 value=80 qualifies=false"),
        "{text}"
    );
    assert!(
        text.contains("trust record 2 value=100 qualifies=true"),
        "the boundary record is the one at 100: {text}"
    );
    // Onset: below ten the table at 0x47C208 with a 12-byte stride, at or above
    // the format at 0x452410.
    assert!(
        text.contains("onset record 0 days=0 branch=table format=0x7c208"),
        "{text}"
    );
    assert!(
        text.contains("onset record 11 days=11 branch=formatted format=0x52410"),
        "{text}"
    );
    // The catalogue and the gallery containers are the measured ids.
    assert!(
        text.contains("dark-web labels=0x4ccbc,0x4cbd0,0x4caec"),
        "{text}"
    );
    assert!(
        text.contains("gallery containers=0x76504,0x766c0"),
        "{text}"
    );
    assert!(text.contains("outing stages=0>1>1>0 chosen=2"), "{text}");

    // A different start state produces a different trace.
    let mut other = screen_state();
    other
        .records_mut()
        .get_mut(1)
        .unwrap()
        .set_word(rules::trust::OFFSET, 150)
        .unwrap();
    let third = rules::replay_screens(&other, &ops).unwrap();
    assert_ne!(first, third, "a different trust word is a different trace");

    // Batch C's four rows are implemented by name; the examination flow stays
    // a named Open failure and is registered under ADR 0105.
    for name in [
        "trust-screen",
        "dark-web-items",
        "outbreak-counters",
        "gallery-unlock",
    ] {
        let row = rules::behaviour(name).unwrap();
        assert_eq!(row.status, Status::Implemented, "{name}");
        row.require_implemented().unwrap();
    }
    let exam = rules::behaviour("examination-flow").unwrap();
    assert_eq!(exam.status, Status::Open);
    let text = format!("{:#}", exam.require_implemented().unwrap_err());
    assert!(text.contains("0x10000a"), "{text}");
    assert!(text.contains("examination-flow"), "{text}");
}
