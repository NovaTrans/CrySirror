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
//!
//! # The container that orders the records (06.9)
//!
//! An event page is data class 501 (`0x1F5`): its `load` at `0x48A760` reads one
//! condition flag and then `loadDataList(0x1F6)` into `+0xC`. A command record is
//! data class 502 (`0x1F6`): its `load` at `0x4856D0` reads the command type at
//! `+0xC` and hands the record to the factory at `0x4857E0`, so **each record
//! names its own class**. A page record is the list index, the condition flag and
//! then the command list; an event record embeds the page list at `+0x4C` and
//! carries its own name in the tail. [`decode_page_list`] and
//! [`decode_tagged_command_list`] read that grammar, and [`locate_page_list`]
//! accepts the first structurally complete page list of a section because the
//! fixed sequence of data-class lists before it (`0x45CE5A` onward) is not
//! decoded yet.
//!
//! [`CommandObject`] is what `root.getEventCommandObject()` answers while a
//! record runs: the wrapper's accessors read the command object the record's
//! `load` filled. Only the `MessageShow` wrapper (`0x4E012C`) was read in 06.9;
//! an accessor whose value source is unestablished is [`AccessorAnswer::Refused`]
//! and fails by name.

use anyhow::{Context, Result, bail};

/// Debt id: the command classes whose record layout or cycle class is unread —
/// the ids the factory builds without a read `load`, and the one class whose
/// `load` was read only as a prefix.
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
    /// Command type the factory at `0x4857E0` keys this class by.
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
    // Four words, then one text (`0x486A60`). The factory builds it on the
    // `test ecx, ecx` case (`0x4857F3..0x4857F5`), not on a missing one.
    CommandClass {
        id: 0,
        class: "MessageShow",
        load: 0x486A60,
        fields: &[Field::Word, Field::Word, Field::Word, Field::Word, Field::Text],
        cycle: Some("MessageShowEventCommand"),
        unread: None,
    },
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
    // Two words, three more when the tag reaches 0x40F (`+0x1C`, `+0x20`,
    // `+0x18`), then one text (`0x486BC0`).
    CommandClass {
        id: 2,
        class: "MessageTerop",
        load: 0x486BC0,
        fields: &[
            Field::Word,
            Field::Word,
            Field::GatedWord,
            Field::GatedWord,
            Field::GatedWord,
            Field::Text,
        ],
        cycle: Some("MessageTeropEventCommand"),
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

/// The ids the script-visible factory at `0x4857E0` builds, as inclusive spans.
///
/// The factory at `0x4857E0` switches on the type id; an id outside every span
/// leaves it with the literal `no command %d` (`0x4E0D44`, referenced at
/// `0x486A1B`).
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
             at 0x4857E0, but its `load` was not read, so its record layout is not established \
             ({SATD_EVENT_PARAMS})"
        );
    }
    bail!(
        "srpgstudio event: no command {type_id}: the factory at 0x4857E0 has no case for it, \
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
    /// Command type the factory keys the record's class by. A homogeneous list
    /// carries its list's type; a tagged command list carries each record's own.
    pub type_id: u32,
    /// The class the type resolves to.
    pub class: &'static CommandClass,
    /// The record-level text (`0x4856F1..0x485709`): the author's label for the
    /// command, stored before the class's own fields. A homogeneous data list
    /// carries none.
    pub label: Option<String>,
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
            type_id,
            class,
            label: None,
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

/// Data class of an event page: 501 (`0x1F5`). Its `load` at `0x48A760` reads
/// one condition flag and then `loadDataList(0x1F6)` into `+0xC`
/// (`0x48A7A8..0x48A7B2`).
pub const PAGE_CLASS: u32 = 0x1F5;
/// Data class of one event command record: 502 (`0x1F6`). Its `load` at
/// `0x4856D0` reads the command type at `+0xC` and hands the record to the
/// factory at `0x4857E0`.
pub const COMMAND_RECORD_CLASS: u32 = 0x1F6;

/// One event page: the page index, and the command list its load reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page {
    /// The `u32` `loadDataList` stores in the page's `+8`.
    pub index: u32,
    /// Commands in stored order; each record names its own class.
    pub commands: Vec<CommandRecord>,
    /// Offset of the page's first byte inside the section.
    pub offset: usize,
}

