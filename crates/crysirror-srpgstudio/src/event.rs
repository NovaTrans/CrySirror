// SPDX-License-Identifier: MPL-2.0
//! The `BaseEventCommand` classes and their enter/move cycle.
//!
//! An event command is a JavaScript object, not an opcode: the data record
//! names a command class and the class decides what the command does. This copy
//! ships 32 classes, each declared as
//! `var XEventCommand = defineObject(BaseEventCommand, {…})` in its own unit of
//! the `eventcommand\` group, and each overrides both cycle methods:
//!
//! ```text
//! enterEventCommandCycle() -> EnterResult.OK | EnterResult.NOTENTER
//! moveEventCommandCycle()  -> MoveResult.SELECT | CANCEL | CONTINUE | END
//! ```
//!
//! The vocabulary is retail, from `constants\constants-enumeratedtype.js`:
//! `EnterResult = { OK: true, NOTENTER: false }` and
//! `MoveResult = { SELECT: 0, CANCEL: 1, CONTINUE: 200, END: 800 }`. The base
//! class in `base\base-objects.js` enters `NOTENTER` and moves `END`, so a
//! command that is not entered ends at once.
//!
//! [`Cycle`] is that contract: enter once, then move while the command answers
//! `CONTINUE`, and stop on any other boundary. It runs no script and holds no
//! state of its own, so a caller drives it against whatever host evaluates the
//! class body and decides the step budget.
//!
//! # Where the parameters come from
//!
//! The class body reads its parameters from the event-command data object the
//! engine publishes at `root.getEventCommandObject()`, which is the record the
//! event list points at. `eventcommand\eventcommand-choiceshow.js` shows the
//! shape: `_prepareEventCommandMemberData` takes `root.getEventCommandObject()`
//! and pulls `isTwoLines()`, `getMessage(i)`, `getIconResourceHandle(i)` and
//! `getSelfSwitchId(i)` off it. The adapter supplies that object; the members it
//! would need are among the `Open` rows of [`crate::host_api`]
//! ([`SATD_EVENT_PARAMS`]).
//!
//! # The data records behind a command (06.7)
//!
//! The command's parameters are a record of the `data.dts` data section, which
//! [`crate::archive::sdts::read_data_section`] decrypts. The section starts with
//! the 16 bytes the native hand-off copies to `[0x503270]`, then one `u32` whose
//! meaning is open (`0xFF` there selects one more skipped word), and from there
//! the per-class loaders run ([`DataSection`]).
//!
//! One class list is `u32 count` followed by `count × { u32 index, <fields> }`:
//! `loadDataList` at `0x48F120` reads the count, reads one `u32` into the
//! object's `+8`, and calls the class's own `load`, so the index precedes the
//! fields. A text field is a `u32` byte length and that many UTF-16LE bytes
//! (`0x48EFD0`). [`COMMAND_CLASSES`] states the field order of the five command
//! classes whose `load` was read; an id the factory builds without a read `load`
//! fails by name, as does an id the factory does not build at all (`no command
//! %d`, `0x4E0D44`).
//!
//! [`Machine`] then walks a decoded list the way the engine does: one cycle call
//! per frame, the next command after a boundary, and the end of the list when no
//! command is left.

use anyhow::{Context, Result, bail};

/// Debt id: the command classes whose record layout or cycle class is unread —
/// type `0` (`MessageShow`, every scenario's first command), the ids the factory
/// builds without a read `load`, and the one class whose `load` was read only as
/// a prefix.
pub const SATD_EVENT_PARAMS: &str = "SATD-srpgstudio-event-params";

/// `MoveResult.SELECT`: the command's selection resolved.
pub const MOVE_SELECT: i32 = 0;
/// `MoveResult.CANCEL`: the command was cancelled.
pub const MOVE_CANCEL: i32 = 1;
/// `MoveResult.CONTINUE`: the command wants another move call.
pub const MOVE_CONTINUE: i32 = 200;
/// `MoveResult.END`: the command is finished.
pub const MOVE_END: i32 = 800;

