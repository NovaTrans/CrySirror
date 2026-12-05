//! Event/data driver tests: the `data.dts` data section, the command-record
//! grammar and the frame machine. Every fixture is hand-built from the grammar
//! `docs/native-api/srpgstudio.md` ("06.7 the data section after the store run")
//! states; no game data is read into the repository and nothing under a copy is
//! written.

use std::io::Cursor;
use std::path::PathBuf;

use crysirror_core::path::VfsPath;
use crysirror_core::service::{FileSystem, HostServices, InputFrame};
use crysirror_core::state::{ClientId, Command};
use crysirror_core::vm::{VmAdapter, VmYield};
use crysirror_runtime::model::ClientSpec;
use crysirror_runtime::runtime::VmFactory;
use crysirror_srpgstudio::adapter::{ENGINE_ID, Factory, SATD_CONTAINER};
use crysirror_srpgstudio::archive::sdts::{
    DATA_BASE, GROUP_TABLE_LEN, GROUP_TABLE_OFFSET, HEADER_LEN, MAGIC, NAME_LENGTH_OFFSET, VERSION,
    read_data_section, read_header, read_store_run,
};
use crysirror_srpgstudio::census::GAME_DIR_ENV;
use crysirror_srpgstudio::crypto::{
    MATERIAL_DYNAMIC, decrypt_record, derive_data_schedule, record_material,
};
use crysirror_srpgstudio::event::{
    Answer, COMMAND_CLASSES, CommandRecord, DataSection, Field, Frame, LEAD_SKIP, MOVE_CONTINUE,
    MOVE_END, Machine, Phase, Value, built_by_factory, command_class, decode_record_list,
};

/// The 16-byte key copy a fixture section starts with. The real section carries
/// `system.dat[8..24]`; a fixture only has to be self-consistent.
const MATERIAL: [u8; 16] = [
    0xB7, 0x0A, 0xD2, 0x16, 0xC0, 0xAC, 0x83, 0x60, 0xC7, 0x8B, 0xC3, 0xC3, 0xCA, 0x23, 0x84, 0x25,
];

fn utf16(text: &str) -> Vec<u8> {
    text.encode_utf16().flat_map(|unit| unit.to_le_bytes()).collect()
}

fn utf16z(text: &str) -> Vec<u8> {
    let mut bytes = utf16(text);
    bytes.extend_from_slice(&[0, 0]);
    bytes
}

/// One text field: `u32` byte length and the UTF-16LE bytes.
fn text(value: &str) -> Vec<u8> {
    let body = utf16(value);
    let mut bytes = (body.len() as u32).to_le_bytes().to_vec();
    bytes.extend_from_slice(&body);
    bytes
}

fn words(values: &[u32]) -> Vec<u8> {
    values.iter().flat_map(|value| value.to_le_bytes()).collect()
}

/// One record: the `u32` `loadDataList` reads into the object's `+8`, then the
/// class fields in read order.
fn record(index: u32, fields: &[Vec<u8>]) -> Vec<u8> {
    let mut bytes = index.to_le_bytes().to_vec();
    for field in fields {
        bytes.extend_from_slice(field);
    }
    bytes
}

/// One class list: `u32 count` and the records in stored order.
fn list(records: &[Vec<u8>]) -> Vec<u8> {
    let mut bytes = (records.len() as u32).to_le_bytes().to_vec();
    for record in records {
        bytes.extend_from_slice(record);
    }
    bytes
}

/// A plaintext data section: the key copy, the leading word, then the lists.
///
/// A `0xFF` lead skips one more word, so the fixture carries it.
fn section(lists: &[&[u8]], lead: u32) -> Vec<u8> {
    let mut bytes = MATERIAL.to_vec();
    bytes.extend_from_slice(&lead.to_le_bytes());
    if lead == LEAD_SKIP {
        bytes.extend_from_slice(&0u32.to_le_bytes());
    }
    for list in lists {
        bytes.extend_from_slice(list);
    }
    bytes
}

