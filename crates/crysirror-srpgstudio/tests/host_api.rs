// SPDX-License-Identifier: MPL-2.0
//! Host-surface inventory and dispatch tests.
//!
//! The inventory is compile-time data read out of one retail copy, so these
//! tests need no game directory: they check the rows against each other, the
//! vocabulary, the debt register and the dispatch contract.

use std::cell::RefCell;

use crysirror_srpgstudio::event::{self, Cycle, MOVE_CONTINUE, MOVE_END, MOVE_SELECT, Phase};
use crysirror_srpgstudio::host_api::{
    self, DOCUMENTED_UNCHECKED, EvidenceClass, HOOKS, Hook, ROOT_MEMBERS, ResultClass, RootMember,
    SATD_DENOMINATOR, SATD_HOOK_SAVE, SATD_ROOT_OPEN, Status, Variant, call_hook, call_root,
};

/// The debt register the open rows point at.
const SATD: &str = include_str!("../SATD.md");

fn handled_member() -> &'static RootMember {
    ROOT_MEMBERS
        .iter()
        .find(|member| member.status == Status::Handled)
        .expect("at least one root member carries a complete contract")
}

fn open_member() -> &'static RootMember {
    ROOT_MEMBERS
        .iter()
        .find(|member| member.status == Status::Open)
        .expect("at least one root member is open")
}

fn hook_row(name: &str) -> &'static Hook {
    HOOKS
        .iter()
        .find(|hook| hook.name == name)
        .unwrap_or_else(|| panic!("{name} is listed"))
}

#[test]
fn srpg_root_call_dispatches_listed_member() {
    let member = handled_member();
    assert_eq!(member.status, Status::Handled);
    assert_eq!(member.result, ResultClass::Number);
    assert_eq!(member.args, &[0], "{} takes no argument", member.name);

    let seen: RefCell<Vec<String>> = RefCell::new(Vec::new());
    let answered = call_root(member.name, &[], &mut |row, args| {
        seen.borrow_mut()
            .push(format!("{}({})", row.name, args.len()));
        Ok(Variant::Number(640.0))
    })
    .expect("a listed member with a complete contract dispatches");
    assert_eq!(answered, Variant::Number(640.0));
    assert_eq!(seen.into_inner(), vec![format!("{}(0)", member.name)]);

    // Every handled row is reachable, and every open row refuses by name, so the
    // dispatch is not a two-row special case.
    let handled = ROOT_MEMBERS
        .iter()
        .filter(|member| member.status == Status::Handled)
        .count();
    assert_eq!(
        handled, 39,
        "the five pinned getters of 06.5, the 33 rows 06.8 established and the event \
         command object of 06.9"
    );
    for member in ROOT_MEMBERS.iter().filter(|m| m.status == Status::Open) {
        let message = call_root(member.name, &vec![Variant::Undefined; 9], &mut |_, _| {
            panic!("an open member must not reach the adapter")
        })
        .expect_err("open members refuse")
        .to_string();
        assert!(message.contains(member.name), "{message}");
    }
}