/// One event-command class of this copy.
#[derive(Debug, Clone, Copy)]
pub struct EventCommand {
    /// Global the unit defines, e.g. `ChoiceShowEventCommand`.
    pub class: &'static str,
    /// Unit that declares it, in the store's backslash path form.
    pub unit: &'static str,
    /// `MoveResult` values the unit names. A class that computes its answer
    /// through helper methods names the codes those helpers return, so this is
    /// the set the class can produce and not a proof of every path.
    pub move_codes: &'static [i32],
}

/// The 32 `BaseEventCommand` classes this copy ships.
pub const EVENT_COMMANDS: &[EventCommand] = &[
    EventCommand {
        class: "BackgroundChangeEventCommand",
        unit: "eventcommand\\eventcommand-backgroundchange.js",
        move_codes: &[200, 800],
    },
    EventCommand {
        class: "BonusChangeEventCommand",
        unit: "eventcommand\\eventcommand-bonuschange.js",
        move_codes: &[200, 800],
    },
    EventCommand {
        class: "ChapterShowEventCommand",
        unit: "eventcommand\\eventcommand-chaptershow.js",
        move_codes: &[200, 800],
    },
    EventCommand {
        class: "ChoiceShowEventCommand",
        unit: "eventcommand\\eventcommand-choiceshow.js",
        move_codes: &[200, 800],
    },
    EventCommand {
        class: "ClassChangeEventCommand",
        unit: "eventcommand\\eventcommand-classchange.js",
        move_codes: &[200, 800],
    },
    EventCommand {
        class: "DamageHitEventCommand",
        unit: "eventcommand\\eventcommand-damagehit.js",
        move_codes: &[200, 800],
    },
    EventCommand {
        class: "DurabilityChangeEventCommand",
        unit: "eventcommand\\eventcommand-durabilitychange.js",
        move_codes: &[200, 800],
    },
    EventCommand {
        class: "ExperiencePlusEventCommand",
        unit: "eventcommand\\eventcommand-experienceplus.js",
        move_codes: &[200, 800],
    },
    EventCommand {
        class: "ForceBattleEventCommand",
        unit: "eventcommand\\eventcommand-forcebattle.js",
        move_codes: &[200, 800],
    },
    EventCommand {
        class: "GoldChangeEventCommand",
        unit: "eventcommand\\eventcommand-goldchange.js",
        move_codes: &[200, 800],
    },
    EventCommand {
        class: "HpRecoveryEventCommand",
        unit: "eventcommand\\eventcommand-hprecovery.js",
        move_codes: &[200, 800],
    },
    EventCommand {
        class: "InfoWindowEventCommand",
        unit: "eventcommand\\eventcommand-infowindow.js",
        move_codes: &[200, 800],
    },
    EventCommand {
        class: "ItemChangeEventCommand",
        unit: "eventcommand\\eventcommand-itemchange.js",
        move_codes: &[200, 800],
    },
    EventCommand {
        class: "ItemUseEventCommand",
        unit: "eventcommand\\eventcommand-itemuse.js",
        move_codes: &[200, 800],
    },
    EventCommand {
        class: "LocationFocusEventCommand",
        unit: "eventcommand\\eventcommand-locationfocus.js",
        move_codes: &[200, 800],
    },
    EventCommand {
        class: "MapPosChooseEventCommand",
        unit: "eventcommand\\eventcommand-mapposchoose.js",
        move_codes: &[200, 800],
    },
    EventCommand {
        class: "MapPosOperationEventCommand",
        unit: "eventcommand\\eventcommand-mapposoperation.js",
        move_codes: &[200, 800],
    },
    EventCommand {
        class: "MessageScrollEventCommand",
        unit: "eventcommand\\eventcommand-messagescroll.js",
        move_codes: &[200, 800],
    },
    EventCommand {
        class: "MessageShowEventCommand",
        unit: "eventcommand\\eventcommand-messageshow.js",
        move_codes: &[200, 800],
    },
    EventCommand {
        class: "MessageTeropEventCommand",
        unit: "eventcommand\\eventcommand-messageterop.js",
        move_codes: &[200, 800],
    },
    EventCommand {
        class: "MessageTitleEventCommand",
        unit: "eventcommand\\eventcommand-messagetitle.js",
        move_codes: &[200, 800],
    },
    EventCommand {
        class: "ParameterChangeEventCommand",
        unit: "eventcommand\\eventcommand-parameterchange.js",
        move_codes: &[200, 800],
    },
    EventCommand {
        class: "SaveCallEventCommand",
        unit: "eventcommand\\eventcommand-savecall.js",
        move_codes: &[200, 800],
    },
    EventCommand {
        class: "ScriptExecuteEventCommand",
        unit: "eventcommand\\eventcommand-scriptexecute.js",
        move_codes: &[200, 800],
    },
    EventCommand {
        class: "SkillChangeEventCommand",
        unit: "eventcommand\\eventcommand-skillchange.js",
        move_codes: &[200, 800],
    },
    EventCommand {
        class: "StillMessageEventCommand",
        unit: "eventcommand\\eventcommand-stillmessage.js",
        move_codes: &[200, 800],
    },
    EventCommand {
        class: "TrophyChangeEventCommand",
        unit: "eventcommand\\eventcommand-trophychange.js",
        move_codes: &[800],
    },
    EventCommand {
        class: "UnitAllCommandEventCommand",
        unit: "eventcommand\\eventcommand-unitallcommand.js",
        move_codes: &[200, 800],
    },
    EventCommand {
        class: "UnitFusionEventCommand",
        unit: "eventcommand\\eventcommand-unitfusion.js",
        move_codes: &[200, 800],
    },
    EventCommand {
        class: "UnitMetamorphozeEventCommand",
        unit: "eventcommand\\eventcommand-unitmetamorphoze.js",
        move_codes: &[200, 800],
    },
    EventCommand {
        class: "UnitSlideEventCommand",
        unit: "eventcommand\\eventcommand-unitslide.js",
        move_codes: &[200, 800],
    },
    EventCommand {
        class: "UnitStateAdditionEventCommand",
        unit: "eventcommand\\eventcommand-unitstateaddition.js",
        move_codes: &[200, 800],
    },
];

