// SPDX-License-Identifier: MPL-2.0
//! `root.*` and `ScriptCall_*`: one row per member, and the dispatch that
//! enforces each row's contract.
//!
//! # What is counted, and what is not
//!
//! The engine publishes an embedded type library (`MyScriptLib`, interface
//! `IRootItem`) as the script global `root`, and its event layer calls 27
//! `ScriptCall_*` globals. The *declared* size of that surface is unknown: the
//! type library's name records are MIDL-compressed and its `FUNCDESC` total has
//! not been decomposed, so [`DENOMINATOR`] is the word `unknown` rather than a
//! number. What is measurable is the surface one copy exercises:
//! [`ROOT_MEMBERS`] holds one row per member the 255 script units actually
//! reach. That is a lower bound on the declared set and never a substitute for
//! it; [`SATD_DENOMINATOR`] carries the gap.
//!
//! The 06.1 probe reported 101 distinct members. An exhaustive pass over the
//! same store finds 98: three matches sat in comment text (`// Only this
//! function cannot refer to the root.`, `// root.resetConsole();`, `// Argument
//! of root.setAppScreenMode.`). The rows below are that correction.
//!
//! Every reference in the store sits inside a function body. No unit touches a
//! member while it is being evaluated, so there is no load-time member set to
//! pre-register: the object has to be bound before the first call.
//!
//! # Three evidence columns
//!
//! Each row lists the same three classes separately instead of collapsing them
//! into one verdict:
//!
//! | Column | Source |
//! | --- | --- |
//! | [`EvidenceClass::Documented`] | the official script reference. Not consulted here for any row: no official revision is matched to `1.316`, so [`DOCUMENTED_UNCHECKED`] marks every row |
//! | [`EvidenceClass::Static`] | the retail bytes: call sites in the 255 units, `function ScriptCall_*` declarations, the `MoveResult`/`EnterResult` enums |
//! | [`EvidenceClass::Inferred`] | the reading left over after the static facts, stated as a reading |
//!
//! # Status, and what a call does
//!
//! * [`Status::Handled`] — the row's contract is complete, so [`call_root`] /
//!   [`call_hook`] enforce it: argument shape, result class where the row
//!   declares one, the named failure branches, and the declared dependency.
//!   Nothing else is answered, and no value is invented.
//! * [`Status::Open`] — the contract is incomplete. A call fails by name and
//!   names the recorded debt; it never reaches the adapter with a guessed shape.
//!   Every such row is registered in `SATD.md`.
//! * [`Status::OriginalNoop`] — the retail default provably does nothing. Only
//!   used where the original's own definition shows it (an empty
//!   `ScriptCall_Initialize` body, `ScriptCall_GetFriendDirectoryName`'s bare
//!   `return ;`), never to paper over a missing contract.
//!
//! There is no `Partial` status. A row is either answered under a complete
//! contract or refused by name; a half-answer would be a silently wrong value.
//!
//! # Contract facets that are uniform
//!
//! Two facets do not vary per row, so they are stated once here instead of 125
//! times:
//!
//! * **Suspension.** No unit contains `await`, and the engine's dialect is
//!   JScript/ES3, which has no suspension point. On top of that, every row that
//!   carries [`Status::Handled`] is pinned by a call site that consumes the
//!   value inside one arithmetic expression (see each row's `inferred` column),
//!   so that call has to return before the expression can finish.
//! * **Failure.** Six `try`/`catch` blocks exist in the store, none of them
//!   around a [`Status::Handled`] row's call site, and no unit `throw`s. A
//!   member therefore has no script-visible failure branch, and a native
//!   refusal surfaces as a script exception, which the engine reports through
//!   its `ScriptErrorTerminate` policy.
//!
//! # Late binding
//!
//! `ScriptCall_*` are plain globals the scripts reassign, and plugin units do
//! so: `OT_AddStatus\UnitEP.js` wraps `ScriptCall_AppearEventUnit` in
//! `alias12 = ScriptCall_AppearEventUnit; ScriptCall_AppearEventUnit =
//! function(unit){…}`. [`call_hook`] therefore hands the *name* to the caller
//! and expects it to re-read the global on every call; caching the function
//! object would freeze the first definition and lose the override.
//!
//! # Why the caller answers
//!
//! [`call_root`] and [`call_hook`] take an answer/invoke callback rather than a
//! host type. The engine answers `root.*` from game session state, and mapping
//! a row onto host services belongs to the adapter that owns the session; this
//! module owns the inventory and the contract, so it stays answerable from a
//! test without a game copy and without a device.

use anyhow::{Result, bail};

/// Size of the declared host surface, which is not established.
///
/// The type library's `FUNCDESC` total is open, so no number may stand here.
pub const DENOMINATOR: &str = "unknown";

/// Open contract for [`ROOT_MEMBERS`] rows (`SATD.md`).
pub const SATD_ROOT_OPEN: &str = "SATD-srpgstudio-root-open";
/// Open declared total for the host surface (`SATD.md`).
pub const SATD_DENOMINATOR: &str = "SATD-srpgstudio-host-denominator";
/// `ScriptCall_Save` has no script-side declaration (`SATD.md`).
pub const SATD_HOOK_SAVE: &str = "SATD-srpgstudio-hook-save";
/// Marker for the documented column: no official reference was consulted.
pub const DOCUMENTED_UNCHECKED: &str =
    "not consulted: no official script reference is matched to 1.316";