/// One page list, with the event-record tail that follows it.
///
/// The native event record (`0x489A20`) holds its pages at `+0x4C`: the count
/// and records of data class 501. After the list the record reads its name text
/// (`+0x58`, `0x489FDE`), eight bytes, and two more texts; the first of those
/// two (`+0x18`, `0x48A003`) is the event's own name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageList {
    pub pages: Vec<Page>,
    /// Offset one past the last text of the event tail.
    pub end: usize,
    /// The event name the tail carries (`+0x18`).
    pub event_name: String,
}

/// Decode one tagged command list at `offset`.
///
/// The native record load (`0x4856D0`) reads, in order: the command type at
/// `+0xC` (`0x4856DB..0x4856E3`), a flag word whose high half selects a text at
/// `+0x20` (`0x4856F1..0x485709`), a condition flag at `+0x14` (a nonzero value
/// selects a fixed structure loaded by `0x48B1D0`, not decoded here), the word
/// `0x48F18B..0x485768` stores at the command object's `+8`, and then the
/// class's own `load` through `call [eax+8]` (`0x485777`). The class therefore
/// comes from each record's own type tag, not from the list.
fn decode_tagged_command_list(
    section: &[u8],
    offset: usize,
    tag: u32,
) -> Result<(Vec<CommandRecord>, usize)> {
    let count = word_at(section, offset, "command count")?;
    if count > MAX_RECORDS {
        bail!(
            "srpgstudio event: command list at {offset:#x} declares {count} records (limit \
             {MAX_RECORDS})"
        );
    }
    let mut cursor = offset + 4;
    let mut records = Vec::with_capacity(count as usize);
    for _ in 0..count {
        let record_at = cursor;
        let index = word_at(section, cursor, "command index")?;
        cursor += 4;
        let type_id = word_at(section, cursor, "command type")?;
        cursor += 4;
        let class = command_class(type_id)
            .map_err(|error| anyhow::anyhow!("{error:#} (command record at {record_at:#x})"))?;
        if let Some(unread) = class.unread {
            bail!(
                "srpgstudio event: {} records cannot be decoded: {unread} (type {type_id}, \
                 record at {record_at:#x})",
                class.class
            );
        }
        let flags = word_at(section, cursor, "command flags")?;
        cursor += 4;
        let label = if flags >> 16 == 1 {
            let (text, next) = text_at(section, cursor)?;
            cursor = next;
            Some(text)
        } else {
            None
        };
        let condition = word_at(section, cursor, "command condition flag")?;
        cursor += 4;
        if condition != 0 {
            bail!(
                "srpgstudio event: the {} record at {record_at:#x} carries a condition \
                 (flag {condition}); the condition structure loaded by 0x48B1D0 is not decoded",
                class.class
            );
        }
        let _command_word = word_at(section, cursor, "command word")?;
        cursor += 4;
        let mut values = Vec::new();
        for field in &class.fields_at(tag) {
            match field {
                Field::Word | Field::GatedWord => {
                    values.push(Value::Word(word_at(section, cursor, "command field")?));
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
            index,
            type_id,
            class,
            label,
            values,
            offset: record_at,
        });
    }
    Ok((records, cursor))
}

/// Decode one page list at `offset`, including the event record's tail.
pub fn decode_page_list(section: &[u8], offset: usize, tag: u32) -> Result<PageList> {
    let count = word_at(section, offset, "page count")?;
    if count > MAX_RECORDS {
        bail!(
            "srpgstudio event: page list at {offset:#x} declares {count} pages (limit \
             {MAX_RECORDS})"
        );
    }
    let mut cursor = offset + 4;
    let mut pages = Vec::with_capacity(count as usize);
    for _ in 0..count {
        let page_at = cursor;
        let index = word_at(section, cursor, "page index")?;
        cursor += 4;
        let condition = word_at(section, cursor, "page condition flag")?;
        cursor += 4;
        if condition != 0 {
            bail!(
                "srpgstudio event: page {index} at {page_at:#x} carries a condition (flag \
                 {condition}); the condition structure loaded by 0x48B1D0 is not decoded"
            );
        }
        let (commands, next) = decode_tagged_command_list(section, cursor, tag)?;
        cursor = next;
        pages.push(Page {
            index,
            commands,
            offset: page_at,
        });
    }
    // Event record tail (`0x489FDE..0x48A013`): name text, eight bytes, then
    // the text at `+0x18` (the event name) and the one at `+0x1C`.
    let (_record_name, next) = text_at(section, cursor)?;
    cursor = next;
    let cursor_after_words = cursor + 8;
    if cursor_after_words > section.len() {
        bail!(
            "srpgstudio event: the event record after the page list at {offset:#x} ends \
             before its eight-byte field"
        );
    }
    cursor = cursor_after_words;
    let (event_name, next) = text_at(section, cursor)?;
    cursor = next;
    let (_tail, next) = text_at(section, cursor)?;
    cursor = next;
    Ok(PageList {
        pages,
        end: cursor,
        event_name,
    })
}

/// One page list the section scan accepted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocatedPage {
    /// Offset of the list's `u32 count` inside the section.
    pub offset: usize,
    pub list: PageList,
}