/// Look a command class up by the global a record names.
pub fn command(class: &str) -> Option<&'static EventCommand> {
    EVENT_COMMANDS.iter().find(|command| command.class == class)
}

/// Which cycle method runs next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// `enterEventCommandCycle`.
    Enter,
    /// `moveEventCommandCycle`.
    Move,
    /// The command finished; no further call.
    Done,
}

impl Phase {
    /// The global method this phase calls, or `None` when the cycle is done.
    pub fn method(self) -> Option<&'static str> {
        match self {
            Phase::Enter => Some("enterEventCommandCycle"),
            Phase::Move => Some("moveEventCommandCycle"),
            Phase::Done => None,
        }
    }
}

/// The enter/move cycle of one command instance.
///
/// One instance per command occurrence: the class bodies keep the instance
/// state (`this._scrollbar`, `this._messageArray`, …), so a cycle is bound to
/// one object and is not reusable across occurrences.
#[derive(Debug, Clone)]
pub struct Cycle {
    command: &'static EventCommand,
    phase: Phase,
    moves: u32,
}

impl Cycle {
    /// Start the cycle for `class`.
    ///
    /// Fails by name for a class this copy does not ship.
    pub fn start(class: &str) -> Result<Cycle> {
        let Some(command) = command(class) else {
            bail!(
                "srpgstudio event: class \"{class}\" is not one of the {} event commands \
                 this copy ships (a record naming it would be a missing class, which the \
                 engine reports as `no command %d`)",
                EVENT_COMMANDS.len()
            );
        };
        Ok(Cycle {
            command,
            phase: Phase::Enter,
            moves: 0,
        })
    }

    /// The phase to run now, and its method name.
    pub fn phase(&self) -> Phase {
        self.phase
    }

    /// Move calls taken so far, so a caller can charge them to its budget.
    pub fn moves(&self) -> u32 {
        self.moves
    }