#[test]
fn srpg_root_members_cover_exercised_surface() {
    // 06.8: the surface the 255 units exercise, walked row by row under a
    // synthetic session. Every `Handled` row answers with the class the type
    // library declares, every `OriginalNoop` row answers `undefined` without
    // reaching the caller, and every `Open` row fails with its own name and its
    // recorded debt. The answer callback stands in for the adapter's session, so
    // the test needs no game copy and no device.
    let mut handled = 0;
    let mut open = 0;
    let mut noop = 0;
    for member in ROOT_MEMBERS {
        let arity = member.args[0];
        let args = vec![Variant::Number(1.0); arity];
        let reached = RefCell::new(0_u32);
        let answer = |_row: &'static RootMember, _args: &[Variant]| -> anyhow::Result<Variant> {
            Ok(match member.result {
                ResultClass::Undefined => Variant::Undefined,
                ResultClass::Boolean => Variant::Boolean(true),
                ResultClass::Number => Variant::Number(1.0),
                ResultClass::Text => Variant::Text("text".into()),
                ResultClass::Object => Variant::Handle(1),
                ResultClass::Unknown => panic!("{} declares no class", member.name),
            })
        };
        let mut answer = |row: &'static RootMember, args: &[Variant]| {
            *reached.borrow_mut() += 1;
            answer(row, args)
        };
        let outcome = call_root(member.name, &args, &mut answer);
        match member.status {
            Status::Handled => {
                handled += 1;
                let answered =
                    outcome.unwrap_or_else(|error| panic!("{} answers: {error}", member.name));
                assert_eq!(
                    answered.class(),
                    member.result,
                    "{} answers the class the type library declares",
                    member.name
                );
                assert_eq!(*reached.borrow(), 1, "{} reaches the session", member.name);
            }
            Status::OriginalNoop => {
                noop += 1;
                assert_eq!(
                    outcome.unwrap_or_else(|error| panic!("{} answers: {error}", member.name)),
                    Variant::Undefined,
                    "{} provably does nothing",
                    member.name
                );
                assert_eq!(*reached.borrow(), 0, "{} never reaches the session", member.name);
            }
            Status::Open => {
                open += 1;
                let message = outcome
                    .map(|value| panic!("{} answered {value:?} while it is Open", member.name))
                    .expect_err("an Open row refuses")
                    .to_string();
                assert!(message.contains(member.name), "{message}");
                assert!(message.contains(SATD_ROOT_OPEN), "{message}");
                assert_eq!(*reached.borrow(), 0, "{} must not reach the session", member.name);
            }
        }
    }

    // The rows are the whole exercised surface, so the three statuses account
    // for every row of the table and none is skipped by the walk above.
    assert_eq!(handled + open + noop, ROOT_MEMBERS.len());
    assert_eq!(
        handled,
        ROOT_MEMBERS
            .iter()
            .filter(|member| member.status == Status::Handled)
            .count(),
        "the walk visits every handled row"
    );
    // The 93 rows 06.5 recorded as Open split into the ones 06.8 established
    // from the type library and the handler bodies, and the ones whose handler
    // leaves the port. The numbers are the table's, not a target.
    assert_eq!(open, 59, "rows whose handler step the port cannot take");
    assert_eq!(handled, 39, "rows the type library and the handler establish");
}

/// The class a `Long` return declares, spelled once for the table check below.
const LONG: ResultClass = ResultClass::Number;

#[test]
fn srpg_root_classes_match_the_decomposed_type_library() {
    // The type library is the only source of a row's class, so every row names
    // the FUNCDESC it came from and none is left classless.
    let mut numbers = 0;
    let mut booleans = 0;
    let mut objects = 0;
    let mut undefined = 0;
    let mut text = 0;
    for member in ROOT_MEMBERS {
        assert!(
            member.statically.contains("type library IRootItem slot "),
            "{} names its FUNCDESC",
            member.name
        );
        match member.result {
            ResultClass::Unknown => panic!("{} is classless", member.name),
            LONG => numbers += 1,
            ResultClass::Boolean => booleans += 1,
            ResultClass::Object => objects += 1,
            ResultClass::Text => text += 1,
            ResultClass::Undefined => undefined += 1,
        }
    }
    assert!(numbers > 20, "{numbers} rows answer a long");
    assert_eq!(
        numbers + booleans + objects + text + undefined,
        ROOT_MEMBERS.len()
    );
}

