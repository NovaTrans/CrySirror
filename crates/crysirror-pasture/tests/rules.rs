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
    service::{
        ClientStorage, FileSystem, HostServices, InputFrame, SessionSeedMaterial, SessionSeedQuery,
        SessionSeedSource, SessionSeedState,
    },
    state::{ClientId, Command},
};
use crysirror_pasture::{
    data::{self, SystemTable},
    rules::{
        self, BEHAVIOURS, Actions, Behaviour, CountingHook, DayLoop, DayOp, DayState, Economy,
        GameState, Item, Navigation, OpenRecordHook, Purchase, Record, RecordBlock, Rolls, RuleOp,
        ScreenOp, Size, Status, Transcript, offset,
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
        assert_eq!(files.writes[0].1, "pasture_autosave.sav");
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
    // Implemented rows pass. Batch A owns the day/HUD and the slot rows; batch B
    // (08.8.2) adds the shop, the roll and the action/navigation rows; batch C
    // (08.8.3) adds the trust screen, the dark-web items, the outbreak counters
    // and the gallery unlock; 08.22 adds the dialogue sequencing state machine
    // and the decoded page scheduler. A batch that flips a row extends this
    // list, so no row can turn `Implemented` without its leaf showing up here.
    let implemented: Vec<&str> = BEHAVIOURS
        .iter()
        .filter(|row| !row.is_open())
        .map(|row| row.name)
        .collect();
    assert_eq!(
        implemented,
        vec![
            "dialogue-sequencing",
            "day-progression-autosave-hud",
            "trust-screen",
            "shop-economy",
            "dark-web-items",
            "outbreak-counters",
            "probability-rolls",
            "action-selection-navigation",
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

// ---------------------------------------------------------------------------
// Batch B fixtures
// ---------------------------------------------------------------------------

/// One fixed seed word for every batch-B stream.
const SEED: u32 = 0x1234_5678;

/// The batch-A host plus the session-seed service batch B draws its seed from.
///
/// Batch A's [`Host`] keeps the trait's default, so it is also the double for
/// "a host with no seed service": that path must fail by name, not read a clock.
struct SeededHost {
    host: Host,
    seed: u32,
}

impl SeededHost {
    fn new(seed: u32) -> (Self, Arc<Mutex<Files>>) {
        let (host, files) = host();
        (Self { host, seed }, files)
    }
}

/// One completed seed handover; the adapter's real host samples the words.
struct FixedSeed {
    client: ClientId,
    seed: u32,
}

impl SessionSeedQuery for FixedSeed {
    fn client(&self) -> ClientId {
        self.client
    }
    fn poll(&mut self) -> crysirror_core::Result<SessionSeedState> {
        Ok(SessionSeedState::Ready(SessionSeedMaterial {
            client: self.client,
            words: vec![self.seed],
        }))
    }
    fn cancel(&mut self) {}
}

impl FileSystem for SeededHost {
    fn read(&mut self, client: ClientId, path: &VfsPath) -> crysirror_core::Result<Vec<u8>> {
        self.host.read(client, path)
    }
    fn write_atomic(
        &mut self,
        client: ClientId,
        path: &VfsPath,
        data: &[u8],
    ) -> crysirror_core::Result<()> {
        self.host.write_atomic(client, path, data)
    }
}

impl HostServices for SeededHost {
    fn submit(&mut self, client: ClientId, commands: &[Command]) -> crysirror_core::Result<()> {
        self.host.submit(client, commands)
    }
    fn now_ms(&self) -> u64 {
        self.host.now_ms()
    }
    fn storage(&mut self, client: ClientId) -> crysirror_core::Result<Arc<dyn ClientStorage>> {
        self.host.storage(client)
    }
    fn begin_session_seed(
        &mut self,
        client: ClientId,
        source: SessionSeedSource,
    ) -> crysirror_core::Result<Box<dyn SessionSeedQuery>> {
        assert_eq!(
            source,
            SessionSeedSource::Os { words: 1 },
            "srand takes one u32, so the port asks for one seed word"
        );
        Ok(Box::new(FixedSeed {
            client,
            seed: self.seed,
        }))
    }
}

/// Synthetic shop catalogue: three rows, no game data.
fn catalogue() -> Vec<Item> {
    vec![
        Item {
            unit_price: 250,
            held: 0,
        },
        Item {
            unit_price: 4_000,
            held: 3,
        },
        Item {
            unit_price: 1_200,
            held: 7,
        },
    ]
}

fn day_state(rolls: Rolls) -> DayState {
    DayState::new(
        Economy::new(5_000, catalogue()),
        Actions::new(vec![1, 4, 9]),
        Navigation::new(vec![1, 2, 7], 0).unwrap(),
        rolls,
    )
}

/// Script for the batch-B replay: two purchases, two action choices, three rolls
/// and three days, so every batch-B step and batch A's day path both run.
fn day_script() -> Vec<DayOp> {
    vec![
        DayOp::Day,
        DayOp::Choose { index: 0 },
        DayOp::Buy {
            item: 0,
            quantity: 3,
        },
        DayOp::Travel { room: 7 },
        DayOp::Roll { percent: 50 },
        DayOp::Day,
        DayOp::Choose { index: 2 },
        DayOp::Buy {
            item: 2,
            quantity: 1,
        },
        DayOp::Roll { percent: 30 },
        DayOp::Roll { percent: 80 },
        DayOp::Travel { room: 1 },
        DayOp::Day,
    ]
}

fn run_day(ops: &[DayOp], rolls: Rolls) -> (Transcript, Vec<u8>, Vec<u8>, usize) {
    let (mut host, files) = SeededHost::new(SEED);
    let mut game = started_state();
    let mut day = day_state(rolls);
    let transcript = rules::replay_day(&mut day, &mut game, ops, &mut host, CLIENT).unwrap();
    let writes = files.lock().unwrap().writes.len();
    (transcript, day.port_bytes(), game.port_bytes(), writes)
}

// ---------------------------------------------------------------------------
// Batch B tests
// ---------------------------------------------------------------------------

#[test]
fn test_economy_purchase_applies_unit_price() {
    // The shop row of §4.4: entry 0x19520, row 0x1a720, and the `%d.%dK`
    // amount label at 0x1dfc5 (the six labels are game text; the doc spells
    // them, this test pins the arithmetic).
    let row = rules::behaviour("shop-economy").unwrap();
    assert_eq!(row.status, Status::Implemented);
    assert_eq!(row.rva, 0x19520);
    row.require_implemented().unwrap();

    let mut economy = Economy::new(5_000, catalogue());
    assert_eq!(economy.funds(), 5_000);
    assert_eq!(economy.held(0).unwrap(), 0);

    // Cost = unit price x purchase quantity: 250 x 3 = 750, paid out of the
    // research funds and added to the held quantity on the same row.
    let purchase = economy.purchase(0, 3).unwrap();
    assert_eq!(
        purchase,
        Purchase {
            item: 0,
            quantity: 3,
            cost: 750,
            funds: 4_250,
            held: 3,
        }
    );
    assert_eq!(economy.funds(), 4_250);
    assert_eq!(economy.held(0).unwrap(), 3);

    // The held quantity accumulates and the other rows are untouched.
    let again = economy.purchase(0, 2).unwrap();
    assert_eq!((again.cost, again.funds, again.held), (500, 3_750, 5));
    assert_eq!(economy.held(1).unwrap(), 3);
    assert_eq!(economy.held(2).unwrap(), 7);

    // A row with its own unit price and held quantity buys at its own price.
    let third = economy.purchase(2, 1).unwrap();
    assert_eq!((third.cost, third.funds, third.held), (1_200, 2_550, 8));
    assert_eq!(economy.held(2).unwrap(), 8);

    // `%d.%dK`: whole thousands, then the hundreds digit, truncated.
    assert_eq!(rules::funds_label(0), "0.0K");
    assert_eq!(rules::funds_label(999), "0.9K");
    assert_eq!(rules::funds_label(1_000), "1.0K");
    assert_eq!(rules::funds_label(2_550), "2.5K");
    assert_eq!(rules::funds_label(12_345), "12.3K");
    assert_eq!(rules::funds_label(999_999), "999.9K");
}

#[test]
fn test_rand_roll_is_reproducible_from_seed() {
    // The census anchors and the single seed site (§4.4: 92 `rand` sites in 46
    // bodies, `srand` at 0x41017).
    let row = rules::behaviour("probability-rolls").unwrap();
    assert_eq!(row.status, Status::Implemented);
    assert_eq!(row.rva, rules::RAND_SITES[0]);
    assert_eq!(rules::SRAND_SITE, 0x41017);
    assert_eq!(rules::ROLL_PERCENT, 100);
    assert_eq!(rules::RAND_SITES.len(), 7);
    assert!(
        rules::RAND_SITES.windows(2).all(|pair| pair[0] < pair[1]),
        "{:?}",
        rules::RAND_SITES
    );

    // Same seed words, same draws.
    let mut first = Rolls::with_seed(SEED);
    let mut second = Rolls::with_seed(SEED);
    let mut draws = Vec::new();
    for _ in 0..64 {
        let draw = first.below(rules::ROLL_PERCENT).unwrap();
        assert_eq!(second.below(rules::ROLL_PERCENT).unwrap(), draw);
        assert!(draw < rules::ROLL_PERCENT, "draw {draw} out of range");
        draws.push(draw);
    }
    assert!(
        draws.windows(2).any(|pair| pair[0] != pair[1]),
        "the stream is not a constant"
    );

    // A different seed draws a different stream.
    let mut other = Rolls::with_seed(SEED ^ 1);
    let mut differences = 0;
    for draw in &draws {
        if other.below(rules::ROLL_PERCENT).unwrap() != *draw {
            differences += 1;
        }
    }
    assert!(differences > 0, "a different seed draws different rolls");

    // `rand() % 100 < threshold`, including both bounds and the refusals.
    let mut rolls = Rolls::with_seed(SEED);
    assert!(!rolls.outcome(0).unwrap().1, "a 0% gate never passes");
    assert!(rolls.outcome(rules::ROLL_PERCENT).unwrap().1, "a 100% gate always passes");
    assert!(
        rolls.outcome(rules::ROLL_PERCENT + 1).is_err(),
        "a threshold outside the roll is refused"
    );
    assert!(rolls.below(0).is_err(), "rand() % 0 is refused");

    // Distribution: 1,000 fixed-seed rolls behind a 50% gate land near half and
    // cover both halves of the range. Fixed seed, so this cannot flake.
    let mut rolls = Rolls::with_seed(SEED);
    let mut hits = 0;
    let (mut seen_low, mut seen_high) = (false, false);
    for _ in 0..1_000 {
        let (drawn, outcome) = rolls.outcome(50).unwrap();
        hits += usize::from(outcome);
        seen_low |= drawn < 50;
        seen_high |= drawn >= 50;
    }
    assert!((400..=600).contains(&hits), "a 50% gate drew {hits}/1000");
    assert!(seen_low && seen_high, "both halves of the range appear");

    // The production seed path: the host's session seed, not the tick count.
    let (mut seeded, _) = SeededHost::new(SEED);
    let mut from_host = Rolls::from_host(&mut seeded, CLIENT).unwrap();
    assert!(
        from_host.below(rules::ROLL_PERCENT).is_err(),
        "a roll before the seed arrives fails instead of reading a clock"
    );
    assert!(from_host.ready().unwrap(), "the host's seed word opens the stream");
    let mut reference = Rolls::with_seed(SEED);
    for _ in 0..16 {
        assert_eq!(
            from_host.below(rules::ROLL_PERCENT).unwrap(),
            reference.below(rules::ROLL_PERCENT).unwrap(),
            "the session seed word is the seed"
        );
    }
    // A host without the seed service fails by name, so the port can never fall
    // back to ambient time.
    let (mut plain, _) = host();
    let error = Rolls::from_host(&mut plain, CLIENT)
        .err()
        .expect("a host without the seed service has no stream");
    assert!(
        format!("{error:#}").contains("session seed"),
        "{error:#}"
    );
}

#[test]
fn test_purchase_beyond_funds_is_rejected() {
    let mut economy = Economy::new(500, catalogue());

    // 4,000 > 500: refused by name, and neither the funds nor the holdings move.
    let text = format!("{:#}", economy.purchase(1, 1).unwrap_err());
    assert!(text.contains("cost"), "{text}");
    assert!(text.contains("research funds"), "{text}");
    assert_eq!(economy.funds(), 500, "a refused purchase keeps the funds");
    assert_eq!(
        economy.held(1).unwrap(),
        3,
        "a refused purchase keeps the held quantity"
    );

    // The refusal is stable: nothing was written on the failed attempt.
    assert!(economy.purchase(1, 1).is_err());
    assert_eq!((economy.funds(), economy.held(1).unwrap()), (500, 3));

    // A zero purchase quantity and an unknown row are named failures.
    let text = format!("{:#}", economy.purchase(0, 0).unwrap_err());
    assert!(text.contains("purchase quantity"), "{text}");
    let text = format!("{:#}", economy.purchase(9, 1).unwrap_err());
    assert!(text.contains("shop item 9"), "{text}");

    // A cost that does not fit a word is refused before the funds move.
    let mut huge = Economy::new(u32::MAX, vec![Item {
        unit_price: u32::MAX,
        held: 0,
    }]);
    let text = format!("{:#}", huge.purchase(0, 2).unwrap_err());
    assert!(text.contains("cost"), "{text}");
    assert_eq!(huge.funds(), u32::MAX, "an overflowing cost keeps the funds");
    assert_eq!(huge.held(0).unwrap(), 0);

    // A held quantity that does not fit a word is refused before the funds move.
    let mut full = Economy::new(10, vec![Item {
        unit_price: 1,
        held: u32::MAX,
    }]);
    let text = format!("{:#}", full.purchase(0, 1).unwrap_err());
    assert!(text.contains("held quantity"), "{text}");
    assert_eq!(full.funds(), 10, "an overflowing held quantity keeps the funds");
    assert_eq!(full.held(0).unwrap(), u32::MAX);
}

#[test]
fn test_rules_batch_b_replay_is_deterministic() {
    let ops = day_script();
    let (first, first_bytes, _, first_writes) = run_day(&ops, Rolls::with_seed(SEED));
    let (second, second_bytes, _, second_writes) = run_day(&ops, Rolls::with_seed(SEED));
    assert_eq!(
        first, second,
        "same start state, script and seed, same transcript"
    );
    assert_eq!(first_bytes, second_bytes, "same state, same save section");
    assert_eq!(first.lines.len(), ops.len());

    let text = first.text();
    assert!(text.contains("day 1 "), "{text}");
    assert!(text.contains("buy item=0 quantity=3 cost=750"), "{text}");
    assert!(text.contains("buy item=2 quantity=1 cost=1200"), "{text}");
    assert!(text.contains("action index=0 id=1"), "{text}");
    assert!(text.contains("travel room=7"), "{text}");
    assert!(text.contains("roll "), "{text}");
    // The day advance still runs batch A's measured autosave path, and it clears
    // the day's action.
    assert!(text.contains("slot=DATA  1  -AUTOSAVE-"), "{text}");
    assert!(text.contains("action=none"), "{text}");
    assert_eq!(
        first_writes,
        ops.iter().filter(|op| matches!(op, DayOp::Day)).count(),
        "one day, one write"
    );
    assert_eq!(first_writes, second_writes);

    // The transcript really tracks the state: a different seed draws different
    // rolls over the same script.
    let (other, other_bytes, _, _) = run_day(&ops, Rolls::with_seed(SEED ^ 1));
    assert_ne!(first, other, "a different seed is a different trace");
    assert_ne!(first_bytes, other_bytes);

    // The save sections resume the run: batch B's funds, room and stream carry on
    // where they were even though the restored state starts on another seed, and
    // batch A's day counter comes back from its own section.
    let split = 6;
    let (head, head_bytes, head_game, _) = run_day(&ops[..split], Rolls::with_seed(SEED));
    let mut resumed = day_state(Rolls::with_seed(SEED ^ 0xFFFF));
    resumed.restore_port(&head_bytes).unwrap();
    let (mut host, files) = SeededHost::new(SEED);
    let mut game = started_state();
    game.restore_port(&head_game).unwrap();
    let tail = rules::replay_day(&mut resumed, &mut game, &ops[split..], &mut host, CLIENT).unwrap();
    assert_eq!(head.lines, first.lines[..split], "the head replays");
    assert_eq!(tail.lines, first.lines[split..], "the tail continues");
    assert_eq!(resumed.port_bytes(), first_bytes, "the section round-trips");
    assert_eq!(
        files.lock().unwrap().writes.len(),
        ops[split..]
            .iter()
            .filter(|op| matches!(op, DayOp::Day))
            .count()
    );

    // A truncated section fails by name before anything is replaced.
    let text = format!("{:#}", resumed.restore_port(&head_bytes[..head_bytes.len() - 1]).unwrap_err());
    assert!(text.contains("batch-B port section"), "{text}");
    assert_eq!(resumed.port_bytes(), first_bytes, "a refused section changes nothing");

    // The §4.4 row batch B owns is no longer `Open`.
    let row = rules::behaviour("action-selection-navigation").unwrap();
    assert_eq!(row.status, Status::Implemented);
    assert_eq!(row.rva, 0x43575);
    row.require_implemented().unwrap();
}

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