    /// Apply the value `enterEventCommandCycle` returned.
    ///
    /// `NOTENTER` (false) ends the command without a move; `OK` (true) lets it
    /// move. Fails by name when the cycle is not entering.
    pub fn entered(&mut self, entered: bool) -> Result<()> {
        if self.phase != Phase::Enter {
            bail!(
                "srpgstudio event: {} answered enterEventCommandCycle while the cycle is \
                 in {:?}",
                self.command.class,
                self.phase
            );
        }
        self.phase = if entered { Phase::Move } else { Phase::Done };
        Ok(())
    }

    /// Apply the value `moveEventCommandCycle` returned.
    ///
    /// `CONTINUE` asks for another move; `SELECT`, `CANCEL` and `END` finish the
    /// command. Any other value fails by name, including a value `undefined` in
    /// the script: the engine's own vocabulary has no such boundary.
    pub fn moved(&mut self, code: i32) -> Result<()> {
        if self.phase != Phase::Move {
            bail!(
                "srpgstudio event: {} answered moveEventCommandCycle while the cycle is \
                 in {:?}",
                self.command.class,
                self.phase
            );
        }
        match code {
            MOVE_CONTINUE => {
                self.moves += 1;
                Ok(())
            }
            MOVE_SELECT | MOVE_CANCEL | MOVE_END => {
                self.phase = Phase::Done;
                Ok(())
            }
            other => bail!(
                "srpgstudio event: {} answered moveEventCommandCycle with {other}, which is \
                 not a MoveResult value ({MOVE_SELECT} select, {MOVE_CANCEL} cancel, \
                 {MOVE_CONTINUE} continue, {MOVE_END} end)",
                self.command.class
            ),
        }
    }
}

/// Upper bound on a declared record count, so a corrupt list fails by name
/// instead of trying to allocate it.
const MAX_RECORDS: u32 = 1 << 20;
/// Upper bound on one text field, matching the widest text the store carries.
const MAX_TEXT_BYTES: u32 = 1 << 20;

/// Tag at which the version-gated fields appear: `[0x503268] >= 0x40F`, where
/// `[0x503268]` is the container tag of header `0x08` (`0x524` in this copy).
pub const VERSION_GATED_TAG: u32 = 0x40F;

/// One field of a command record, in the order the class's `load` reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    /// One little-endian `u32`.
    Word,
    /// One `u32` read only when the container tag reaches [`VERSION_GATED_TAG`].
    GatedWord,
    /// `u32` byte length, then that many UTF-16LE bytes (`0x48EFD0`).
    Text,
}

/// One command class whose record layout was read out of its `load`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommandClass {
    /// Command type the factory at `0x485690` keys this class by.
    pub id: u32,
    /// Class name: the `MessageScroll` of `MessageScrollEventCommand`.
    pub class: &'static str,
    /// Virtual address of this class's `load`.
    pub load: u32,
    /// Fields in read order; the `u32 index` of `loadDataList` precedes them.
    pub fields: &'static [Field],
    /// The store class that implements this command's cycle. `None` means the 32
    /// classes this copy ships carry no class of this command's name, so neither
    /// its cycle nor whether `game.exe` implements it alone is established.
    pub cycle: Option<&'static str>,
    /// Set when only a prefix of the `load` was read: a record of this class then
    /// fails by name instead of being decoded half-way.
    pub unread: Option<&'static str>,
}