#[test]
fn srpg_hook_call_round_trips_variants() {
    // One case per declared shape: none, one, two, three and four parameters,
    // carrying every variant shape the boundary models.
    let cases: Vec<(&str, Vec<Variant>, Variant)> = vec![
        ("Setup", vec![], Variant::Undefined),
        (
            "EraseMessage",
            vec![Variant::Text("text".into())],
            Variant::Undefined,
        ),
        (
            "CheckItem",
            vec![Variant::Handle(7), Variant::Handle(9)],
            Variant::Boolean(false),
        ),
        (
            "Draw",
            vec![
                Variant::Number(2.0),
                Variant::Number(0.0),
                Variant::Number(200.0),
            ],
            Variant::Undefined,
        ),
        (
            "GetUnitMoveCource",
            vec![
                Variant::Handle(3),
                Variant::Number(11.0),
                Variant::Number(4.0),
                Variant::Boolean(true),
            ],
            Variant::Handle(21),
        ),
    ];

    for (name, args, answer) in cases {
        let row = hook_row(name);
        assert_eq!(row.args.len(), args.len(), "{name} parameter count");
        let received: RefCell<Option<Vec<Variant>>> = RefCell::new(None);
        let value = call_hook(name, &args, &mut |hook, passed| {
            assert_eq!(hook.name, name, "the row travels with the call");
            *received.borrow_mut() = Some(passed.to_vec());
            Ok(answer.clone())
        })
        .unwrap_or_else(|error| panic!("{name} dispatches: {error}"));
        assert_eq!(value, answer, "{name} answer round-trips");
        assert_eq!(
            received.into_inner(),
            Some(args),
            "{name} arguments round-trip"
        );
    }
}

#[test]
fn srpg_evidence_classes_are_listed_per_member() {
    // Each row carries the three columns separately: the documented one is the
    // marker for "not consulted", the static one names the bytes, and the
    // inferred one states the reading.
    for member in ROOT_MEMBERS {
        assert_eq!(member.documented, DOCUMENTED_UNCHECKED, "{}", member.name);
        assert!(
            member.statically.len() > 20,
            "{} must name its static evidence",
            member.name
        );
        assert!(
            member.inferred.len() > 20,
            "{} must state the reading it leaves",
            member.name
        );
        assert_eq!(member.primary, EvidenceClass::Static, "{}", member.name);
    }
    for hook in HOOKS {
        assert_eq!(hook.documented, DOCUMENTED_UNCHECKED, "{}", hook.name);
        assert!(hook.statically.contains("ScriptCall_"), "{}", hook.name);
        assert!(!hook.inferred.is_empty(), "{}", hook.name);
        assert_eq!(hook.primary, EvidenceClass::Static, "{}", hook.name);
    }

    // The vocabulary has exactly three classes and no row rests on the
    // documented one, because no official reference was consulted.
    let classes = [
        EvidenceClass::Documented,
        EvidenceClass::Static,
        EvidenceClass::Inferred,
    ];
    assert_eq!(classes.len(), 3);
}

#[test]
fn srpg_open_api_is_registered_in_satd() {
    for member in ROOT_MEMBERS.iter().filter(|m| m.status == Status::Open) {
        assert!(!member.satd.is_empty(), "{} has no debt id", member.name);
        assert!(
            SATD.contains(member.satd),
            "{} names {}",
            member.name,
            member.satd
        );
        assert!(
            SATD.contains(member.name),
            "{} must be listed in the register",
            member.name
        );
    }
    for row in HOOKS.iter().filter(|h| h.status == Status::Open) {
        assert!(SATD.contains(row.satd), "{} names {}", row.name, row.satd);
        assert!(SATD.contains(row.name), "{} must be listed", row.name);
    }
    for member in ROOT_MEMBERS.iter().filter(|m| m.status != Status::Open) {
        assert!(member.satd.is_empty(), "{} is not open", member.name);
    }
    for row in HOOKS.iter().filter(|h| h.status != Status::Open) {
        assert!(row.satd.is_empty(), "{} is not open", row.name);
    }

    // The declared total is a register entry of its own, and the event
    // parameters carry one: no row may stand on an unregistered gap.
    assert!(SATD.contains(SATD_DENOMINATOR));
    assert!(SATD.contains(SATD_ROOT_OPEN));
    assert!(SATD.contains(SATD_HOOK_SAVE));
    assert!(SATD.contains(event::SATD_EVENT_PARAMS));
    for command in event::EVENT_COMMANDS {
        assert!(
            command.unit.starts_with("eventcommand\\"),
            "{}",
            command.class
        );
    }
}

