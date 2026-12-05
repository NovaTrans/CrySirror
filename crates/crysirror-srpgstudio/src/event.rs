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
//! `getSelfSwitchId(i)` off it. The adapter supplies that object; the per-class
//! field layout is not read out of the record yet, so this module states the
//! access path and registers the gap rather than guessing fields
//! ([`SATD_EVENT_PARAMS`]).

use anyhow::{Result, bail};

/// Debt id: the per-class parameter layout inside the data record is unread.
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