/// The command classes whose `load` was read, in type order.
///
/// The factory's cases also cover ids whose `load` was not read; those are
/// [`built_by_factory`] but absent here, so they fail by name rather than
/// borrowing a neighbour's layout.
pub const COMMAND_CLASSES: &[CommandClass] = &[
    // Three words, no text (`0x486B80`). The store ships no `MessageErase`
    // class, so the cycle side of this command stays open.
    CommandClass {
        id: 1,
        class: "MessageErase",
        load: 0x486B80,
        fields: &[Field::Word, Field::Word, Field::Word],
        cycle: None,
        unread: None,
    },
    // Two words, one more word when the tag reaches 0x40F, then one text
    // (`0x486C50`).
    CommandClass {
        id: 3,
        class: "StillMessage",
        load: 0x486C50,
        fields: &[Field::Word, Field::Word, Field::GatedWord, Field::Text],
        cycle: Some("StillMessageEventCommand"),
        unread: None,
    },
    // Four words, then one text (`0x486A60`).
    CommandClass {
        id: 100,
        class: "MessageScroll",
        load: 0x486A60,
        fields: &[Field::Word, Field::Word, Field::Word, Field::Word, Field::Text],
        cycle: Some("MessageScrollEventCommand"),
        unread: None,
    },
    // Two words, then one text (`0x486AF0`).
    CommandClass {
        id: 101,
        class: "MessageTitle",
        load: 0x486AF0,
        fields: &[Field::Word, Field::Word, Field::Text],
        cycle: Some("MessageTitleEventCommand"),
        unread: None,
    },
    // `0x486DC0` reads two words and then continues into the accessor set the
    // unit body names (`isTwoLines`, `getMessage(i)`, `getIconResourceHandle(i)`,
    // `getSelfSwitchId(i)`); the rest of the read order was not read.
    CommandClass {
        id: 103,
        class: "ChoiceShow",
        load: 0x486DC0,
        fields: &[Field::Word, Field::Word],
        cycle: Some("ChoiceShowEventCommand"),
        unread: Some(
            "its `load` was read through two `u32` only; the accessor set of the unit body \
             (`isTwoLines`, `getMessage(i)`, `getIconResourceHandle(i)`, `getSelfSwitchId(i)`) \
             does not fix the remaining field order",
        ),
    },
];

/// The ids the script-visible factory at `0x485690` builds, as inclusive spans.
///
/// The factory switches on the type id; an id outside every span leaves it with
/// the literal `no command %d` (`0x4E0D44`).
pub const COMMAND_ID_SPANS: &[(u32, u32)] = &[
    (0x01, 0x03),
    (0x64, 0x67),
    (0xC8, 0xCC),
    (0x12C, 0x130),
    (0x190, 0x195),
    (0x1F4, 0x1FF),
    (0x3E8, 0x3EB),
    (0x44C, 0x44F),
    (0x4B0, 0x4B3),
    (0x514, 0x515),
    (0x578, 0x57C),
    (0x5DC, 0x5E0),
    (0x640, 0x648),
    (0x6A5, 0x6A5),
    (0x708, 0x708),
];

/// Whether the factory builds `id`.
pub fn built_by_factory(id: u32) -> bool {
    COMMAND_ID_SPANS
        .iter()
        .any(|&(low, high)| (low..=high).contains(&id))
}

/// Look a command class up by its type id.
///
/// A type the factory builds without a read `load` fails by name, and so does an
/// id it does not build at all — the engine's own `no command %d`.
pub fn command_class(type_id: u32) -> Result<&'static CommandClass> {
    if let Some(class) = COMMAND_CLASSES.iter().find(|class| class.id == type_id) {
        return Ok(class);
    }
    if built_by_factory(type_id) {
        bail!(
            "srpgstudio event: command type {type_id} (0x{type_id:X}) is built by the factory \
             at 0x485690, but its `load` was not read, so its record layout is not established \
             ({SATD_EVENT_PARAMS})"
        );
    }
    bail!(
        "srpgstudio event: no command {type_id}: the factory at 0x485690 has no case for it, \
         which is the engine's own `no command %d`"
    )
}

impl CommandClass {
    /// The fields a record of this class carries under `tag`.
    pub fn fields_at(&self, tag: u32) -> Vec<Field> {
        self.fields
            .iter()
            .copied()
            .filter(|field| *field != Field::GatedWord || tag >= VERSION_GATED_TAG)
            .collect()
    }
}

/// One decoded field value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    /// A `u32` of the read order.
    Word(u32),
    /// A text field, decoded from UTF-16LE and kept verbatim.
    Text(String),
}

/// One record of a command-class list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandRecord {
    /// The `u32` `loadDataList` reads into the object's `+8` before `load`.
    pub index: u32,
    /// Field values in read order.
    pub values: Vec<Value>,
    /// Offset of the record's first byte inside the section.
    pub offset: usize,
}