/// The cursor the loaders receive in a fixture section built with `lead`.
fn lists_start(lead: u32) -> usize {
    if lead == LEAD_SKIP { 0x18 } else { 0x14 }
}

/// Header with the store run at [HEADER_LEN], padded to [HEADER_LEN].
fn header() -> Vec<u8> {
    let mut bytes = vec![0u8; HEADER_LEN as usize];
    bytes[0..4].copy_from_slice(&MAGIC);
    bytes[4..8].copy_from_slice(&VERSION.to_le_bytes());
    bytes[0x08..0x0C].copy_from_slice(&0x524u32.to_le_bytes());
    for index in 0..GROUP_TABLE_LEN {
        let at = GROUP_TABLE_OFFSET as usize + index * 4;
        bytes[at..at + 4].copy_from_slice(&((HEADER_LEN - DATA_BASE) as u32).to_le_bytes());
    }
    let name = utf16z("genndai32W");
    bytes[NAME_LENGTH_OFFSET as usize..NAME_LENGTH_OFFSET as usize + 4]
        .copy_from_slice(&(name.len() as u32).to_le_bytes());
    bytes[0xF4..0xF4 + name.len()].copy_from_slice(&name);
    bytes
}

/// One name-indexed store carrying a single record, so the store run is exact.
fn store() -> Vec<u8> {
    let name = utf16z("base\\base-top.js");
    let data = b"var root = root;";
    let mut bytes = 1u32.to_le_bytes().to_vec();
    bytes.extend_from_slice(&(name.len() as u32).to_le_bytes());
    bytes.extend_from_slice(&name);
    bytes.extend_from_slice(&(data.len() as u32).to_le_bytes());
    bytes.extend_from_slice(data);
    bytes
}

/// A whole `data.dts`: header, one store run, then the encrypted section.
fn container(plaintext: &[u8]) -> Vec<u8> {
    let store = store();
    let mut bytes = header();
    bytes.extend_from_slice(&store);
    // The header's end of the store run is where the section starts.
    let end = (bytes.len() as u64 - DATA_BASE) as u32;
    bytes[0x14..0x18].copy_from_slice(&end.to_le_bytes());
    let stored = decrypt_record(&derive_data_schedule(), plaintext).expect("RC4 is symmetric");
    bytes.extend_from_slice(&stored);
    bytes
}

/// One list whose single record carries hand-picked words and text length, so
/// the truncation and odd-length refusals can be exercised.
fn list_with_text_length(index: u32, values: &[u32], len: u32) -> Vec<u8> {
    let mut bytes = 1u32.to_le_bytes().to_vec();
    bytes.extend_from_slice(&index.to_le_bytes());
    bytes.extend_from_slice(&words(values));
    bytes.extend_from_slice(&len.to_le_bytes());
    bytes.extend_from_slice(&utf16("x"));
    bytes
}