/// Find the first page list a section carries.
///
/// The native loader reaches the event lists through a fixed sequence of data
/// class lists (`0x45CE5A` onward), most of which the port does not decode.
/// The port therefore addresses a page by structure instead of by a table
/// index: only a candidate whose pages, command lists, per-record types and
/// event-record tail all parse is accepted, and the word after the tail has to
/// name a following record (`1..=4096`) rather than arbitrary bytes. The first
/// accepted list is used. `docs/native-api/srpgstudio.md` records the offsets
/// this finds in the retail copy.
pub fn locate_page_list(section: &[u8], start: usize, tag: u32) -> Result<LocatedPage> {
    for offset in start..section.len().saturating_sub(16) {
        let Ok(list) = decode_page_list(section, offset, tag) else {
            continue;
        };
        if list.pages.is_empty() || list.event_name.is_empty() {
            continue;
        }
        if list.pages.iter().all(|page| page.commands.is_empty()) {
            continue;
        }
        let next = match section.get(list.end..list.end + 4) {
            Some(bytes) => u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]),
            None => continue,
        };
        if !(1..=4096).contains(&next) {
            continue;
        }
        return Ok(LocatedPage { offset, list });
    }
    bail!(
        "srpgstudio event: no event page list in the {}-byte data section (the scan starts at \
         {start:#x}); the copy carries no command record the container can address",
        section.len()
    )
}

/// What the command object answers for one accessor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AccessorAnswer {
    Number(i32),
    Boolean(bool),
    Text(String),
    /// The native wrapper answers the null object.
    Null,
    /// The accessor exists on the type's interface but its value source is not
    /// established; the call fails by name instead of answering a guess.
    Refused(&'static str),
}

/// The object `root.getEventCommandObject()` returns for the running command.
///
/// The native handler (`0x427900`) answers the wrapper the command-object table
/// at `[0x503234]+0xC` holds for the running command's type (`0x470DB0`). The
/// wrapper is the type's `ICommand*` interface; for `MessageShow` its vtable at
/// `0x4E012C` reads the command object at `+0xC` (text), `+0x10` (text
/// position), `+0x14` (speaker type), `+0x1C` (facial-expression id), and
/// resolves the unit or NPC from `+0x18`/`+0x20`/`+0x24` only when the speaker
/// type selects it (`0x429A30..0x429BA0`). Those offsets are exactly the four
/// words and the text `MessageShow`'s `load` (`0x486A60`) writes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandObject {
    pub type_id: u32,
    pub class: &'static CommandClass,
    pub index: u32,
    pub text: String,
    pub label: Option<String>,
    pub words: Vec<u32>,
}

/// The accessors of `ICommandMessageShow`, in the type library's vtable order
/// (`docs/native-api/srpgstudio.md`, typelib interface 5).
const MESSAGE_SHOW_ACCESSORS: &[&str] = &[
    "getText",
    "getTextPosValue",
    "getSpeakerType",
    "getUnit",
    "getNpc",
    "getFacialExpressionId",
];

impl CommandObject {
    /// Build the object from a decoded command record.
    pub fn from_record(record: &CommandRecord) -> CommandObject {
        CommandObject {
            type_id: record.type_id,
            class: record.class,
            index: record.index,
            text: record.texts().first().map_or_else(String::new, |text| text.to_string()),
            label: record.label.clone(),
            words: record.words(),
        }
    }