impl CommandRecord {
    /// The words of this record in read order.
    pub fn words(&self) -> Vec<u32> {
        self.values
            .iter()
            .filter_map(|value| match value {
                Value::Word(word) => Some(*word),
                Value::Text(_) => None,
            })
            .collect()
    }

    /// The texts of this record in read order.
    pub fn texts(&self) -> Vec<&str> {
        self.values
            .iter()
            .filter_map(|value| match value {
                Value::Word(_) => None,
                Value::Text(text) => Some(text.as_str()),
            })
            .collect()
    }
}

/// One decoded class list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordList {
    /// Command type the list's class was keyed by.
    pub type_id: u32,
    /// The class, fixed for the whole list.
    pub class: &'static CommandClass,
    /// Records in stored order.
    pub records: Vec<CommandRecord>,
    /// Offset one past the last record: where the sequential reader stands.
    pub end: usize,
}

/// Decode one class list at `offset`.
///
/// The class is fixed for the whole list (`loadDataList`, `0x48F120`), so the
/// caller names it by type id; a wrong class cannot be detected from the bytes
/// alone, which is why the container that maps a list to its class has to be
/// read before a section can be walked (see [`SATD_EVENT_PARAMS`]).
pub fn decode_record_list(
    section: &[u8],
    offset: usize,
    type_id: u32,
    tag: u32,
) -> Result<RecordList> {
    let class = command_class(type_id).map_err(|error| {
        anyhow::anyhow!("{error:#} (command list at {offset:#x})")
    })?;
    if let Some(unread) = class.unread {
        bail!(
            "srpgstudio event: {} records cannot be decoded: {unread} (type {type_id}, list at \
             {offset:#x})",
            class.class
        );
    }
    let count = word_at(section, offset, "list count")?;
    if count > MAX_RECORDS {
        bail!("srpgstudio event: list at {offset:#x} declares {count} records (limit {MAX_RECORDS})");
    }
    let fields = class.fields_at(tag);
    let mut cursor = offset + 4;
    let mut records = Vec::with_capacity(count as usize);
    for _ in 0..count {
        let record_at = cursor;
        let stored_index = word_at(section, cursor, "record index")?;
        cursor += 4;
        let mut values = Vec::with_capacity(fields.len());
        for field in &fields {
            match field {
                Field::Word | Field::GatedWord => {
                    values.push(Value::Word(word_at(section, cursor, "record word")?));
                    cursor += 4;
                }
                Field::Text => {
                    let (text, next) = text_at(section, cursor)?;
                    values.push(Value::Text(text));
                    cursor = next;
                }
            }
        }
        records.push(CommandRecord {
            index: stored_index,
            values,
            offset: record_at,
        });
    }
    Ok(RecordList {
        type_id,
        class,
        records,
        end: cursor,
    })
}

/// The `u32` at `at`, or a named error carrying the offset.
fn word_at(section: &[u8], at: usize, what: &str) -> Result<u32> {
    let bytes = section.get(at..at + 4).with_context(|| {
        format!(
            "srpgstudio event: {what} truncated at {at:#x} (the section is {} bytes)",
            section.len()
        )
    })?;
    Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

/// One text field at `at`: a `u32` byte length and that many UTF-16LE bytes.
fn text_at(section: &[u8], at: usize) -> Result<(String, usize)> {
    let len = word_at(section, at, "text length")?;
    if len > MAX_TEXT_BYTES {
        bail!("srpgstudio event: text at {at:#x} declares {len} bytes (limit {MAX_TEXT_BYTES})");
    }
    if len % 2 != 0 {
        bail!("srpgstudio event: text at {at:#x} declares {len} bytes, not a UTF-16LE length");
    }
    let start = at + 4;
    let bytes = section.get(start..start + len as usize).with_context(|| {
        format!(
            "srpgstudio event: text at {start:#x} ({len} bytes) runs past the section's {} bytes",
            section.len()
        )
    })?;
    let units: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .collect();
    let text = String::from_utf16(&units)
        .with_context(|| format!("srpgstudio event: text at {at:#x} is not valid UTF-16LE"))?;
    Ok((text, start + len as usize))
}

/// Offset of the section's leading word, right after the 16-byte key copy.
pub const LEAD_OFFSET: usize = 16;
/// The leading value that makes the native reader skip one more word.
pub const LEAD_SKIP: u32 = 0xFF;

/// The decrypted data section: key copy, leading word and the loaders' cursor.
///
/// The native hand-off (`0x45CE23`..`0x45CE57`) copies the first 16 bytes to
/// `[0x503270]`, reads one `u32`, skips one more word when that value is `0xFF`,
/// and hands the cursor to the per-class loaders.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataSection {
    bytes: Vec<u8>,
    material: [u8; crate::crypto::KEY_LEN],
    lead: u32,
    cursor: usize,
}