#[test]
fn srpg_event_driver_decodes_data_records() -> anyhow::Result<()> {
    // Type 101 (`MessageTitle`, `0x486AF0`): two words then one text.
    let titles = list(&[
        record(7, &[words(&[1, 2]), text("新規イベント")]),
        record(8, &[words(&[0, 0]), text("")]),
    ]);
    // Type 3 (`StillMessage`, `0x486C50`): two words, a third while the tag
    // reaches 0x40F, then one text.
    let stills = list(&[record(9, &[words(&[3, 4, 5]), text("！？　あれは！！")])]);
    // Type 100 (`MessageScroll`, `0x486A60`): four words then one text.
    let scrolls = list(&[record(10, &[words(&[6, 7, 8, 9]), text("新規スイッチ")])]);
    let plaintext = section(&[&titles, &stills, &scrolls], 238);

    // The section is reached through the container: `payload_end` to the file
    // end, one keystream under `_dynamic`.
    let file = container(&plaintext);
    let mut cursor = Cursor::new(&file);
    let header = read_header(&mut cursor)?;
    let stores = read_store_run(&mut cursor, *header.groups.last().expect("group table"), header.payload_end)?;
    assert_eq!(stores.len(), 1);
    let decrypted = read_data_section(&mut cursor, &header, Some(&derive_data_schedule()))?;
    assert_eq!(decrypted, plaintext, "the section decrypts to the plaintext");
    let without_schedule = read_data_section(&mut cursor, &header, None)
        .expect_err("the section is a keystream without a schedule");
    assert!(without_schedule.to_string().contains("_dynamic") || without_schedule.to_string().contains("key schedule"), "{without_schedule}");

    let opened = DataSection::open(decrypted, &MATERIAL)?;
    assert_eq!(opened.lead(), 238);
    assert_eq!(opened.cursor(), 0x14, "no 0xFF lead, so no skipped word");
    assert_eq!(opened.material(), &MATERIAL);

    let first = opened.command_list(101, 0x524)?;
    assert_eq!(first.class.class, "MessageTitle");
    assert_eq!(first.class.load, 0x486AF0);
    assert_eq!(first.records.len(), 2);
    assert_eq!(first.records[0].index, 7);
    assert_eq!(
        first.records[0].values,
        vec![
            Value::Word(1),
            Value::Word(2),
            Value::Text("新規イベント".to_string())
        ]
    );
    assert_eq!(first.records[0].offset, 0x18);
    assert_eq!(first.records[1].index, 8);
    assert_eq!(first.records[1].texts(), vec![""]);
    // `0x14` count word, then 28 + 16 bytes of records.
    assert_eq!(first.end, 0x44);

    // The next list starts exactly where the previous one ended.
    let second = decode_record_list(opened.bytes(), first.end, 3, 0x524)?;
    assert_eq!(second.class.class, "StillMessage");
    assert_eq!(second.records.len(), 1);
    assert_eq!(second.records[0].values[2], Value::Word(5));
    assert_eq!(second.records[0].texts(), vec!["！？　あれは！！"]);

    // Below the tag threshold `[0x503268] >= 0x40F` the third word is not part
    // of the record, so such a copy's bytes are two words and the text.
    assert_eq!(command_class(3)?.fields_at(0x300).len(), 3);
    assert_eq!(command_class(3)?.fields_at(0x524).len(), 4);
    let older = section(
        &[&list(&[record(9, &[words(&[3, 4]), text("！？　あれは！！")])])],
        238,
    );
    let ungated = decode_record_list(&older, lists_start(238), 3, 0x300)?;
    assert_eq!(ungated.records[0].words(), vec![3, 4]);
    assert_eq!(ungated.records[0].texts(), vec!["！？　あれは！！"]);
    assert_eq!(
        second.end - first.end,
        ungated.end - lists_start(238) + 4,
        "the gated word is the only difference in length"
    );

    let third = decode_record_list(opened.bytes(), second.end, 100, 0x524)?;
    assert_eq!(third.class.class, "MessageScroll");
    assert_eq!(third.records[0].words(), vec![6, 7, 8, 9]);
    assert_eq!(third.records[0].texts(), vec!["新規スイッチ"]);
    assert_eq!(
        third.end,
        opened.bytes().len(),
        "the walk lands on the section end"
    );

    // The five read classes are the ones with a declared field order.
    let ids: Vec<u32> = COMMAND_CLASSES.iter().map(|class| class.id).collect();
    assert_eq!(ids, vec![1, 3, 100, 101, 103]);
    let erase = command_class(1)?;
    assert_eq!(erase.class, "MessageErase");
    assert_eq!(erase.load, 0x486B80);
    assert_eq!(erase.fields, &[Field::Word, Field::Word, Field::Word]);
    assert_eq!(command_class(100)?.fields.len(), 5);
    assert_eq!(command_class(103)?.fields, &[Field::Word, Field::Word]);
    Ok(())
}