#[test]
fn srpg_unlisted_root_member_fails_with_name() {
    let called = RefCell::new(0_u32);
    let message = call_root("getCurrentSessionX", &[], &mut |_, _| {
        *called.borrow_mut() += 1;
        Ok(Variant::Undefined)
    })
    .expect_err("an unlisted member must not dispatch")
    .to_string();
    assert!(message.contains("getCurrentSessionX"), "{message}");
    assert!(message.contains("ROOT_MEMBERS"), "{message}");
    assert!(message.contains(host_api::DENOMINATOR), "{message}");
    assert_eq!(*called.borrow(), 0, "the adapter must not be reached");

    // An open member is listed, so its refusal names the debt instead.
    let open = open_member();
    let message = call_root(open.name, &[], &mut |_, _| {
        panic!("an open member must not reach the adapter")
    })
    .expect_err("open members refuse")
    .to_string();
    assert!(message.contains(open.name), "{message}");
    assert!(message.contains(SATD_ROOT_OPEN), "{message}");

    // The declared class is enforced against the answer, not just documented.
    let member = handled_member();
    let message = call_root(member.name, &[], &mut |_, _| Ok(Variant::Handle(1)))
        .expect_err("a handle is not the declared number")
        .to_string();
    assert!(message.contains(member.name), "{message}");
    assert!(message.contains("number"), "{message}");
    assert!(message.contains("object"), "{message}");

    // Argument counts the units never use are refused.
    let message = call_root(member.name, &[Variant::Number(1.0)], &mut |_, _| {
        Ok(Variant::Number(0.0))
    })
    .expect_err("this member is called with no argument everywhere")
    .to_string();
    assert!(message.contains("[0]"), "{message}");
}

#[test]
fn srpg_inventory_has_no_partial_rows() {
    // Every row states one of three statuses; `Partial` does not exist, so a
    // half-established contract cannot be published as work in progress.
    for member in ROOT_MEMBERS {
        // The decomposed type library fixes every row's class, so no row states
        // `Unknown`: what an `Open` row lacks is the answer's source, not the
        // shape of the answer.
        assert_ne!(
            member.result,
            ResultClass::Unknown,
            "{} states the class its FUNCDESC declares",
            member.name
        );
        if member.status == Status::OriginalNoop {
            assert_eq!(member.result, ResultClass::Undefined, "{}", member.name);
        }
        assert!(!format!("{:?}", member.status).contains("Partial"));
    }
    for row in HOOKS {
        assert!(!format!("{:?}", row.status).contains("Partial"));
        if row.status == Status::Open {
            assert!(row.args.is_empty(), "{} has no established shape", row.name);
        }
    }
    let statuses = [Status::Handled, Status::Open, Status::OriginalNoop];
    assert_eq!(statuses.len(), 3);
    assert_eq!(
        HOOKS
            .iter()
            .filter(|h| h.status == Status::OriginalNoop)
            .count(),
        2,
        "the two empty retail defaults"
    );
}

#[test]
fn srpg_host_inventory_has_unique_ids() {
    // Names are unique inside each namespace and never shared across them: the
    // engine keeps `root.*`, `ScriptCall_*` and the command classes apart.
    let mut members: Vec<&str> = ROOT_MEMBERS.iter().map(|m| m.name).collect();
    let mut hooks: Vec<&str> = HOOKS.iter().map(|h| h.name).collect();
    let mut classes: Vec<&str> = event::EVENT_COMMANDS.iter().map(|c| c.class).collect();
    for names in [&members, &hooks, &classes] {
        let unique: std::collections::BTreeSet<&&str> = names.iter().collect();
        assert_eq!(unique.len(), names.len(), "duplicate id in {names:?}");
    }
    let unique_members = members.len();
    let unique_hooks = hooks.len();
    let unique_classes = classes.len();
    members.sort_unstable();
    hooks.sort_unstable();
    classes.sort_unstable();
    for member in &members {
        assert!(
            !hooks.contains(member),
            "{member} is both a member and a hook"
        );
        assert!(
            !classes.contains(member),
            "{member} is both a member and a class"
        );
    }
    for hook in &hooks {
        assert!(!classes.contains(hook), "{hook} is both a hook and a class");
    }

    // The counts are the frozen census numbers of one retail copy. The 06.1
    // probe reported 101 members; three of those matches sit in comment text,
    // so the exercised surface is 98 (see the module note and the register).
    assert_eq!(
        unique_members, 98,
        "root members exercised by the 255 units"
    );
    assert_eq!(unique_hooks, 27, "ScriptCall_* globals in .rdata");
    assert_eq!(unique_classes, 32, "eventcommand units in the store");
}