impl DataSection {
    /// Read the section header and check its self-proof.
    ///
    /// The first 16 bytes are the material `system.dat[8..24]` carries, so a
    /// mismatch means the key or the region boundary is wrong. Failures name
    /// both values instead of decoding a keystream.
    pub fn open(bytes: Vec<u8>, material: &[u8; crate::crypto::KEY_LEN]) -> Result<DataSection> {
        let head = bytes
            .get(..LEAD_OFFSET + 4)
            .with_context(|| format!("srpgstudio event: the data section is {} bytes, too short for its {LEAD_OFFSET:#x}-byte key copy and leading word", bytes.len()))?;
        let mut copy = [0u8; crate::crypto::KEY_LEN];
        copy.copy_from_slice(&head[..crate::crypto::KEY_LEN]);
        if &copy != material {
            bail!(
                "srpgstudio event: the data section starts with {} instead of the key material \
                 {} of system.dat[8..24]; the `_dynamic` key or the region boundary is wrong",
                hex(&copy),
                hex(material)
            );
        }
        let lead = word_at(&bytes, LEAD_OFFSET, "leading word")?;
        let cursor = if lead == LEAD_SKIP {
            LEAD_OFFSET + 8
        } else {
            LEAD_OFFSET + 4
        };
        if cursor > bytes.len() {
            bail!(
                "srpgstudio event: the {}-byte data section cannot hold its {cursor:#x}-byte \
                 hand-off (leading word {lead})",
                bytes.len()
            );
        }
        Ok(DataSection {
            bytes,
            material: copy,
            lead,
            cursor,
        })
    }

    /// The plaintext of the whole section.
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// The 16-byte key copy at `0x00`.
    pub fn material(&self) -> &[u8; crate::crypto::KEY_LEN] {
        &self.material
    }

    /// The leading word; its meaning is open (`238` in this copy), but `0xFF`
    /// selects the extra skipped word.
    pub fn lead(&self) -> u32 {
        self.lead
    }

    /// Where the per-class loaders start (`0x14`, or `0x18` after a `0xFF` lead).
    pub fn cursor(&self) -> usize {
        self.cursor
    }

    /// Decode the class list the loaders reach first, keyed by `type_id`.
    pub fn command_list(&self, type_id: u32, tag: u32) -> Result<RecordList> {
        decode_record_list(&self.bytes, self.cursor, type_id, tag)
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// What a command's class body answered on one frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    /// The value `enterEventCommandCycle` returned.
    Enter(bool),
    /// A `MoveResult` code `moveEventCommandCycle` returned.
    Move(i32),
}

/// One frame the machine produced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Frame {
    /// The current command ran one cycle call.
    Ran {
        /// Record index of the command inside its list.
        record: usize,
        /// Command type the list was keyed by.
        type_id: u32,
        /// The cycle method that ran.
        phase: Phase,
        /// What the class body answered.
        answer: Answer,
        /// Move calls the command has taken so far.
        moves: u32,
    },
    /// No command is left: the list ended and the session has no event work.
    End,
}