#[test]
fn srpg_event_driver_unknown_command_fails_visibly() {
    let bytes = section(&[&list(&[])], 238);

    // An id the factory does not build is the engine's own `no command %d`.
    let unknown = decode_record_list(&bytes, 0x14, 123, 0x524).expect_err("123 is no command");
    assert!(unknown.to_string().contains("no command 123"), "{unknown}");
    assert!(unknown.to_string().contains("0x14"), "the offset: {unknown}");
    assert!(!built_by_factory(123));
    assert!(!built_by_factory(0));

    // An id the factory builds without a read `load` is a named gap, not a
    // borrowed neighbour's layout.
    assert!(built_by_factory(2));
    let unread = decode_record_list(&bytes, 0x14, 2, 0x524).expect_err("type 2 has no read load");
    assert!(unread.to_string().contains("type 2"), "{unread}");
    assert!(
        unread.to_string().contains("not established"),
        "the gap is named: {unread}"
    );
    assert!(unread.to_string().contains("SATD-srpgstudio-event-params"), "{unread}");

    // The one class whose `load` was read as a prefix refuses instead of
    // decoding half a record.
    assert!(built_by_factory(103));
    let prefix = decode_record_list(&bytes, 0x14, 103, 0x524).expect_err("ChoiceShow is a prefix");
    assert!(prefix.to_string().contains("ChoiceShow"), "{prefix}");
    assert!(prefix.to_string().contains("cannot be decoded"), "{prefix}");

    // A class with no store cycle never runs: `MessageErase` is not one of the
    // 32 `eventcommand\` classes this copy ships.
    let erases = list(&[record(1, &[words(&[0, 0, 0])])]);
    let decoded = decode_record_list(&section(&[&erases], 238), 0x14, 1, 0x524)
        .expect("type 1 decodes");
    assert_eq!(decoded.records.len(), 1);
    let no_cycle = Machine::new(decoded).expect_err("no store class implements the cycle");
    assert!(no_cycle.to_string().contains("MessageErase"), "{no_cycle}");
    assert!(no_cycle.to_string().contains("cycle"), "{no_cycle}");
}