/// Which class of evidence a row rests on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EvidenceClass {
    /// The vendor's script reference. Never the sole basis of a row here.
    Documented,
    /// Bytes: call sites, declarations, enums.
    Static,
    /// A reading that the static facts leave open.
    Inferred,
}

/// How far a row's contract has been established.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Status {
    /// Complete contract: dispatch enforces it.
    Handled,
    /// Incomplete contract: calls fail by name and the debt is registered.
    Open,
    /// The original's own definition does nothing.
    OriginalNoop,
}

/// Class of the value a member answers with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ResultClass {
    /// JScript `undefined`: no value.
    Undefined,
    Boolean,
    Number,
    Text,
    /// An object or an opaque handle.
    Object,
    /// Not established.
    Unknown,
}

impl ResultClass {
    pub fn label(self) -> &'static str {
        match self {
            ResultClass::Undefined => "undefined",
            ResultClass::Boolean => "boolean",
            ResultClass::Number => "number",
            ResultClass::Text => "text",
            ResultClass::Object => "object",
            ResultClass::Unknown => "unknown",
        }
    }
}

/// State a member reads, so the adapter can bind it to the right owner.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Dependency {
    /// Not established, or no state beyond the arguments.
    Unset,
    /// Pointer position from the host input device.
    HostInput,
    /// Game-area geometry of the current session window.
    SessionScreen,
    /// The session's random stream.
    SessionRng,
}

/// A value crossing the host boundary, shaped like the engine's VARIANT.
///
/// Arguments and results travel as `IDispatch`/VARIANT in the original, so the
/// boundary models the variant and not the script engine's own value type.
#[derive(Debug, Clone, PartialEq)]
pub enum Variant {
    Undefined,
    Boolean(bool),
    Number(f64),
    Text(String),
    /// Opaque handle; the engine hands these out and takes them back by value.
    Handle(u32),
}

impl Variant {
    pub fn class(&self) -> ResultClass {
        match self {
            Variant::Undefined => ResultClass::Undefined,
            Variant::Boolean(_) => ResultClass::Boolean,
            Variant::Number(_) => ResultClass::Number,
            Variant::Text(_) => ResultClass::Text,
            Variant::Handle(_) => ResultClass::Object,
        }
    }
}

/// One `root.*` member.
#[derive(Debug, Clone, Copy)]
pub struct RootMember {
    pub name: &'static str,
    /// Argument counts the units use. One entry until a unit calls the member
    /// with another count.
    pub args: &'static [usize],
    /// Result class the row declares. `Unknown` on an open row.
    pub result: ResultClass,
    pub dependency: Dependency,
    /// Class the row rests on; `Static` for every row of this copy.
    pub primary: EvidenceClass,
    pub documented: &'static str,
    pub statically: &'static str,
    pub inferred: &'static str,
    pub status: Status,
    /// Debt id when `status` is [`Status::Open`], empty otherwise.
    pub satd: &'static str,
}

const fn root_row(
    name: &'static str,
    args: &'static [usize],
    result: ResultClass,
    dependency: Dependency,
    statically: &'static str,
    inferred: &'static str,
    status: Status,
    satd: &'static str,
) -> RootMember {
    RootMember {
        name,
        args,
        result,
        dependency,
        primary: EvidenceClass::Static,
        documented: DOCUMENTED_UNCHECKED,
        statically,
        inferred,
        status,
        satd,
    }
}

/// One engine→script hook.
#[derive(Debug, Clone, Copy)]
pub struct Hook {
    pub name: &'static str,
    /// Parameter names the retail default declares, in order. Empty on an open
    /// row, where no shape is established.
    pub args: &'static [&'static str],
    /// Result class of the retail default body.
    pub result: ResultClass,
    pub primary: EvidenceClass,
    pub documented: &'static str,
    pub statically: &'static str,
    pub inferred: &'static str,
    pub status: Status,
    pub satd: &'static str,
}

const fn hook_row(
    name: &'static str,
    args: &'static [&'static str],
    result: ResultClass,
    statically: &'static str,
    inferred: &'static str,
    status: Status,
    satd: &'static str,
) -> Hook {
    Hook {
        name,
        args,
        result,
        primary: EvidenceClass::Static,
        documented: DOCUMENTED_UNCHECKED,
        statically,
        inferred,
        status,
        satd,
    }
}