/// The event machine: a decoded command list run one cycle call per frame.
///
/// The engine's frame order is one enter or one move call per command
/// (`ScriptCall_Enter`/`ScriptCall_Move` are the engine's own hooks for it),
/// with the command's class body answering and the next command starting at the
/// boundary. The machine holds no clock and no randomness, so one list and one
/// answer sequence always produce one frame trace.
#[derive(Debug)]
pub struct Machine {
    list: RecordList,    cycle_name: &'static str,
    program: usize,
    cycle: Option<Cycle>,
    frames: u64,
}

impl Machine {
    /// Start the machine on `list`, entering its first command.
    ///
    /// Fails by name when the store ships no class for the command's cycle, so a
    /// list of such commands never pretends to run.
    pub fn new(list: RecordList) -> Result<Machine> {
        let Some(cycle_name) = list.class.cycle else {
            bail!(
                "srpgstudio event: {} has no class among the {} event commands this copy ships, \
                 so its cycle is not established (type {}); whether `game.exe` implements it \
                 alone was not read",
                list.class.class,
                EVENT_COMMANDS.len(),
                list.type_id
            );
        };
        let cycle = if list.records.is_empty() {
            None
        } else {
            Some(Cycle::start(cycle_name)?)
        };
        Ok(Machine {
            list,
            cycle_name,
            program: 0,
            cycle,
            frames: 0,
        })
    }

    /// The list this machine runs.
    pub fn list(&self) -> &RecordList {
        &self.list
    }

    /// The command to run now, or `None` when the list ended.
    pub fn current(&self) -> Option<&CommandRecord> {
        self.cycle.as_ref().and(self.list.records.get(self.program))
    }

    /// The cycle method the current command is in.
    pub fn phase(&self) -> Phase {
        self.cycle.as_ref().map_or(Phase::Done, Cycle::phase)
    }

    /// Whether the list ended.
    pub fn finished(&self) -> bool {
        self.cycle.is_none()
    }

    /// Frames produced so far.
    pub fn frames(&self) -> u64 {
        self.frames
    }

    /// Run one cycle call with what the class body answered.
    ///
    /// An answer whose phase does not match the cycle fails by name, and so does
    /// a `MoveResult` outside the engine's vocabulary (both in [`Cycle`]). Once
    /// the list ended the answer is unused and the frame is [`Frame::End`], so a
    /// caller can keep stepping a parked session.
    pub fn frame(&mut self, answer: Answer) -> Result<Frame> {
        if self.cycle.is_none() {
            return Ok(Frame::End);
        }
        let record = self.program;
        let (phase, moves) = {
            let cycle = self.cycle.as_mut().expect("checked above");
            let phase = cycle.phase();
            match (phase, answer) {
                (Phase::Enter, Answer::Enter(entered)) => cycle.entered(entered)?,
                (Phase::Move, Answer::Move(code)) => cycle.moved(code)?,
                (phase, answer) => bail!(
                    "srpgstudio event: record {record} of the {}-command list answered \
                     {answer:?} while its cycle is in {phase:?}",
                    self.list.records.len()
                ),
            }
            (phase, cycle.moves())
        };
        self.frames += 1;
        if self.cycle.as_ref().is_some_and(|cycle| cycle.phase() == Phase::Done) {
            self.program += 1;
            self.cycle = if self.program < self.list.records.len() {
                Some(Cycle::start(self.cycle_name)?)
            } else {
                None
            };
        }
        Ok(Frame::Ran {
            record,
            type_id: self.list.type_id,
            phase,
            answer,
            moves,
        })
    }

    /// Run up to `budget` frames, then report [`Frame::End`] if the list ended.
    ///
    /// This is the boot loop's shape: the caller charges the frames to its tick
    /// and hands the host back when the budget runs out.
    pub fn run(
        &mut self,
        answers: &mut impl FnMut(&CommandRecord, Phase) -> Result<Answer>,
        budget: u32,
    ) -> Result<Vec<Frame>> {
        let mut frames = Vec::new();
        let mut spent = 0u32;
        while spent < budget && !self.finished() {
            let answer = {
                let record = self.current().expect("a live cycle has a record");
                answers(record, self.phase())?
            };
            frames.push(self.frame(answer)?);
            spent += 1;
        }
        if self.finished() {
            frames.push(Frame::End);
        }
        Ok(frames)
    }
}