#[test]
fn srpg_event_driver_frames_are_deterministic() -> anyhow::Result<()> {
    // Two commands of type 101: the first takes a `CONTINUE` before its `END`,
    // the second ends on its first move.
    let titles = list(&[
        record(7, &[words(&[1, 2]), text("新規イベント")]),
        record(8, &[words(&[3, 4]), text("新規スイッチ")]),
    ]);
    let bytes = section(&[&titles], 238);
    let decoded = decode_record_list(&bytes, 0x14, 101, 0x524)?;

    // The answer script: record 7 takes one `CONTINUE` before its `END`, every
    // other command ends on its first move. It is a pure function of the record
    // and the phase sequence, so two machines see the same answers.
    fn scripted() -> impl FnMut(&CommandRecord, Phase) -> anyhow::Result<Answer> {
        let mut continues = 0u32;
        move |command, phase| match phase {
            Phase::Enter => Ok(Answer::Enter(true)),
            Phase::Move if command.index == 7 && continues == 0 => {
                continues += 1;
                Ok(Answer::Move(MOVE_CONTINUE))
            }
            Phase::Move => Ok(Answer::Move(MOVE_END)),
            Phase::Done => anyhow::bail!("a finished cycle takes no call"),
        }
    }

    let mut first = Machine::new(decoded.clone())?;
    assert_eq!(first.current().map(|command| command.index), Some(7));
    assert_eq!(first.phase(), Phase::Enter);
    let trace = first.run(&mut scripted(), 16)?;
    assert_eq!(
        trace,
        vec![
            Frame::Ran {
                record: 0,
                type_id: 101,
                phase: Phase::Enter,
                answer: Answer::Enter(true),
                moves: 0,
            },
            Frame::Ran {
                record: 0,
                type_id: 101,
                phase: Phase::Move,
                answer: Answer::Move(MOVE_CONTINUE),
                moves: 1,
            },
            Frame::Ran {
                record: 0,
                type_id: 101,
                phase: Phase::Move,
                answer: Answer::Move(MOVE_END),
                moves: 1,
            },
            Frame::Ran {
                record: 1,
                type_id: 101,
                phase: Phase::Enter,
                answer: Answer::Enter(true),
                moves: 0,
            },
            Frame::Ran {
                record: 1,
                type_id: 101,
                phase: Phase::Move,
                answer: Answer::Move(MOVE_END),
                moves: 0,
            },
            Frame::End,
        ]
    );
    assert!(first.finished());
    assert_eq!(first.frames(), 5);
    assert_eq!(first.frame(Answer::Enter(true))?, Frame::End, "a parked machine keeps answering its end");

    // A second machine over the same list and the same answers reaches the same
    // frames, byte for byte.
    let mut second = Machine::new(decoded)?;
    assert_eq!(second.run(&mut scripted(), 16)?, trace);
    assert_eq!(second.frames(), first.frames());

    // The budget charges the tick, not the ceiling: two frames, no end yet.
    let mut third = Machine::new(decode_record_list(&bytes, 0x14, 101, 0x524)?)?;
    let budgeted = third.run(&mut scripted(), 2)?;
    assert_eq!(budgeted.len(), 2);
    assert!(!third.finished());
    assert_eq!(third.phase(), Phase::Move);
    assert_eq!(third.run(&mut scripted(), 16)?.last(), Some(&Frame::End));
    assert!(third.finished());

    // A `NOTENTER` answer ends its command at once, with no move call.
    let mut never = Machine::new(decode_record_list(&bytes, 0x14, 101, 0x524)?)?;
    let mut refusing = |_: &CommandRecord, _: Phase| -> anyhow::Result<Answer> {
        Ok(Answer::Enter(false))
    };
    let frames = never.run(&mut refusing, 1)?;
    assert_eq!(frames.len(), 1);
    assert_eq!(never.current().map(|command| command.index), Some(8));

    // An answer whose phase does not match its cycle fails by name.
    let mut mismatched = Machine::new(decode_record_list(&bytes, 0x14, 101, 0x524)?)?;
    let error = mismatched
        .frame(Answer::Move(MOVE_END))
        .expect_err("the cycle is entering");
    assert!(error.to_string().contains("Enter"), "{error}");
    // And so does a `MoveResult` outside the engine's vocabulary.
    let mut outside = Machine::new(decode_record_list(&bytes, 0x14, 101, 0x524)?)?;
    outside.frame(Answer::Enter(true))?;
    let error = outside
        .frame(Answer::Move(7))
        .expect_err("7 is not a MoveResult");
    assert!(error.to_string().contains('7'), "{error}");
    Ok(())
}

#[test]
fn srpg_event_driver_data_key_is_the_documented_one() {
    // `_dynamic` is 8 characters, so `CryptHashData` takes its first 8 UTF-16
    // bytes, exactly as the `_dummy` envelope does.
    let literal: Vec<u8> = "_dynamic".encode_utf16().flat_map(|unit| unit.to_le_bytes()).collect();
    assert_eq!(&literal[..8], &MATERIAL_DYNAMIC);
    let schedule = derive_data_schedule();
    assert_eq!(schedule.key_hex(), "004e8ec9234705fbaeb7452cab2e70e5");
    assert_eq!(schedule.alg, crysirror_srpgstudio::crypto::KeyAlg::Rc4);
    assert!(schedule.mask.is_none(), "the data section carries no mask");
}