/// The `root.*` surface this copy exercises, one row per member.
pub const ROOT_MEMBERS: &[RootMember] = &[
    root_row(
        "changeScene",
        &[1],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [1]; 6 call sites in 5 units; e.g. scene\\scene-battleresult.js:65",
        "result class unestablished (uses: statement 6)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "closeMap",
        &[0],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [0]; 1 call site in 1 unit; e.g. utility\\utility-event.js:377",
        "result class unestablished (uses: statement 1)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "createEmptyHandle",
        &[0],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [0]; 4 call sites in 4 units; e.g. base\\base-objects.js:141",
        "result class unestablished (uses: argument 1, returned 3)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "createResourceHandle",
        &[5],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [5]; 6 call sites in 6 units; e.g. base\\base-top.js:123",
        "result class unestablished (uses: assigned 3, returned 3)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "drawAsyncEventData",
        &[0],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [0]; 1 call site in 1 unit; e.g. executive\\executive-scriptcall.js:117",
        "result class unestablished (uses: statement 1)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "drawCharChipHpGauge",
        &[3],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [3]; 1 call site in 1 unit; e.g. singleton\\singleton-customcharchip.js:118",
        "result class unestablished (uses: statement 1)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "drawCharChipStateIcon",
        &[3],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [3]; 1 call site in 1 unit; e.g. singleton\\singleton-customcharchip.js:124",
        "result class unestablished (uses: statement 1)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "drawCharChipSymbol",
        &[3],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [3]; 1 call site in 1 unit; e.g. singleton\\singleton-customcharchip.js:112",
        "result class unestablished (uses: statement 1)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "drawFadeLight",
        &[3],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [3]; 3 call sites in 1 unit; e.g. utility\\utility-panel.js:95",
        "result class unestablished (uses: statement 3)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "drawMapAll",
        &[1],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [1]; 3 call sites in 3 units; e.g. screen\\screen-loadsave.js:714",
        "result class unestablished (uses: statement 3)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "drawWavePanel",
        &[3],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [3]; 2 call sites in 1 unit; e.g. utility\\utility-panel.js:98",
        "result class unestablished (uses: statement 2)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "duplicateItem",
        &[1],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [1]; 2 call sites in 2 units; e.g. screen\\screen-shop.js:588",
        "result class unestablished (uses: assigned 2)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "endEventCommand",
        &[1],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [1]; 2 call sites in 1 unit; e.g. executive\\executive-eventcommandcontroller.js:49",
        "result class unestablished (uses: statement 2)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "endGame",
        &[0],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [0]; 4 call sites in 3 units; e.g. scene\\scene-eventtest.js:64",
        "result class unestablished (uses: statement 4)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "getAnimePreference",
        &[0],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [0]; 22 call sites in 5 units; e.g. attack\\attack_commonbattle.js:643",
        "result class unestablished (uses: assigned 1, object 21)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "getAppScreenMode",
        &[0],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [0]; 1 call site in 1 unit; e.g. singleton\\singleton-mouse.js:417",
        "result class unestablished (uses: other 1)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "getBacklogCommand",
        &[1],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [1]; 1 call site in 1 unit; e.g. utility\\utility-messageview.js:754",
        "result class unestablished (uses: assigned 1)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "getBacklogCommandCount",
        &[0],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [0]; 1 call site in 1 unit; e.g. utility\\utility-messageview.js:751",
        "result class unestablished (uses: assigned 1)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "getBaseData",
        &[0],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [0]; 90 call sites in 32 units; e.g. attack\\attack_order.js:692",
        "result class unestablished (uses: assigned 2, object 88)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "getBaseScene",
        &[0],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [0]; 24 call sites in 17 units; e.g. eventcommand\\eventcommand-savecall.js:62",
        "result class unestablished (uses: argument 1, assigned 4, other 19)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "getChainEvent",
        &[1],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [1]; 2 call sites in 2 units; e.g. eventcommand\\eventcommand-damagehit.js:398",
        "result class unestablished (uses: assigned 1, other 1)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "getChainEventCount",
        &[0],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [0]; 1 call site in 1 unit; e.g. executive\\executive-eventcommandmanager.js:172",
        "result class unestablished (uses: assigned 1)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "getCharChipHeight",
        &[0],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [0]; 1 call site in 1 unit; e.g. singleton\\singleton-wrapper.js:5",
        "result class unestablished (uses: assigned 1)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "getCharChipWidth",
        &[0],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [0]; 1 call site in 1 unit; e.g. singleton\\singleton-wrapper.js:4",
        "result class unestablished (uses: assigned 1)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "getConfigInfo",
        &[0],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [0]; 7 call sites in 3 units; e.g. attack\\attack_realbattle.js:2485",
        "result class unestablished (uses: object 7)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "getCurrentScene",
        &[0],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [0]; 22 call sites in 12 units; e.g. executive\\executive-scriptcall.js:87",
        "result class unestablished (uses: assigned 2, condition 1, other 19)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "getCurrentSession",
        &[0],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [0]; 229 call sites in 65 units; e.g. base\\base-listcommand.js:159",
        "result class unestablished (uses: assigned 36, object 191, other 2)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "getDataEditor",
        &[0],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [0]; 4 call sites in 3 units; e.g. attack\\attack_flow.js:982",
        "result class unestablished (uses: assigned 2, object 2)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "getDefaultMessageLayout",
        &[1],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [1]; 6 call sites in 4 units; e.g. eventcommand\\eventcommand-messageshow.js:95",
        "result class unestablished (uses: assigned 1, returned 5)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "getEventCommandObject",
        &[0],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [0]; 76 call sites in 36 units; e.g. eventcommand\\eventcommand-backgroundchange.js:47",
        "result class unestablished (uses: argument 3, assigned 44, object 29)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "getEventCommandType",
        &[0],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [0]; 6 call sites in 4 units; e.g. attack\\attack_core.js:32",
        "result class unestablished (uses: assigned 4, other 2)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "getEventExitCode",
        &[0],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [0]; 2 call sites in 2 units; e.g. executive\\executive-eventcommandmanager.js:159",
        "result class unestablished (uses: assigned 1, other 1)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "getEventGenerator",
        &[0],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [0]; 6 call sites in 5 units; e.g. item\\item-rescue.js:180",
        "result class unestablished (uses: assigned 6)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "getExternalData",
        &[0],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [0]; 40 call sites in 8 units; e.g. scene\\scene-title.js:851",
        "result class unestablished (uses: object 40)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "getGameAreaHeight",
        &[0],
        ResultClass::Number,
        Dependency::SessionScreen,
        "shapes [0]; 77 call sites in 29 units; e.g. attack\\attack_commonbattle.js:979",
        "Number: arithmetic at attack\\attack_easybattle.js:850; the pinning site consumes the value inside one expression, so that call cannot suspend; no call site sits inside try/catch",
        Status::Handled,
        "",
    ),
    root_row(
        "getGameAreaWidth",
        &[0],
        ResultClass::Number,
        Dependency::SessionScreen,
        "shapes [0]; 43 call sites in 21 units; e.g. attack\\attack_commonbattle.js:979",
        "Number: arithmetic at attack\\attack_easybattle.js:845; the pinning site consumes the value inside one expression, so that call cannot suspend; no call site sits inside try/catch",
        Status::Handled,
        "",
    ),
    root_row(
        "getGlobalCustomRenderer",
        &[0],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [0]; 2 call sites in 1 unit; e.g. singleton\\singleton-rendercontrol.js:237",
        "result class unestablished (uses: other 2)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "getGraphicsManager",
        &[0],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [0]; 53 call sites in 18 units; e.g. attack\\attack_commonbattle.js:962",
        "result class unestablished (uses: assigned 8, object 45)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "getHpDecoration",
        &[1],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [1]; 1 call site in 1 unit; e.g. singleton\\singleton-currentmap.js:438",
        "result class unestablished (uses: assigned 1)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "getIconDecoration",
        &[0],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [0]; 1 call site in 1 unit; e.g. singleton\\singleton-currentmap.js:565",
        "result class unestablished (uses: assigned 1)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "getIconHeight",
        &[0],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [0]; 1 call site in 1 unit; e.g. singleton\\singleton-wrapper.js:7",
        "result class unestablished (uses: assigned 1)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "getIconWidth",
        &[0],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [0]; 1 call site in 1 unit; e.g. singleton\\singleton-wrapper.js:6",
        "result class unestablished (uses: assigned 1)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "getLargeFaceHeight",
        &[0],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [0]; 3 call sites in 3 units; e.g. screen\\screen-extra.js:477",
        "result class unestablished (uses: assigned 3)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "getLargeFaceWidth",
        &[0],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [0]; 3 call sites in 3 units; e.g. screen\\screen-extra.js:476",
        "result class unestablished (uses: assigned 3)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "getLoadSaveManager",
        &[0],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [0]; 8 call sites in 4 units; e.g. scene\\scene-title.js:120",
        "result class unestablished (uses: assigned 2, object 6)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "getMapChipHeight",
        &[0],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [0]; 1 call site in 1 unit; e.g. singleton\\singleton-wrapper.js:9",
        "result class unestablished (uses: assigned 1)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "getMapChipWidth",
        &[0],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [0]; 1 call site in 1 unit; e.g. singleton\\singleton-wrapper.js:8",
        "result class unestablished (uses: assigned 1)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "getMaterialManager",
        &[0],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [0]; 23 call sites in 8 units; e.g. utility\\utility-messageanalyze.js:231",
        "result class unestablished (uses: object 23)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "getMediaManager",
        &[0],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [0]; 31 call sites in 11 units; e.g. attack\\attack_commonbattle.js:1046",
        "result class unestablished (uses: object 31)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "getMetaSession",
        &[0],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [0]; 146 call sites in 25 units; e.g. eventcommand\\eventcommand-bonuschange.js:36",
        "result class unestablished (uses: object 146)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "getMouseX",
        &[0],
        ResultClass::Number,
        Dependency::HostInput,
        "shapes [0]; 6 call sites in 1 unit; e.g. singleton\\singleton-mouse.js:102",
        "Number: arithmetic at singleton\\singleton-mouse.js:102; the pinning site consumes the value inside one expression, so that call cannot suspend; no call site sits inside try/catch",
        Status::Handled,
        "",
    ),
    root_row(
        "getMouseY",
        &[0],
        ResultClass::Number,
        Dependency::HostInput,
        "shapes [0]; 6 call sites in 1 unit; e.g. singleton\\singleton-mouse.js:103",
        "Number: arithmetic at singleton\\singleton-mouse.js:103; the pinning site consumes the value inside one expression, so that call cannot suspend; no call site sits inside try/catch",
        Status::Handled,
        "",
    ),
    root_row(
        "getObjectGenerator",
        &[0],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [0]; 1 call site in 1 unit; e.g. map\\map-turnchange.js:1171",
        "result class unestablished (uses: object 1)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "getRandomNumber",
        &[0],
        ResultClass::Number,
        Dependency::SessionRng,
        "shapes [0]; 5 call sites in 3 units; e.g. singleton\\singleton-calculator.js:1236",
        "Number: arithmetic at singleton\\singleton-calculator.js:1236; the pinning site consumes the value inside one expression, so that call cannot suspend; no call site sits inside try/catch",
        Status::Handled,
        "",
    ),
    root_row(
        "getResourceProfiler",
        &[0],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [0]; 1 call site in 1 unit; e.g. utility\\utility-anime.js:979",
        "result class unestablished (uses: assigned 1)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "getRestPreference",
        &[0],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [0]; 9 call sites in 5 units; e.g. scene\\scene-rest.js:76",
        "result class unestablished (uses: object 9)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "getSceneController",
        &[0],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [0]; 29 call sites in 14 units; e.g. attack\\attack_flow.js:283",
        "result class unestablished (uses: object 29)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "getScreenEffect",
        &[0],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [0]; 9 call sites in 4 units; e.g. attack\\attack_easybattle.js:95",
        "result class unestablished (uses: assigned 9)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "getScriptVersion",
        &[0],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [0]; 2 call sites in 1 unit; e.g. ステータスウィンドウ軍別色.js:135",
        "result class unestablished (uses: assigned 1, other 1)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "getStoryPreference",
        &[0],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [0]; 10 call sites in 3 units; e.g. screen\\screen-extra.js:410",
        "result class unestablished (uses: object 10)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "getSymbolDecoration",
        &[1],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [1]; 1 call site in 1 unit; e.g. singleton\\singleton-currentmap.js:513",
        "result class unestablished (uses: assigned 1)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "getUserExtension",
        &[0],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [0]; 17 call sites in 5 units; e.g. screen\\screen-experiencedistribution.js:451",
        "result class unestablished (uses: object 17)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "getVideoManager",
        &[0],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [0]; 4 call sites in 1 unit; e.g. attack\\attack_realbattle.js:2398",
        "result class unestablished (uses: object 4)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "getViewportX",
        &[0],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [0]; 8 call sites in 3 units; e.g. attack\\attack_realbattle.js:2326",
        "result class unestablished (uses: assigned 2, statement 6)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "getViewportY",
        &[0],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [0]; 8 call sites in 3 units; e.g. attack\\attack_realbattle.js:2327",
        "result class unestablished (uses: assigned 2, statement 6)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "isAbsoluteHit",
        &[0],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [0]; 1 call site in 1 unit; e.g. singleton\\singleton-calculator.js:240",
        "result class unestablished (uses: argument 1)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "isEventBackgroundVisible",
        &[0],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [0]; 1 call site in 1 unit; e.g. screen\\screen-recollection.js:244",
        "result class unestablished (uses: statement 1)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "isEventSceneActived",
        &[0],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [0]; 2 call sites in 2 units; e.g. executive\\executive-eventcommandmanager.js:137",
        "result class unestablished (uses: statement 2)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "isEventSkipMode",
        &[0],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [0]; 3 call sites in 3 units; e.g. base\\base-objects.js:51",
        "result class unestablished (uses: condition 1, statement 2)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "isHighPerfMode",
        &[0],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [0]; 1 call site in 1 unit; e.g. singleton\\singleton-wrapper.js:258",
        "result class unestablished (uses: returned 1)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "isInputAction",
        &[1],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [1]; 9 call sites in 2 units; e.g. base\\base-scrollbar.js:34",
        "result class unestablished (uses: argument 1, condition 5, returned 3)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "isInputState",
        &[1],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [1]; 12 call sites in 3 units; e.g. singleton\\singleton-inputcontrol.js:40",
        "result class unestablished (uses: argument 8, condition 1, returned 3)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "isLargeFaceUse",
        &[0],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [0]; 5 call sites in 3 units; e.g. screen\\screen-extra.js:433",
        "result class unestablished (uses: argument 2, condition 1, statement 2)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "isMessageBlackOutEnabled",
        &[0],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [0]; 1 call site in 1 unit; e.g. utility\\utility-messageview.js:490",
        "result class unestablished (uses: argument 1)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "isMessageWindowFixed",
        &[0],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [0]; 1 call site in 1 unit; e.g. utility\\utility-messageview.js:576",
        "result class unestablished (uses: returned 1)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "isMouseAction",
        &[1],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [1]; 16 call sites in 4 units; e.g. screen\\screen-stockitemtrade.js:777",
        "result class unestablished (uses: argument 3, returned 1, statement 12)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "isMouseState",
        &[1],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [1]; 1 call site in 1 unit; e.g. メッセージ：キャンセルでの早送り禁止.js:78",
        "result class unestablished (uses: other 1)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "isOpeningEventSkip",
        &[0],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [0]; 3 call sites in 2 units; e.g. scene\\scene-battlesetup.js:314",
        "result class unestablished (uses: argument 3)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "isSystemSettings",
        &[1],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [1]; 3 call sites in 3 units; e.g. singleton\\singleton-currentmap.js:193",
        "result class unestablished (uses: statement 3)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "isTestPlay",
        &[0],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [0]; 1 call site in 1 unit; e.g. utility\\utility-commandlayout.js:149",
        "result class unestablished (uses: statement 1)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "log",
        &[0, 1],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [0, 1]; 35 call sites in 7 units; e.g. OT_ExtraConfigSkill\\ExtraConfigBase.js:147",
        "result class unestablished (uses: statement 35)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "msg",
        &[0, 1],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [0, 1]; 3 call sites in 2 units; e.g. base\\base-top.js:53",
        "result class unestablished (uses: statement 3)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "openMap",
        &[1],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [1]; 1 call site in 1 unit; e.g. utility\\utility-event.js:417",
        "result class unestablished (uses: statement 1)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "queryAnime",
        &[0],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [0]; 32 call sites in 13 units; e.g. attack\\attack_easybattle.js:811",
        "result class unestablished (uses: assigned 24, other 6, returned 2)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "queryCommand",
        &[0, 1],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [0, 1]; 64 call sites in 15 units; e.g. attack\\attack_easybattle.js:564",
        "result class unestablished (uses: argument 19, assigned 22, returned 23)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "queryGraphicsHandle",
        &[0, 1],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [0, 1]; 7 call sites in 5 units; e.g. attack\\attack_commonbattle.js:974",
        "result class unestablished (uses: assigned 4, returned 3)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "queryScreen",
        &[0],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [0]; 33 call sites in 24 units; e.g. screen\\screen-communication.js:50",
        "result class unestablished (uses: returned 33)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "querySoundHandle",
        &[0, 1],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [0, 1]; 12 call sites in 8 units; e.g. attack\\attack_flow.js:433",
        "result class unestablished (uses: argument 4, assigned 5, returned 3)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "queryTextUI",
        &[0, 1],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [0, 1]; 88 call sites in 49 units; e.g. base\\base-objects.js:217",
        "result class unestablished (uses: assigned 27, object 5, other 1, returned 55)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "queryUI",
        &[0],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [0]; 39 call sites in 24 units; e.g. base\\base-scrollbar.js:365",
        "result class unestablished (uses: assigned 28, returned 11)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "resetGame",
        &[0],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [0]; 2 call sites in 2 units; e.g. scene\\scene-ending.js:53",
        "result class unestablished (uses: statement 2)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "resetVisualEventObject",
        &[0],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [0]; 3 call sites in 3 units; e.g. scene\\scene-battleresult.js:474",
        "result class unestablished (uses: statement 3)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "setEventExitCode",
        &[1],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [1]; 2 call sites in 1 unit; e.g. executive\\executive-eventcommandcontroller.js:26",
        "result class unestablished (uses: statement 2)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "setEventSkipMode",
        &[1],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [1]; 11 call sites in 7 units; e.g. base\\base-objects.js:35",
        "result class unestablished (uses: statement 11)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "setMousePos",
        &[2],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [2]; 1 call site in 1 unit; e.g. utility\\utility-scroll.js:182",
        "result class unestablished (uses: statement 1)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "setSelfSwitch",
        &[2],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [2]; 2 call sites in 2 units; e.g. eventcommand\\eventcommand-choiceshow.js:126",
        "result class unestablished (uses: statement 2)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "setViewportPos",
        &[2],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [2]; 2 call sites in 1 unit; e.g. utility\\utility-object.js:363",
        "result class unestablished (uses: statement 2)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
    root_row(
        "startBackgroundChange",
        &[0],
        ResultClass::Unknown,
        Dependency::Unset,
        "shapes [0]; 2 call sites in 1 unit; e.g. eventcommand\\eventcommand-backgroundchange.js:50",
        "result class unestablished (uses: statement 2)",
        Status::Open,
        SATD_ROOT_OPEN,
    ),
];

/// The 27 `ScriptCall_*` globals the event layer calls, one row per hook.
pub const HOOKS: &[Hook] = &[
    hook_row(
        "AppearEventUnit",
        &["unit"],
        ResultClass::Undefined,
        "executive-scriptcall.js:162 declares function ScriptCall_AppearEventUnit(unit)",
        "68 body bytes; the script owns the value, so each call re-reads the global; OT_AddStatus\\UnitEP.js overrides it",
        Status::Handled,
        "",
    ),
    hook_row(
        "Backup",
        &[],
        ResultClass::Undefined,
        "executive-scriptcall.js:15 declares function ScriptCall_Backup()",
        "22 body bytes; the script owns the value, so each call re-reads the global",
        Status::Handled,
        "",
    ),
    hook_row(
        "CheckDebugAction",
        &[],
        ResultClass::Boolean,
        "executive-scriptcall.js:150 declares function ScriptCall_CheckDebugAction()",
        "64 body bytes; the script owns the value, so each call re-reads the global",
        Status::Handled,
        "",
    ),
    hook_row(
        "CheckGameAcceleration",
        &[],
        ResultClass::Boolean,
        "executive-scriptcall.js:262 declares function ScriptCall_CheckGameAcceleration()",
        "41 body bytes; the script owns the value, so each call re-reads the global",
        Status::Handled,
        "",
    ),
    hook_row(
        "CheckInput",
        &["reason"],
        ResultClass::Boolean,
        "executive-scriptcall.js:126 declares function ScriptCall_CheckInput(reason)",
        "194 body bytes; the script owns the value, so each call re-reads the global",
        Status::Handled,
        "",
    ),
    hook_row(
        "CheckItem",
        &["unit", "item"],
        ResultClass::Boolean,
        "executive-scriptcall.js:186 declares function ScriptCall_CheckItem(unit, item)",
        "42 body bytes; the script owns the value, so each call re-reads the global",
        Status::Handled,
        "",
    ),
    hook_row(
        "DebugAction",
        &[],
        ResultClass::Undefined,
        "executive-scriptcall.js:144 declares function ScriptCall_DebugAction()",
        "53 body bytes; the script owns the value, so each call re-reads the global",
        Status::Handled,
        "",
    ),
    hook_row(
        "DisableTurnSkip",
        &[],
        ResultClass::Undefined,
        "executive-scriptcall.js:254 declares function ScriptCall_DisableTurnSkip()",
        "76 body bytes; the script owns the value, so each call re-reads the global",
        Status::Handled,
        "",
    ),
    hook_row(
        "Draw",
        &["sceneType", "layerNumber", "commandType"],
        ResultClass::Undefined,
        "executive-scriptcall.js:108 declares function ScriptCall_Draw(sceneType, layerNumber, commandType)",
        "233 body bytes; the script owns the value, so each call re-reads the global",
        Status::Handled,
        "",
    ),
    hook_row(
        "Enter",
        &["sceneType", "commandType"],
        ResultClass::Unknown,
        "executive-scriptcall.js:51 declares function ScriptCall_Enter(sceneType, commandType)",
        "186 body bytes; the script owns the value, so each call re-reads the global",
        Status::Handled,
        "",
    ),
    hook_row(
        "EraseMessage",
        &["value"],
        ResultClass::Undefined,
        "executive-scriptcall.js:156 declares function ScriptCall_EraseMessage(value)",
        "40 body bytes; the script owns the value, so each call re-reads the global",
        Status::Handled,
        "",
    ),
    hook_row(
        "GetFriendDirectoryName",
        &[],
        ResultClass::Undefined,
        "executive-scriptcall.js:267 declares function ScriptCall_GetFriendDirectoryName()",
        "default body is `return ;`: no value, no effect; no unit overrides it",
        Status::OriginalNoop,
        "",
    ),
    hook_row(
        "GetMoveCostArray",
        &["unit"],
        ResultClass::Object,
        "executive-scriptcall.js:217 declares function ScriptCall_GetMoveCostArray(unit)",
        "191 body bytes; the script owns the value, so each call re-reads the global",
        Status::Handled,
        "",
    ),
    hook_row(
        "GetSimulationFilterFlag",
        &["unit"],
        ResultClass::Unknown,
        "executive-scriptcall.js:203 declares function ScriptCall_GetSimulationFilterFlag(unit)",
        "199 body bytes; the script owns the value, so each call re-reads the global",
        Status::Handled,
        "",
    ),
    hook_row(
        "GetUnitAttackRange",
        &["unit"],
        ResultClass::Object,
        "executive-scriptcall.js:192 declares function ScriptCall_GetUnitAttackRange(unit)",
        "85 body bytes; the script owns the value, so each call re-reads the global",
        Status::Handled,
        "",
    ),
    hook_row(
        "GetUnitMoveCource",
        &["unit", "xGoal", "yGoal", "isTerrainDisabled"],
        ResultClass::Object,
        "executive-scriptcall.js:231 declares function ScriptCall_GetUnitMoveCource(unit, xGoal, yGoal, isTerrainDisabled)",
        "380 body bytes; the script owns the value, so each call re-reads the global",
        Status::Handled,
        "",
    ),
    hook_row(
        "GetWeapon",
        &["unit"],
        ResultClass::Object,
        "executive-scriptcall.js:175 declares function ScriptCall_GetWeapon(unit)",
        "42 body bytes; the script owns the value, so each call re-reads the global",
        Status::Handled,
        "",
    ),
    hook_row(
        "Initialize",
        &["startupInfo"],
        ResultClass::Undefined,
        "executive-scriptcall.js:4 declares function ScriptCall_Initialize(startupInfo)",
        "default body is empty; no unit of this copy overrides it",
        Status::OriginalNoop,
        "",
    ),
    hook_row(
        "Load",
        &["customObject"],
        ResultClass::Undefined,
        "executive-scriptcall.js:43 declares function ScriptCall_Load(customObject)",
        "32 body bytes; the script owns the value, so each call re-reads the global",
        Status::Handled,
        "",
    ),
    hook_row(
        "Move",
        &["sceneType", "commandType"],
        ResultClass::Unknown,
        "executive-scriptcall.js:74 declares function ScriptCall_Move(sceneType, commandType)",
        "449 body bytes; the script owns the value, so each call re-reads the global",
        Status::Handled,
        "",
    ),
    hook_row(
        "NewCustomRenderer",
        &["unit"],
        ResultClass::Undefined,
        "executive-scriptcall.js:169 declares function ScriptCall_NewCustomRenderer(unit)",
        "47 body bytes; the script owns the value, so each call re-reads the global",
        Status::Handled,
        "",
    ),
    hook_row(
        "Reset",
        &[],
        ResultClass::Undefined,
        "executive-scriptcall.js:28 declares function ScriptCall_Reset()",
        "195 body bytes; the script owns the value, so each call re-reads the global",
        Status::Handled,
        "",
    ),
    hook_row(
        "Retry",
        &["customObject"],
        ResultClass::Undefined,
        "executive-scriptcall.js:22 declares function ScriptCall_Retry(customObject)",
        "33 body bytes; the script owns the value, so each call re-reads the global",
        Status::Handled,
        "",
    ),
    hook_row(
        "Save",
        &[],
        ResultClass::Unknown,
        "no unit declares ScriptCall_Save; the name is in .rdata only",
        "argument shape unestablished",
        Status::Open,
        SATD_HOOK_SAVE,
    ),
    hook_row(
        "Setup",
        &[],
        ResultClass::Undefined,
        "executive-scriptcall.js:9 declares function ScriptCall_Setup()",
        "21 body bytes; the script owns the value, so each call re-reads the global",
        Status::Handled,
        "",
    ),
    hook_row(
        "TurnEnd",
        &[],
        ResultClass::Undefined,
        "executive-scriptcall.js:248 declares function ScriptCall_TurnEnd()",
        "22 body bytes; the script owns the value, so each call re-reads the global",
        Status::Handled,
        "",
    ),
    hook_row(
        "isItemReused",
        &["checkerArray", "item"],
        ResultClass::Boolean,
        "executive-scriptcall.js:180 declares function ScriptCall_isItemReused(checkerArray, item)",
        "58 body bytes; the script owns the value, so each call re-reads the global",
        Status::Handled,
        "",
    ),
];

/// Look a member up by the name a unit uses.
pub fn root_member(name: &str) -> Option<&'static RootMember> {
    ROOT_MEMBERS.iter().find(|member| member.name == name)
}