#[test]
fn srpg_hook_call_enforces_declared_parameter_count() {
    let message = call_hook("CheckItem", &[Variant::Handle(1)], &mut |_, _| {
        panic!("a wrong count must not reach the script host")
    })
    .expect_err("CheckItem takes unit and item")
    .to_string();
    assert!(message.contains("ScriptCall_CheckItem"), "{message}");
    assert!(message.contains("unit"), "{message}");
    assert!(message.contains("item"), "{message}");

    let message = call_hook("Save", &[], &mut |_, _| {
        panic!("an undeclared hook must not reach the script host")
    })
    .expect_err("ScriptCall_Save declares no shape")
    .to_string();
    assert!(message.contains("ScriptCall_Save"), "{message}");
    assert!(message.contains(SATD_HOOK_SAVE), "{message}");

    let message = call_hook("NotAHook", &[], &mut |_, _| Ok(Variant::Undefined))
        .expect_err("an unlisted hook has no row")
        .to_string();
    assert!(message.contains("ScriptCall_NotAHook"), "{message}");
}

#[test]
fn srpg_event_cycle_runs_enter_then_move() {
    let mut cycle = Cycle::start("ChoiceShowEventCommand").expect("the class is shipped");
    assert_eq!(cycle.phase(), Phase::Enter);
    assert_eq!(cycle.phase().method(), Some("enterEventCommandCycle"));
    assert_eq!(cycle.moves(), 0);

    cycle
        .entered(true)
        .expect("EnterResult.OK lets the command move");
    assert_eq!(cycle.phase(), Phase::Move);
    assert_eq!(cycle.phase().method(), Some("moveEventCommandCycle"));

    cycle
        .moved(MOVE_CONTINUE)
        .expect("CONTINUE asks for another move");
    assert_eq!(cycle.phase(), Phase::Move);
    assert_eq!(cycle.moves(), 1);

    cycle.moved(MOVE_END).expect("END finishes the command");
    assert_eq!(cycle.phase(), Phase::Done);
    assert_eq!(cycle.phase().method(), None);

    // EnterResult.NOTENTER ends the command without a move.
    let mut skipped = Cycle::start("TrophyChangeEventCommand").expect("the class is shipped");
    skipped
        .entered(false)
        .expect("NOTENTER is a normal outcome");
    assert_eq!(skipped.phase(), Phase::Done);
    assert_eq!(skipped.moves(), 0);

    // SELECT and CANCEL are boundaries too.
    for code in [MOVE_SELECT, event::MOVE_CANCEL] {
        let mut cycle = Cycle::start("MessageShowEventCommand").expect("shipped");
        cycle.entered(true).expect("entered");
        cycle.moved(code).expect("a boundary ends the command");
        assert_eq!(cycle.phase(), Phase::Done, "{code}");
    }
}

#[test]
fn srpg_event_cycle_rejects_unknown_class_and_move_code() {
    let message = Cycle::start("TeleportEventCommand")
        .expect_err("this copy ships no such class")
        .to_string();
    assert!(message.contains("TeleportEventCommand"), "{message}");
    assert!(message.contains("no command"), "{message}");

    let mut cycle = Cycle::start("GoldChangeEventCommand").expect("shipped");
    let message = cycle
        .moved(MOVE_CONTINUE)
        .expect_err("move before enter has no contract")
        .to_string();
    assert!(message.contains("GoldChangeEventCommand"), "{message}");
    assert!(message.contains("Enter"), "{message}");

    cycle.entered(true).expect("entered");
    let message = cycle
        .moved(123)
        .expect_err("123 is not a MoveResult value")
        .to_string();
    assert!(message.contains("123"), "{message}");
    assert!(message.contains("MoveResult"), "{message}");
}