#[test]
fn srpg_event_driver_section_self_proof_is_checked() -> anyhow::Result<()> {
    let bytes = section(&[&list(&[])], 238);
    let opened = DataSection::open(bytes.clone(), &MATERIAL).expect("the self-proof holds");
    assert_eq!(opened.lead(), 238);
    assert_eq!(opened.cursor(), 0x14);

    // A different key material means the key or the boundary is wrong, and the
    // error names both sides instead of decoding a keystream.
    let mut wrong = MATERIAL;
    wrong[0] ^= 0xFF;
    let error = DataSection::open(bytes.clone(), &wrong).expect_err("the material must match");
    assert!(error.to_string().contains("system.dat[8..24]"), "{error}");
    assert!(error.to_string().contains("_dynamic"), "{error}");

    // A `0xFF` lead skips one more word before the loaders.
    let skipped = section(&[&list(&[record(1, &[words(&[0, 0]), text("")])])], LEAD_SKIP);
    let skipped = DataSection::open(skipped, &MATERIAL).expect("a 0xFF lead is legal");
    assert_eq!(skipped.lead(), LEAD_SKIP);
    assert_eq!(skipped.cursor(), 0x18);
    assert_eq!(skipped.command_list(101, 0x524)?.records.len(), 1);

    // A section shorter than its hand-off is a named error.
    let short = DataSection::open(bytes[..0x12].to_vec(), &MATERIAL)
        .expect_err("the section must hold its key copy");
    assert!(short.to_string().contains("too short"), "{short}");
    Ok(())
}

#[test]
fn srpg_event_driver_truncated_record_fails_visibly() {
    // A text whose declared length runs past the section.
    let over = section(&[&list_with_text_length(1, &[0, 0], 4096)], 238);
    let error = decode_record_list(&over, lists_start(238), 101, 0x524)
        .expect_err("the text is truncated");
    assert!(error.to_string().contains("runs past the section"), "{error}");

    // A text length that is not a UTF-16LE byte count.
    let odd = section(&[&list_with_text_length(1, &[0, 0], 3)], 238);
    let error = decode_record_list(&odd, lists_start(238), 101, 0x524)
        .expect_err("an odd byte count is not a UTF-16LE length");
    assert!(error.to_string().contains("not a UTF-16LE length"), "{error}");

    // A record cut off before its text length word.
    let cut = section(&[&list(&[record(1, &[words(&[0, 0])])])], 238);
    let error = decode_record_list(&cut[..0x24], lists_start(238), 101, 0x524)
        .expect_err("the record is cut off");
    assert!(error.to_string().contains("truncated"), "{error}");
}

#[test]
fn srpg_event_driver_container_debt_is_registered() {
    // The port's remaining boundary is the list-to-class container, and the
    // driver entry it replaced is retired: no reader may be pointed at the old id.
    const SATD: &str = include_str!("../SATD.md");
    assert!(SATD.contains(SATD_CONTAINER), "{SATD_CONTAINER}");
    assert!(
        !SATD.contains("SATD-srpgstudio-scenario-driver"),
        "the retired driver entry is gone"
    );
    assert!(SATD.contains("SATD-srpgstudio-event-params"));
}