/// Look a hook up by the name the event layer uses.
pub fn hook(name: &str) -> Option<&'static Hook> {
    HOOKS.iter().find(|hook| hook.name == name)
}

/// What answers a member: the adapter, which owns the session.
pub type RootAnswer<'a> = dyn FnMut(&'static RootMember, &[Variant]) -> Result<Variant> + 'a;

/// What invokes a hook: the script host, resolving the global by name.
///
/// The callback must re-read the global on every call; a cached function object
/// would keep a definition the plugin units have since replaced.
pub type HookInvoke<'a> = dyn FnMut(&'static Hook, &[Variant]) -> Result<Variant> + 'a;

/// Call one `root.*` member under its declared contract.
///
/// Answers `Undefined` for an [`Status::OriginalNoop`] row without asking the
/// adapter. Fails by name — with the member's name, its recorded debt, its
/// argument shapes or its declared class — for a member that is not listed, is
/// [`Status::Open`], is called with an unobserved argument count, or is answered
/// with a value of the wrong class.
pub fn call_root(
    member_name: &str,
    args: &[Variant],
    answer: &mut RootAnswer<'_>,
) -> Result<Variant> {
    let Some(member) = root_member(member_name) else {
        bail!(
            "srpgstudio host_api: root member \"{member_name}\" is not in ROOT_MEMBERS \
             (declared surface {DENOMINATOR})"
        );
    };
    match member.status {
        Status::Open => bail!(
            "srpgstudio host_api: root member \"{member_name}\" is Open ({}); its contract \
             is not established, so the call fails instead of answering a guessed value",
            member.satd
        ),
        Status::OriginalNoop => return Ok(Variant::Undefined),
        Status::Handled => {}
    }
    if !member.args.contains(&args.len()) {
        bail!(
            "srpgstudio host_api: root member \"{member_name}\" takes {:?} argument(s), \
             got {}",
            member.args,
            args.len()
        );
    }
    let answered = answer(member, args)?;
    let class = answered.class();
    if member.result != ResultClass::Unknown && class != member.result {
        bail!(
            "srpgstudio host_api: root member \"{member_name}\" declares {} but the \
             adapter answered {}",
            member.result.label(),
            class.label()
        );
    }
    Ok(answered)
}

/// Call one `ScriptCall_*` hook under its declared argument shape.
///
/// The declared count is the engine→script ABI shape; the value is the script's
/// own, so it is not constrained here — a plugin may replace the body and return
/// something else. An [`Status::OriginalNoop`] row is still invoked, because the
/// global can have been replaced since the retail default was read. Fails by
/// name for a hook that is not listed, is [`Status::Open`], or is called with the
/// wrong number of arguments.
pub fn call_hook(
    hook_name: &str,
    args: &[Variant],
    invoke: &mut HookInvoke<'_>,
) -> Result<Variant> {
    let Some(hook) = hook(hook_name) else {
        bail!("srpgstudio host_api: hook \"ScriptCall_{hook_name}\" is not in HOOKS");
    };
    if hook.status == Status::Open {
        bail!(
            "srpgstudio host_api: hook \"ScriptCall_{hook_name}\" is Open ({}); its \
             argument shape is not established, so the call fails instead of passing \
             a guessed argument list",
            hook.satd
        );
    }
    if args.len() != hook.args.len() {
        bail!(
            "srpgstudio host_api: hook \"ScriptCall_{hook_name}\" takes {:?}, got {} \
             argument(s)",
            hook.args,
            args.len()
        );
    }
    invoke(hook, args)
}