    /// The accessors the command's interface declares.
    ///
    /// Only the types whose wrapper table entry and record layout were read in
    /// 06.9 state an interface here; any other class answers with the empty set,
    /// and `root.getEventCommandObject()` still answers the object (the native
    /// table has an entry per type, not a null for unknown ones).
    pub fn accessors(&self) -> &'static [&'static str] {
        match self.type_id {
            0 => MESSAGE_SHOW_ACCESSORS,
            _ => &[],
        }
    }

    /// Answer one accessor.
    pub fn answer(&self, name: &str) -> AccessorAnswer {
        if !self.accessors().contains(&name) {
            return AccessorAnswer::Refused(
                "the accessor is not one the type's interface declares",
            );
        }
        let word = |index: usize| -> i32 { self.words.get(index).map_or(0, |word| *word as i32) };
        match name {
            // `0x429A30`: the command object's `+0xC`.
            "getText" => AccessorAnswer::Text(self.text.trim_end_matches('\0').to_string()),
            // `0x429A60`: `+0x10`.
            "getTextPosValue" => AccessorAnswer::Number(word(0)),
            // `0x429A90`: `+0x14`.
            "getSpeakerType" => AccessorAnswer::Number(word(1)),
            // `0x429BA0`: `+0x1C`.
            "getFacialExpressionId" => AccessorAnswer::Number(word(3)),
            // `0x429AC0`: null unless the speaker type selects a unit, then the
            // unit table at `+0x18`/`+0x20` the port does not decode.
            "getUnit" => {
                if word(1) != 0 {
                    AccessorAnswer::Null
                } else {
                    AccessorAnswer::Refused(
                        "the record names a unit and the port decodes no unit table",
                    )
                }
            }
            // `0x429B30`: null unless the speaker type selects an NPC.
            "getNpc" => {
                if word(1) != 1 {
                    AccessorAnswer::Null
                } else {
                    AccessorAnswer::Refused(
                        "the record names an NPC and the port decodes no NPC table",
                    )
                }
            }
            other => AccessorAnswer::Refused(if other.is_empty() {
                "the accessor has no recorded shape"
            } else {
                "the accessor's value source is not established"
            }),
        }
    }
}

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
    commands: Vec<CommandRecord>,
    program: usize,
    cycle: Option<Cycle>,
    frames: u64,
    /// The record the machine stopped on because its class has no script cycle.
    halted: Option<usize>,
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
            commands: list.records,
            program: 0,
            cycle,
            frames: 0,
            halted: None,
        })
    }

    /// Start the machine on one page's tagged command list.
    ///
    /// Each record's class comes from its own type tag. A record whose class has
    /// no script cycle does not stop the page from starting: the machine runs up
    /// to it and reports it through [`Machine::halted`], because the engine
    /// implements such a command alone and the port has no body for it. That
    /// also holds for the first record, which then leaves the page with no
    /// cycle and an immediate halt.
    pub fn new_page(page: Page) -> Result<Machine> {
        let mut machine = Machine {
            commands: page.commands,
            program: 0,
            cycle: None,
            frames: 0,
            halted: None,
        };
        match machine.commands.first() {
            None => {}
            Some(first) => match first.class.cycle {
                Some(name) => machine.cycle = Some(Cycle::start(name)?),
                None => machine.halted = Some(0),
            },
        }
        Ok(machine)
    }

    /// The commands this machine runs.
    pub fn commands(&self) -> &[CommandRecord] {
        &self.commands
    }

    /// The command to run now, or `None` when the list ended.
    pub fn current(&self) -> Option<&CommandRecord> {
        self.cycle.as_ref().and(self.commands.get(self.program))
    }

    /// The record the machine stopped on because it has no script cycle.
    pub fn halted(&self) -> Option<&CommandRecord> {
        self.halted.and_then(|program| self.commands.get(program))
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
    /// caller can keep stepping a finished machine.
    pub fn frame(&mut self, answer: Answer) -> Result<Frame> {
        if self.cycle.is_none() {
            return Ok(Frame::End);
        }
        let record = self.program;
        let type_id = self.commands[record].type_id;
        let (phase, moves) = {
            let cycle = self.cycle.as_mut().expect("checked above");
            let phase = cycle.phase();
            match (phase, answer) {
                (Phase::Enter, Answer::Enter(entered)) => cycle.entered(entered)?,
                (Phase::Move, Answer::Move(code)) => cycle.moved(code)?,
                (phase, answer) => bail!(
                    "srpgstudio event: record {record} of the {}-command list answered \
                     {answer:?} while its cycle is in {phase:?}",
                    self.commands.len()
                ),
            }
            (phase, cycle.moves())
        };
        self.frames += 1;
        if self.cycle.as_ref().is_some_and(|cycle| cycle.phase() == Phase::Done) {
            self.program += 1;
            self.cycle = match self.commands.get(self.program) {
                None => None,
                Some(next) => match next.class.cycle {
                    Some(name) => Some(Cycle::start(name)?),
                    None => {
                        self.halted = Some(self.program);
                        None
                    }
                },
            };
        }
        Ok(Frame::Ran {
            record,
            type_id,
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