/// The retail section, read only, when `SRPG_CENSUS_GAME` names the copy.
#[test]
fn srpg_event_driver_retail_section_matches_evidence() -> anyhow::Result<()> {
    let Some(dir) = std::env::var_os(GAME_DIR_ENV) else {
        eprintln!("srpg_event_driver_retail_section_matches_evidence: {GAME_DIR_ENV} is not set, skipping");
        return Ok(());
    };
    let dir = PathBuf::from(dir);
    let system = std::fs::read(dir.join("system.dat"))?;
    let material = record_material(&system)?;
    let mut file = std::fs::File::open(dir.join("data.dts"))?;
    let header = read_header(&mut file)?;
    let section = read_data_section(&mut file, &header, Some(&derive_data_schedule()))?;

    // `610,358,052 - 588,437,894 - 168` bytes of plaintext in this copy.
    assert_eq!(section.len(), 21_919_990);
    let section = DataSection::open(section, &material)?;
    assert_eq!(section.lead(), 238, "the leading word of this copy");
    assert_eq!(section.cursor(), 0x14);

    // The plaintext carries the copy's default records and scenario text, which
    // is what makes the `_dynamic` key the right one.
    for anchor in ["新規マップ", "新規スイッチ", "新規イベント"] {
        let needle = utf16(anchor);
        assert!(
            section
                .bytes()
                .windows(needle.len())
                .any(|window| window == needle),
            "{anchor} is in the plaintext"
        );
    }
    eprintln!(
        "srpg_event_driver_retail_section_matches_evidence: {} plaintext bytes, lead {}, \
         loaders start at {:#x}; the container that maps a list to its class is not read, so no \
         retail list is addressed",
        section.bytes().len(),
        section.lead(),
        section.cursor()
    );
    Ok(())
}

/// A host that only answers the clock: the port's boot and park need nothing else.
struct Clock {
    clock: u64,
}

impl FileSystem for Clock {
    fn read(&mut self, _client: ClientId, _path: &VfsPath) -> crysirror_core::Result<Vec<u8>> {
        Err(crysirror_core::Error::NotFound)
    }
    fn write_atomic(
        &mut self,
        _client: ClientId,
        _path: &VfsPath,
        _data: &[u8],
    ) -> crysirror_core::Result<()> {
        Err(crysirror_core::Error::ReadOnly)
    }
}

impl HostServices for Clock {
    fn submit(
        &mut self,
        _client: ClientId,
        _commands: &[Command],
    ) -> crysirror_core::Result<()> {
        Ok(())
    }
    fn now_ms(&self) -> u64 {
        self.clock
    }
}

/// The port's own boot path on the retail copy, read only: the data section is
/// decrypted through `SrpgVm::step`, its key copy checked, and the session parks
/// where the missing container leaves it.
#[test]
fn srpg_event_driver_port_boots_the_retail_section_when_gated() -> anyhow::Result<()> {
    let Some(dir) = std::env::var_os(GAME_DIR_ENV) else {
        eprintln!("srpg_event_driver_port_boots_the_retail_section_when_gated: {GAME_DIR_ENV} is not set, skipping");
        return Ok(());
    };
    let spec: ClientSpec = serde_json::from_value(serde_json::json!({
        "name": "game",
        "adapter": ENGINE_ID,
        "game": "local-installed",
        "config": {"game_dir": PathBuf::from(dir), "screen": [640, 480]},
    }))?;
    let mut vm = Factory.create(ClientId(1), &spec)?;
    let mut host = Clock { clock: 0 };
    let mut yields = Vec::new();
    for _ in 0..16 {
        let input = InputFrame {
            buttons_down: 0,
            buttons_pressed: 0,
            pointer_x: 0,
            pointer_y: 0,
        };
        let yielded = vm
            .step(&mut host, input, 32)
            .map_err(|error| anyhow::anyhow!("{error:?}"))?;
        yields.push(yielded);
        if yielded == VmYield::WaitForInput {
            break;
        }
        host.clock += 16;
    }
    assert_eq!(
        yields.last(),
        Some(&VmYield::WaitForInput),
        "the port reaches its parked session: {yields:?}"
    );
    assert!(!vm.preparation_pending(), "boot finished");

    let diagnostics: serde_json::Value = serde_json::from_slice(&vm.diagnostics())?;
    assert_eq!(diagnostics["units"], 255);
    assert_eq!(diagnostics["evaluated"], 254);
    assert_eq!(diagnostics["data_section_bytes"], 21_919_990);
    assert_eq!(diagnostics["data_lead"], 238);
    assert_eq!(diagnostics["data_cursor"], 0x14);
    assert_eq!(diagnostics["parked"], true);
    assert_eq!(diagnostics["satd"], SATD_CONTAINER);
    Ok(())
}
