//! The `AOIEV8` instruction machine: every opcode the retail scripts use, with
//! the native handler body as its evidence.
//!
//! Evidence columns below are `Dragon.exe` addresses. The dispatcher is
//! `op - 1 <= 0xE2` against the byte map at `0x405476` and the 65-entry handler
//! table at `0x405372`; the value dispatcher is `0x40562d` with its own map at
//! `0x405c57` and table at `0x405c3b`. Operand *layout* is the census layout in
//! [`crate::census`], which segments all 352 retail code sections exactly.
//!
//! | opcode | handler | native effect |
//! | --- | --- | --- |
//! | `0x01` | `0x4031c1` | advance only |
//! | `0x02` `0x0b` | `0x4031c6` `0x403686` | read u32, jump (`0x406c34`) |
//! | `0x03` / `0x04` | `0x40321b` / `0x4032a2` | push `pc + 4` + jump / pop and jump |
//! | `0x05` | `0x403320` | `[ebp-0x18] = 0` (accumulator reset), advance |
//! | `0x06` | `0x40332c` | `[ebp-0x34] = -1` (wait flag reset), advance |
//! | `0x07` | `0x403338` | one value → `0x422def` → `_CTaskWait@16(value,0x1403,0x2000,2)`; a per-tick predicate, not a clock deadline |
//! | `0x0a` | `0x403370` | conditional branch: flag equality or `0x10`-form comparison |
//! | `0x20` | `0x4036ea` | `*op1 = *op2` |
//! | `0x21`..`0x25` | `0x403762`..`0x403a27` | `+ - * / %`, `dest = *p2 op *p3` else `dest op= *p2` |
//! | `0x26` `0x27` | `0x403ad9` `0x403b02` | flag byte `= 0xff` / `= 0` |
//! | `0x28` | `0x403b2b` | `*op1 = _AoiRandom(*op2, *op3)` |
//! | `0x30`..`0x33` | `0x403cf5`..`0x403ee7` | message buffer: `0x30` `<u>`+line+`</u>`, `0x32` speaker+voice, `0x33` restore address + v2/v3 (bound 10), `0x31` allocates the `MessageWnd` at `code_base+cursor-1` |
//! | `0x38` | `0x4040dc` | `0x402334(src, name, entry, 0)`: open a script |
//! | `0x39` | `0x4041e8` | reopen the calling script (`0x401f90` → `0x402334`) |
//! | `0x40` `0x41` `0x42` | `0x40428f` `0x4042be` `0x4042c9` | BGM play / stop / `se%03d.wav` |
//! | `0x4a` | `0x40422c` → `0x405589` | clone a 24-byte record into script slot `op1` (bound 30) |
//! | `0x50` `0x51` | `0x404340` `0x4043c5` → `0x402c9f` | territory create/change (operand meaning open) |
//! | `0x52` `0x53` | `0x404415` `0x40454e` → `0x405fec` | `0x52`: `_AgsSpriteCreatFile@16` + `_AgsSpritePossSet@12`; `0x53`: the same thunk with a 0 name, so slot + `_AgsTerritoryChangeEffect` only |
//! | `0x60`..`0x66` | `0x404852`..`0x404c32` | text/asset calls into `0x407264`, `0x42354e`, `0x4237c8`, `0x4074b2`, `0x407a25`, `0x407a3f` |
//! | `0x70` `0x71` `0x77` | `0x404c9d` `0x404d8a` `0x404f1e` | ground record table (`0x4187c8`/`0x4188d2`/`0x41894f`) in the session work block |
//! | `0x72`..`0x76` | `0x404de8`..`0x404eef` | menu/UI calls into `0x41d630`..`0x41ed84` (open) |
//! | `0x80` `0x81` | `0x405090` `0x40509a` | `0x423809` table clear / `0x423a1c` 100-byte status message at `ground+0x3f588` |
//! | `0xe0` | `0x40513b` | `_AgsTaskFreeChildAll@4(0)` |
//! | `0xe1` | `0x40514f` | `_CTaskMoviePlay@16(name, 0x1002, 0, 0)`: the movie task ends instantly and the name lands in [`Machine::degraded`] — the frames are Indeo 5 and no shared decoder exists (SATD #1) |
//! | `0xe2` `0xe3` | `0x405198` `0x4051f5` | `0x413440(value, name)` / `0x4051f5` value form |
//!
//! Operand tags are the value dispatcher at `0x40562d`:
//!
//! * `0x01` — absent: the instruction substitutes its default (`0x405be3`);
//! * `0x04` — u16 index into the script string heap (`0x405b6b`);
//! * `0x10` — u32 immediate (`0x405b1e`);
//! * `0x20`/`0x22` — counter slot, a dword array (`0x40596c`);
//! * `0x80`/`0x82` — flag slot, a byte array (`0x40570c`);
//! * `0x40` — selector byte; it denotes the byte itself, so it is a flag with a
//!   *constant* value (`0x405901`, which returns `code_base + cursor`).
//!
//! The high bits of the `0x20`/`0x80` operand select three separate storage
//! areas (`0x8000`, `0x4000`, plain); counters and flags never share one.
//!
//! Three statuses keep the inventory honest:
//!
//! * **handled** — the native effect is established and dispatched;
//! * **recorded** — the operand layout is established (census, 352/352) and the
//!   instruction advances, but the effect is not mapped: it lands in
//!   [`Machine::unmapped`] with its handler address, never silently skipped;
//! * **open** — a capability gap with no host mapping; it fails by name.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context, Result, bail, ensure};
use crysirror_core::service::{HostServices, InputFrame};
use crysirror_core::state::{ClientId, Command};
use crysirror_core::vm::VmYield;

use crate::archive::{Mount, Script};
use crate::native::{
    CHOICE_LIMIT, Choice, MessageTask, OfficeHit, OfficeKey, OfficePhase, OfficeTask, SYSTEM_EXITS,
    SaveMode, SaveTask, SaveTick, SystemExit, SystemMode, SystemTick, SystemWndTask, Territory,
    TitlePhase, TitleTask, TitleTick,
};
use crate::syscalls::{self, DrawCall};
use crate::ui::{Ground, MenuAction, PANEL_SLOTS, RECORD_SLOTS};

/// `_CTaskWait@16(v,0x1403,0x2000,2)`: the trigger mask (`_AgsKeyTrg`, `+0x28`).
pub const WAIT_TRG_MASK: u64 = 0x1403;
/// The hold-count mask (`_AgsKeyCnt`, `+0x2c`).
pub const WAIT_CNT_MASK: u64 = 0x2000;
/// The extended-trigger mask (`_AgsKeyTrgEx`, `+0x34`).
pub const WAIT_TRGEX_MASK: u64 = 2;

/// The AGS.dll input block (`[0x1002ad4c]+0x13c`) as the host pumps it.
///
/// `+0x18`/`+0x1c` hold the pointer, `+0x28`/`+0x2c`/`+0x34` the three key
/// readings, and `+0x14` is the gate lock: **every read checks it first and
/// returns 0 (keys) or -1 (pointer) while it is set**, which is what "the
/// whole block is swallowed" means for the title menu and the wait predicate.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct InputState {
    trg: u64,
    cnt: u64,
    trgex: u64,
    mouse_x: i32,
    mouse_y: i32,
    lock: bool,
}

impl InputState {
    /// Per-frame pump (`_AgsKeyRun`): the host frame's key word lands in the
    /// block through [`ags_button_bits`].
    ///
    /// `_AgsKeyTrgEx` (`+0x34`) has no `InputFrame` channel, so the third
    /// reading stays 0; the wait predicate's third mask (`2`) therefore never
    /// fires from a host frame (recorded in `docs/native-api/aoi.md`).
    pub fn pump(&mut self, frame: InputFrame) {
        self.trg = ags_button_bits(frame.buttons_pressed);
        self.cnt = ags_button_bits(frame.buttons_down);
        self.trgex = 0;
        self.mouse_x = frame.pointer_x;
        self.mouse_y = frame.pointer_y;
    }

    pub fn lock(&self) -> bool {
        self.lock
    }

    /// Set the `+0x14` gate lock. The native writer is not located (design
    /// gate §7); this is the explicit lever the read side is tested through.
    pub fn set_lock(&mut self, locked: bool) {
        self.lock = locked;
    }

    /// `_AgsKeyTrg` (`+0x28`), gate-locked to 0.
    pub fn trg(&self) -> u64 {
        if self.lock { 0 } else { self.trg }
    }

    /// `_AgsKeyCnt` (`+0x2c`), gate-locked to 0.
    pub fn cnt(&self) -> u64 {
        if self.lock { 0 } else { self.cnt }
    }

    /// `_AgsKeyTrgEx` (`+0x34`), gate-locked to 0.
    pub fn trgex(&self) -> u64 {
        if self.lock { 0 } else { self.trgex }
    }

    /// `_AgsKeyMouseX/Y` (`+0x18`/`+0x1c`), gate-locked to -1.
    pub fn mouse(&self) -> (i32, i32) {
        if self.lock {
            (-1, -1)
        } else {
            (self.mouse_x, self.mouse_y)
        }
    }
}

/// One installed `_CTaskWait@16`: the frame budget and the three masks.
///
/// The predicate (`0x10004483`) reads `counter < v || v < 0`; while active, a
/// `(Trg&m1)||(Cnt&m2)||(TrgEx&m3)` hit wakes the task, otherwise `counter`
/// grows. `v >= 0` with the budget spent completes. The unit is one host tick,
/// not milliseconds: the predicate increments a counter (03.11 design decision).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Wait {
    /// `v`: frame budget; a negative value waits without a budget.
    pub frames: i32,
    /// `(m1, m2, m3)`: the three key masks.
    pub masks: [u64; 3],
    /// Ticks elapsed since the wait was installed.
    pub counter: i32,
}

impl Wait {
    /// The predicate `_CTaskWait` runs once per tick: `true` wakes the task.
    pub fn tick(&mut self, input: &InputState) -> bool {
        if self.counter >= self.frames && self.frames >= 0 {
            return true;
        }
        if input.trg() & self.masks[0] != 0
            || input.cnt() & self.masks[1] != 0
            || input.trgex() & self.masks[2] != 0
        {
            return true;
        }
        self.counter = self.counter.saturating_add(1);
        false
    }
}

/// Where a counter or flag lives. The native tags carry two bank bits and the
/// value dispatcher selects three separate arrays with them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Area {
    /// Plain slot (no bank bits).
    Plain,
    /// Bank bit `0x4000`: the 100-byte flag array at `ctx + 0x8c`.
    Bank4,
    /// Bank bit `0x8000`: the named array (`ctx + 0x18` flags, `ctx + 0` counters).
    Bank8,
}

impl Area {
    fn from_bits(raw: u16) -> (Self, u32) {
        let index = u32::from(raw & 0x3fff);
        match raw & 0xc000 {
            0x8000 => (Self::Bank8, index),
            0x4000 => (Self::Bank4, index),
            _ => (Self::Plain, index),
        }
    }

    fn code(self) -> u8 {
        match self {
            Self::Plain => 0,
            Self::Bank4 => 4,
            Self::Bank8 => 8,
        }
    }

    fn from_code(code: u8) -> Result<Self> {
        match code {
            0 => Ok(Self::Plain),
            4 => Ok(Self::Bank4),
            8 => Ok(Self::Bank8),
            other => bail!("snapshot holds bank code {other}"),
        }
    }
}

/// One numeric operand: a counter slot or a scratch immediate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Number {
    slot: Option<(Area, u32)>,
    value: i32,
}

impl Number {
    fn get(self) -> i32 {
        self.value
    }

    fn slot(self) -> Option<(Area, u32)> {
        self.slot
    }
}

/// One flag operand: a flag slot or the constant byte inside the code stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flag {
    Slot(Area, u32),
    /// `0x40` selector: the native points at `code_base + cursor`, so the
    /// operand denotes the literal byte and a write would change the code.
    Literal(usize),
}

/// One resolved operand.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operand {
    Number(Number),
    Flag(Flag),
    Text(u32),
    Absent,
}

impl Operand {
    /// Stable description used by recorded calls and tests.
    pub fn describe(self) -> String {
        match self {
            Self::Number(number) => match number.slot() {
                Some((area, index)) => format!("Counter({area:?},{index})"),
                None => format!("Immediate({})", number.get()),
            },
            Self::Flag(Flag::Slot(area, index)) => format!("Flag({area:?},{index})"),
            Self::Flag(Flag::Literal(at)) => format!("Selector({at:#x})"),
            Self::Text(index) => format!("Text({index})"),
            Self::Absent => "Absent".to_string(),
        }
    }

    fn number(self, what: &str, opcode: u8, unit: u32, pc: usize) -> Result<Number> {
        match self {
            Self::Number(number) => Ok(number),
            other => bail!(
                "opcode {opcode:#04x} at unit {unit} (pc {pc:#06x}) uses {} where {what} needs a \
                 number",
                other.describe()
            ),
        }
    }

    fn text(self, what: &str, opcode: u8, unit: u32, pc: usize) -> Result<u32> {
        match self {
            Self::Text(index) => Ok(index),
            other => bail!(
                "opcode {opcode:#04x} at unit {unit} (pc {pc:#06x}) uses {} where {what} needs a \
                 string reference",
                other.describe()
            ),
        }
    }

    fn flag(self, what: &str, opcode: u8, unit: u32, pc: usize) -> Result<Flag> {
        match self {
            Self::Flag(flag) => Ok(flag),
            other => bail!(
                "opcode {opcode:#04x} at unit {unit} (pc {pc:#06x}) uses {} where {what} needs a \
                 flag",
                other.describe()
            ),
        }
    }
}

/// An instruction whose advance is established but whose effect is not.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unmapped {
    pub pc: usize,
    pub opcode: u8,
    pub unit: u32,
    /// Native handler the opcode dispatches to.
    pub handler: u32,
    pub detail: String,
}

/// One script frame: `0x402334` allocates a task per opened script.
#[derive(Clone)]
struct Frame {
    script: Script,
    pc: usize,
    unit: u32,
}

/// A loaded script and its mutable interpreter state.
pub struct Machine {
    frames: Vec<Frame>,
    counters: BTreeMap<(Area, u32), i32>,
    flags: BTreeMap<(Area, u32), u8>,
    /// Writes to `0x40` literals would patch the code stream; the overlay keeps
    /// the loaded code immutable without inventing a different effect.
    literals: BTreeMap<usize, u8>,
    /// Script table slots written by `0x4a` (native bound 30).
    slots: BTreeMap<u32, String>,
    /// Sprite names loaded by the `0x30`..`0x33` family.
    loaded: Vec<String>,
    /// Completed draws, in order.
    draws: Vec<DrawCall>,
    /// Instructions recorded with a known advance and an unmapped effect.
    unmapped: Vec<Unmapped>,
    /// Opcodes already warned about, so an open instruction is named once in
    /// the log instead of once per execution.
    reported: BTreeSet<u8>,
    /// Movies `0xe1` asked for and ended instantly: their frames are Indeo 5
    /// with no shared decoder (SATD #1), so the task completes at once, the
    /// script continues and each name is warned about once.
    ///
    /// Diagnostic state, not script state: deliberately outside the `AOIVMS11`
    /// snapshot so the save format does not grow for a per-process log record.
    degraded: BTreeSet<String>,
    /// Instructions executed across every frame, for evidence prints.
    executed: u64,
    /// Scripts `0x38` opened, in order.
    opened: Vec<String>,
    /// Nested script calls (`0x03` uses the same stack for code targets).
    stack: Vec<usize>,
    halted: bool,
    /// AGS.dll input block, pumped once per `step`.
    input: InputState,
    /// The `_CTaskWait` the current `0x07` installed, re-evaluated per tick.
    wait: Option<Wait>,
    /// The native `Title` task once the boot script hands over.
    title: Option<TitleTask>,
    /// The native `Office` task once `GameStart` hands the session over.
    office: Option<OfficeTask>,
    /// The message text buffer (`_AoiStringInit`): `0x30`/`0x33` append
    /// `<u>`+line+`</u>` segments and `0x31` hands them to the window.
    message_text: String,
    /// The same lines without the `<u>` wrappers, for the shared text service.
    message_lines: Vec<String>,
    /// `0x32`: the speaker string (buffer A) and the voice reference.
    speaker: Option<String>,
    voice: Option<String>,
    /// `interp+0xf0`/`+0x11c`/`+0x144`: the pending `0x33` table (bound 10).
    choices: Vec<Choice>,
    /// The `MessageWnd` task `0x31` allocated.
    message: Option<MessageTask>,
    /// The `LogWnd` task `0x401217` a `mes_a05` hit allocated.
    log_window: Option<crate::native::LogWnd>,
    /// Scene id of the `0x81` status node, re-published under one id.
    status_visual: Option<u32>,
    /// The ground work block: the record table and the scalars `GameStart`
    /// frame 1 resets (the `Title` task borrows it while it runs).
    ground: Ground,
    /// `true` once the `Title` assembly (`0x409f11`) ran in this session.
    ///
    /// The adapter's direct-replay guard ([`Machine::menu`]) keys on it: the
    /// native startup chains the `Title` task before any script runs, so a
    /// replay that reaches `0x70`/`0x71`/`0x77` before this flag has no title
    /// session behind it. The fact survives the title task itself (it is
    /// freed on `GameStart`), because in-game scripts such as `pro01`/`pro03`
    /// reach `0x70` after the title handed over.
    menu_ready: bool,
    /// Scene id the next `PutVisual` takes; the title and office tasks reuse
    /// the same counter so a scene id is never published twice.
    next_visual: u32,
}

/// Operand layout of one opcode.
///
/// This is [`crate::census`]'s table, which every one of the 352 retail code
/// sections reproduces exactly, so the decoder and the census cannot drift
/// apart. `None` is a raw u32, `Some(true)` a tagged value.
const NO_OPERANDS: &[bool] = &[];
const ONE_U32: &[bool] = &[false];
const ONE_VALUE: &[bool] = &[true];
const TWO_VALUES: &[bool] = &[true, true];
const THREE_VALUES: &[bool] = &[true, true, true];
const FOUR_VALUES: &[bool] = &[true, true, true, true];
const FIVE_VALUES: &[bool] = &[true, true, true, true, true];
const U32_THREE_VALUES: &[bool] = &[false, true, true, true];

fn layout(opcode: u8) -> Option<&'static [bool]> {
    let layout: &'static [bool] = match opcode {
        0x01 | 0x04 | 0x05 | 0x06 | 0x0c | 0x31 | 0x39 | 0x41 | 0x51 | 0x55 | 0x59 | 0x72
        | 0x80 | 0xe0 => NO_OPERANDS,
        0x02 | 0x03 | 0x0b => ONE_U32,
        0x07 | 0x26 | 0x27 | 0x2b | 0x30 | 0x35 | 0x40 | 0x42 | 0x61 | 0x65 | 0x73 | 0x75
        | 0x76 | 0x81 | 0xe1 | 0xe3 => ONE_VALUE,
        0x20 | 0x2a | 0x32 | 0x34 | 0x38 | 0x4a | 0x50 | 0x53 | 0x66 | 0x71 | 0x74 | 0xe2 => {
            TWO_VALUES
        }
        0x33 => U32_THREE_VALUES,
        0x21 | 0x22 | 0x23 | 0x24 | 0x25 | 0x28 | 0x29 | 0x5a | 0x62 | 0x63 | 0x78 => THREE_VALUES,
        0x52 | 0x70 | 0x77 => FOUR_VALUES,
        0x58 | 0x60 => FIVE_VALUES,
        0x64 => &[true, true, true, true, true, true],
        _ => return None,
    };
    Some(layout)
}

/// Native handler address per opcode, used to anchor recorded calls.
///
/// `0x405372 + 4 * map[opcode - 1]` with the byte map at `0x405476`; `0` means
/// the map marks the opcode undefined. Only the profile's used set plus the two
/// neighbouring forms the layout table also names are listed.
fn handler(opcode: u8) -> u32 {
    match opcode {
        0x01 => 0x4031c1,
        0x02 => 0x4031c6,
        0x03 => 0x40321b,
        0x04 => 0x4032a2,
        0x05 => 0x403320,
        0x06 => 0x40332c,
        0x07 => 0x403338,
        0x0a => 0x403370,
        0x0b => 0x403686,
        0x20 => 0x4036ea,
        0x21 => 0x403762,
        0x22 => 0x403812,
        0x23 => 0x4038c3,
        0x24 => 0x403975,
        0x25 => 0x403a27,
        0x26 => 0x403ad9,
        0x27 => 0x403b02,
        0x28 => 0x403b2b,
        0x30 => 0x403d7c,
        0x31 => 0x403dea,
        0x32 => 0x403cf5,
        0x33 => 0x403ee7,
        0x35 => 0x403e7e,
        0x38 => 0x4040dc,
        0x39 => 0x4041e8,
        0x40 => 0x40428f,
        0x41 => 0x4042be,
        0x42 => 0x4042c9,
        0x4a => 0x40422c,
        0x50 => 0x404340,
        0x51 => 0x4043c5,
        0x52 => 0x404415,
        0x53 => 0x40454e,
        0x55 => 0x404608,
        0x60 => 0x404852,
        0x61 => 0x404959,
        0x62 => 0x404994,
        0x66 => 0x404c32,
        0x70 => 0x404c9d,
        0x72 => 0x404de8,
        0x73 => 0x404df9,
        0x74 => 0x404e3b,
        0x75 => 0x404ead,
        0x76 => 0x404eef,
        0x77 => 0x404f1e,
        0x80 => 0x405090,
        0x81 => 0x40509a,
        0xe0 => 0x40513b,
        0xe1 => 0x40514f,
        0xe2 => 0x405198,
        0xe3 => 0x4051f5,
        _ => 0,
    }
}

/// True when this crate has read the native handler address for `opcode`.
///
/// It is the inventory question the syscall table needs ("is this opcode real
/// in this profile?"), not a promise that the opcode was reached by the retail
/// scripts: `handler` lists every address that was read out of `0x405372`.
pub fn is_defined(opcode: u8) -> bool {
    handler(opcode) != 0
}

impl Machine {
    /// Wrap a parsed script at pc 0, as `0x402905` does.
    pub fn load(script: Script) -> Result<Self> {
        ensure!(
            !script.code.is_empty(),
            "{}: empty code section",
            script.label
        );
        Ok(Self {
            frames: vec![Frame {
                script,
                pc: 0,
                unit: 0,
            }],
            counters: BTreeMap::new(),
            flags: BTreeMap::new(),
            literals: BTreeMap::new(),
            slots: BTreeMap::new(),
            loaded: Vec::new(),
            draws: Vec::new(),
            unmapped: Vec::new(),
            reported: BTreeSet::new(),
            degraded: BTreeSet::new(),
            executed: 0,
            opened: Vec::new(),
            stack: Vec::new(),
            halted: false,
            input: InputState::default(),
            wait: None,
            title: None,
            office: None,
            message_text: String::new(),
            message_lines: Vec::new(),
            speaker: None,
            voice: None,
            choices: Vec::new(),
            message: None,
            log_window: None,
            status_visual: None,
            ground: Ground::default(),
            menu_ready: false,
            next_visual: 1,
        })
    }

    fn frame(&self) -> &Frame {
        self.frames
            .last()
            .expect("a machine always holds one frame")
    }

    fn frame_mut(&mut self) -> &mut Frame {
        self.frames
            .last_mut()
            .expect("a machine always holds one frame")
    }

    pub fn script(&self) -> &Script {
        &self.frame().script
    }

    pub fn pc(&self) -> usize {
        self.frame().pc
    }

    /// Instructions executed in the current frame.
    pub fn unit(&self) -> u32 {
        self.frame().unit
    }

    /// Open script frames, outermost first.
    pub fn depth(&self) -> usize {
        self.frames.len()
    }

    /// True when no script task owns the session.
    ///
    /// That is the outermost script frame running off its code section, or a
    /// boot selection parked by [`Machine::park_game_start`] because the
    /// native startup chains the `Title` task before any script runs. A
    /// native script task ending is not the session ending: before the title
    /// the adapter chains the `Title` task, and after the title menu the
    /// `Office` task keeps the session (03.12 removed the "halt means
    /// finished" exit).
    pub fn halted(&self) -> bool {
        self.halted
    }

    /// Park a boot selection that names the native `GameStart` script.
    ///
    /// The native startup task chain (`0x9d32` -> `0x409d47` ->
    /// `0x409d51`) allocates the `Title` task without opening a script;
    /// `0x422d72` opens `pro.box/pro00.txt` only when the title menu
    /// dispatches `GameStart` (`0x40a1d9` push `-1`). Parking marks the frame
    /// ended before its first instruction, so the adapter's first `step`
    /// hands the session to the title and the `GameStart` dispatch runs the
    /// script through [`Machine::begin_new_game`].
    pub fn park_game_start(&mut self) {
        self.halted = true;
    }

    /// Instructions executed across every frame.
    pub fn executed(&self) -> u64 {
        self.executed
    }

    /// Scripts `0x38` opened, in call order.
    pub fn opened(&self) -> &[String] {
        &self.opened
    }

    pub fn draws(&self) -> &[DrawCall] {
        &self.draws
    }

    pub fn unmapped(&self) -> &[Unmapped] {
        &self.unmapped
    }

    /// Opcodes that warned as open, one entry per distinct opcode.
    pub fn reported_unhandled(&self) -> &BTreeSet<u8> {
        &self.reported
    }

    /// Movie names `0xe1` degraded to an instant end, sorted and distinct.
    ///
    /// The gap survives in diagnostics instead of ending the run: a missing
    /// decorative resource degrades to its completed form.
    pub fn degraded(&self) -> &BTreeSet<String> {
        &self.degraded
    }

    pub fn loaded(&self) -> &[String] {
        &self.loaded
    }

    pub fn slots(&self) -> &BTreeMap<u32, String> {
        &self.slots
    }

    pub fn counters(&self) -> &BTreeMap<(Area, u32), i32> {
        &self.counters
    }

    pub fn flags(&self) -> &BTreeMap<(Area, u32), u8> {
        &self.flags
    }

    /// The pumped AGS.dll input block.
    pub fn input(&self) -> &InputState {
        &self.input
    }

    /// The input block, for the gate-lock lever (`+0x14`).
    pub fn input_mut(&mut self) -> &mut InputState {
        &mut self.input
    }

    /// The installed `_CTaskWait`, if the script is waiting.
    pub fn wait(&self) -> Option<Wait> {
        self.wait
    }

    /// The native `Title` task, once the boot script handed over.
    pub fn title(&self) -> Option<&TitleTask> {
        self.title.as_ref()
    }

    pub fn has_title(&self) -> bool {
        self.title.is_some()
    }

    /// The native `Office` task, once `GameStart` handed the session over.
    pub fn office(&self) -> Option<&OfficeTask> {
        self.office.as_ref()
    }

    pub(crate) fn office_mut(&mut self) -> Option<&mut OfficeTask> {
        self.office.as_mut()
    }

    /// The `MessageWnd` task while `0x31`'s window is open.
    pub fn message(&self) -> Option<&MessageTask> {
        self.message.as_ref()
    }

    /// The `LogWnd` task while the history window is open (`0x401217`).
    pub fn log_window(&self) -> Option<&crate::native::LogWnd> {
        self.log_window.as_ref()
    }

    /// The ground work block (`ground+0x33a0` record table, `+0x4704c`/
    /// `+0x47298`/`+0x475fc` and the title's `+0x19e`/`+0x1a1`/`+0x58`).
    pub fn ground(&self) -> &Ground {
        &self.ground
    }

    /// `0x409d51`: allocate the `Title` task.
    ///
    /// The native startup task chain reaches it without running a script, and
    /// the boot replay reaches it when its script halts; either way no script
    /// task owns the session. Its first frame is the scroll segment's paint,
    /// so the caller yields `WaitForInput` afterwards; each further
    /// `title_step` is one frame of the four-segment chain.
    pub fn begin_title(
        &mut self,
        host: &mut dyn HostServices,
        mount: &Mount,
        client: ClientId,
    ) -> Result<()> {
        ensure!(
            self.halted,
            "the title task starts only when no script task owns the session"
        );
        ensure!(self.title.is_none(), "the title task already started");
        let task = TitleTask::start(mount, host, client, self.next_visual)?;
        self.next_visual += 1;
        self.title = Some(task);
        Ok(())
    }

    /// One frame of the `Title` chain (the caller only reaches this halted).
    ///
    /// The frame is pumped into the same input block `Machine::step` uses, so
    /// the halted session consumes pointer/keys exactly as the engine does.
    pub fn title_step(
        &mut self,
        host: &mut dyn HostServices,
        input: InputFrame,
        mount: &Mount,
        client: ClientId,
    ) -> Result<TitleTick> {
        self.input.pump(input);
        let block = self.input;
        // `0x421b10(0)`: the load window the poll's `+0x08` entry opened owns
        // the frame while open, exactly like the Office `GameSave` window.
        let ticket = match self.title.as_mut().and_then(TitleTask::save_mut) {
            Some(save) => Some(save.tick(host, client, mount, &mut self.ground, &block)?),
            None => None,
        };
        if let Some(ticket) = ticket {
            return self.title_save_ticket(ticket, host, mount, client);
        }
        let title = self.title.as_mut().context("no title task is running")?;
        let tick = title.tick(
            &block,
            host,
            mount,
            client,
            &mut self.next_visual,
            &mut self.ground,
        )?;
        if self
            .title
            .as_ref()
            .is_some_and(|title| title.panel().assembled())
        {
            self.menu_ready = true;
        }
        Ok(tick)
    }

    /// Apply one title-side `GameSave(0)` outcome (`0x421b10`).
    fn title_save_ticket(
        &mut self,
        ticket: SaveTick,
        host: &mut dyn HostServices,
        mount: &Mount,
        client: ClientId,
    ) -> Result<TitleTick> {
        match ticket {
            SaveTick::Waiting | SaveTick::Saved { .. } => Ok(TitleTick::Waiting),
            SaveTick::Return => {
                if let Some(save) = self.title.as_mut().and_then(TitleTask::take_save) {
                    save.close(host, client)?;
                }
                Ok(TitleTick::Waiting)
            }
            SaveTick::Load { block } => {
                if let Some(save) = self.title.as_mut().and_then(TitleTask::take_save) {
                    save.close(host, client)?;
                }
                self.apply_save_load(block, host, mount, client)?;
                Ok(TitleTick::Waiting)
            }
        }
    }

    /// `0x40a1a9` entry `+0x08` → `0x421b10(0)`: open the title's load
    /// window, the same [`SaveTask`] the Office `ofc_c03` key opens.
    ///
    /// The window reads `ground+0x34` as its page (`0x421f23`) and stages the
    /// live `0x44450` ground block in `work+0x78`; a load confirm hands it to
    /// `0x4228af` ([`Self::apply_save_load`]).
    pub fn open_title_load(
        &mut self,
        host: &mut dyn HostServices,
        mount: &Mount,
        client: ClientId,
    ) -> Result<()> {
        let title = self.title.as_ref().context("no title task is running")?;
        ensure!(
            title.save().is_none(),
            "0x421b10(0): a GameSave window is already open on the title"
        );
        let live = self
            .ground
            .to_block()
            .context("0x421b10: the page -1 snapshot")?;
        let page = self.ground.save_page();
        let task = SaveTask::open(
            host,
            client,
            mount,
            SaveMode::Load,
            page,
            live,
            &mut self.next_visual,
        )?;
        if let Some(title) = self.title.as_mut() {
            title.set_save(task);
        }
        Ok(())
    }

    /// `0x40a1d9`: the poll segment frees the `Title` task it dispatched from.
    ///
    /// `_AgsTaskFree` runs the task's teardown `0x409d74`, which deletes the
    /// territory the task created (see [`crate::native::TitleTask::close`]), so
    /// the title's own layers leave the scene at the hand-over instead of
    /// staying under the `Office` territory.
    pub fn close_title(&mut self, host: &mut dyn HostServices, client: ClientId) -> Result<()> {
        match self.title.take() {
            Some(title) => title.close(host, client),
            None => Ok(()),
        }
    }

    /// `0x422ce0(-1)` frames 1 and 2: the new-game reset and the `pro00`
    /// child script.
    ///
    /// Frame 1 (`0x422d0e`, `arg != 0`) clears `ground+0x33a0` and stores the
    /// three scalars; frame 2 (`0x422d72`) calls `0x402334(work, "pro.box",
    /// 0, 0)`, which starts `pro.box/pro00.txt` as a child task. The `Title`
    /// task the poll dispatched from is freed (`0x40a1d9` `_AgsTaskFree`, by
    /// [`Machine::close_title`] before this frame), so it no longer exists and
    /// the session's ground block passes to the new script task.
    pub fn begin_new_game(&mut self, script: Script) -> Result<()> {
        ensure!(
            !script.code.is_empty(),
            "{}: empty code section",
            script.label
        );
        self.ground.reset_for_new_game();
        self.title = None;
        self.office = None;
        self.wait = None;
        self.message = None;
        self.log_window = None;
        self.message_text.clear();
        self.message_lines.clear();
        self.speaker = None;
        self.voice = None;
        self.choices.clear();
        self.status_visual = None;
        self.stack.clear();
        self.frames = vec![Frame {
            script,
            pc: 0,
            unit: 0,
        }];
        self.halted = false;
        Ok(())
    }

    /// `0x41f175` frame 3: allocate the `Office` task after `GameStart` frame
    /// 3 and free `GameStart` itself (there is no `GameStart` object left in
    /// this adapter; [`AoiVm::dispatch`] is it).
    pub fn begin_office(
        &mut self,
        host: &mut dyn HostServices,
        mount: &Mount,
        client: ClientId,
    ) -> Result<()> {
        ensure!(self.office.is_none(), "the office task already started");
        let task = OfficeTask::start(host, client, mount, &self.ground, &mut self.next_visual)?;
        self.office = Some(task);
        Ok(())
    }

    /// `0x41f74d`: the second Office frame.
    ///
    /// It clamps the economy fields (not modelled), then calls
    /// `0x402334(work, 0xffff0000, 0, 0)`: the numeric name resolves through
    /// `0x402472` to `gw+0x3204 + id*0x18`, so `pro00`'s `0x4a 0
    /// "ev0000.box"` makes this frame open `ev0000.box/ev0000.txt`. The frame
    /// tail `0x41f8ba` then clears `ground+0x47602` and enters the poll
    /// chain. The HUD and poll segments behind it stay open (design gate §7).
    pub fn office_second(&mut self, mount: &Mount) -> Result<bool> {
        ensure!(self.office.is_some(), "no office task is running");
        let opened = self.open_numeric_script(0xffff_0000, 0, mount)?;
        if let Some(office) = self.office.as_mut() {
            office.enter_waiting(opened);
            // `0x41f8ba`: the second frame's tail, not the poll's first frame.
            office.tail(&mut self.ground);
        }
        Ok(opened)
    }

    /// One frame of the Office poll chain (`0x41fbf9` / `0x41fc80`) and the
    /// windows its keys open.
    ///
    /// The native `_AgsKeyRun` pumps the input block once per engine frame and
    /// every reader (the script wait predicate, the bar poll, an open window)
    /// reads the same block; `input` is therefore optional: a caller that
    /// already stepped the script machine on this frame passes `None` and the
    /// poll re-reads the pumped block.
    pub fn office_step(
        &mut self,
        host: &mut dyn HostServices,
        input: Option<InputFrame>,
        mount: &Mount,
        client: ClientId,
    ) -> Result<VmYield> {
        ensure!(self.office.is_some(), "no office task is running");
        if let Some(frame) = input {
            self.input.pump(frame);
        }
        let block = self.input;
        // A `GameSave` window owns the frame while open (`0x421b10`).
        let ticket = match self.office.as_mut() {
            Some(office) => match office.save_mut() {
                Some(save) => Some(save.tick(host, client, mount, &mut self.ground, &block)?),
                None => None,
            },
            None => None,
        };
        if let Some(ticket) = ticket {
            return self.save_ticket(ticket, host, mount, client);
        }
        // A `SystemWnd` window owns the frame while open (`0x424013`).
        let system_tick = self
            .office
            .as_ref()
            .and_then(OfficeTask::system)
            .map_or(SystemTick::Waiting, |system| system.tick(&block));
        match system_tick {
            SystemTick::Waiting => {}
            SystemTick::Close => {
                if let Some(system) = self.office.as_mut().and_then(OfficeTask::take_system) {
                    system.close(host, client)?;
                }
                return Ok(VmYield::WaitForInput);
            }
            // `0x425032`: the confirmed return-to-title question runs
            // `_AgsTaskFreeChildAll(0)`; the session re-enters the title.
            SystemTick::ReturnTitle => {
                if let Some(system) = self.office.as_mut().and_then(OfficeTask::take_system) {
                    system.close(host, client)?;
                }
                return self.return_to_title(host, mount, client);
            }
            // `0x425006`: the confirmed end-game question runs
            // `_AgsexSystemEnd`; the session ends.
            SystemTick::EndGame => {
                if let Some(system) = self.office.as_mut().and_then(OfficeTask::take_system) {
                    system.close(host, client)?;
                }
                return Ok(VmYield::Halted);
            }
        }
        if self.office.as_ref().and_then(OfficeTask::system).is_some() {
            return Ok(VmYield::WaitForInput);
        }
        // `0x41fc80`: the hit entry over the c keys and the visible b rows.
        let hit = match self.office.as_ref() {
            Some(office) => office.poll(&self.ground, &block),
            None => None,
        };
        match hit {
            None => Ok(VmYield::WaitForInput),
            Some(OfficeHit::Bar(index)) => {
                // The hit records `work+0x1e4` and chains the expand segment;
                // the `_DTaskSpriteDirectionB` curve is not decoded.
                log::warn!(
                    "aoi office: bar row {index} chains the expand segment 0x41fe50; the slide \
                     curve is not decoded and the hit stays recorded"
                );
                Ok(VmYield::WaitForInput)
            }
            Some(OfficeHit::Key(OfficeKey::SystemWnd)) => {
                let task = SystemWndTask::open(
                    host,
                    client,
                    mount,
                    SystemMode::Office,
                    &mut self.next_visual,
                )?;
                if let Some(office) = self.office.as_mut() {
                    office.set_system(task);
                }
                Ok(VmYield::WaitForInput)
            }
            Some(OfficeHit::Key(key)) => {
                let mode = match key {
                    OfficeKey::Save => SaveMode::Save,
                    OfficeKey::Load => SaveMode::Load,
                    OfficeKey::SystemWnd => {
                        unreachable!("the SystemWnd key is handled above")
                    }
                };
                let live = self
                    .ground
                    .to_block()
                    .context("0x421b10: the page -1 snapshot")?;
                let page = self.ground.save_page();
                let task = SaveTask::open(
                    host,
                    client,
                    mount,
                    mode,
                    page,
                    live,
                    &mut self.next_visual,
                )?;
                if let Some(office) = self.office.as_mut() {
                    office.set_save(task);
                }
                Ok(VmYield::WaitForInput)
            }
        }
    }

    /// Apply one `GameSave` window outcome.
    fn save_ticket(
        &mut self,
        ticket: SaveTick,
        host: &mut dyn HostServices,
        mount: &Mount,
        client: ClientId,
    ) -> Result<VmYield> {
        match ticket {
            SaveTick::Waiting | SaveTick::Saved { .. } => Ok(VmYield::WaitForInput),
            SaveTick::Return => {
                if let Some(save) = self.office.as_mut().and_then(OfficeTask::take_save) {
                    save.close(host, client)?;
                }
                Ok(VmYield::WaitForInput)
            }
            SaveTick::Load { block } => {
                if let Some(save) = self.office.as_mut().and_then(OfficeTask::take_save) {
                    save.close(host, client)?;
                }
                self.apply_save_load(block, host, mount, client)?;
                Ok(VmYield::WaitForInput)
            }
        }
    }

    /// `0x4228af`: copy the staged `0x44450` block back into `ground+0x33a0`,
    /// free the script and window tasks (`_AgsTaskFreeChildAll(0)`), then run
    /// `GameStart(0)` whose frame 1 stores `+0x475fc`/`+0x47602` and whose
    /// frame 3 allocates a fresh `Office`.
    ///
    /// Both `0x421b10` load windows reach this path: the Office `ofc_c03` key
    /// and the title poll's `+0x08` entry. A load confirm replaces the title
    /// task exactly as it replaces the Office task — the native `0x4228af`
    /// frees the whole child tree before the new game start.
    fn apply_save_load(
        &mut self,
        block: Vec<u8>,
        host: &mut dyn HostServices,
        mount: &Mount,
        client: ClientId,
    ) -> Result<()> {
        // `0x4228af`'s `_AgsTaskFreeChildAll(0)` frees the task the window was
        // opened from; a title-opened window therefore takes the title's own
        // layers with it (teardown `0x409d74`).
        self.close_title(host, client)?;
        self.office = None;
        self.stack.clear();
        self.wait = None;
        self.halted = true;
        // `_AgsTaskFreeChildAll(0)` frees the whole child tree before the new
        // game start: an open `MessageWnd`/`LogWnd` leaves the scene with the
        // task that owned it, instead of staying up as a stale window.
        if let Some(message) = self.message.take() {
            message.close(host, client)?;
        }
        if let Some(window) = self.log_window.take() {
            window.close(host, client)?;
        }
        // `ground+0x34` (the save page) sits outside the copied block range,
        // so the live session's page survives the load. The history struct is
        // at `ground+0x3f5ec` (the `0x4010de`/`0x401217` base), inside the
        // `0x44450` image: the block carries it and `from_block` restores the
        // save-time lines, as `0x4228af` does natively.
        let page = self.ground.save_page();
        self.ground = crate::ui::Ground::from_block(&block)
            .context("0x4228af: the staged block is not a 0x44450 ground block")?;
        self.ground.set_save_page(page);
        self.ground.game_start_loaded();
        let task = OfficeTask::start(
            host,
            client,
            mount,
            &self.ground,
            &mut self.next_visual,
        )?;
        self.office = Some(task);
        self.office_second(mount)?;
        Ok(())
    }

    /// Return to the title after the `SystemWnd` `sys_c01` question.
    ///
    /// The native confirm (`0x42501d` `_AgsTaskFreeChildAll(0)`) frees the
    /// game task tree of the SystemWnd frame. The decoded source does not
    /// re-create the `Title` task (`0x409d51` has one caller, the boot
    /// chain), so the re-entry is the adapter's model of the question text
    /// the return-to-title confirmation: drop the Office, the script frames and every
    /// window, keep the ground block (no native clear is decoded) and start
    /// the same four-segment `Title` chain the boot parks.
    pub fn return_to_title(
        &mut self,
        host: &mut dyn HostServices,
        mount: &Mount,
        client: ClientId,
    ) -> Result<VmYield> {
        self.office = None;
        self.stack.clear();
        self.wait = None;
        self.message = None;
        self.log_window = None;
        self.message_text.clear();
        self.message_lines.clear();
        self.speaker = None;
        self.voice = None;
        self.choices.clear();
        self.status_visual = None;
        self.frames.clear();
        self.halted = true;
        self.title = None;
        self.begin_title(host, mount, client)?;
        Ok(VmYield::WaitForInput)
    }

    /// `0x402472`: a `0xffff0000`-form script name resolved through the slot
    /// table `gw+0x3204`, clamped to `0..=29` by `_AoiMathLimit(0x1d, 0, id)`.
    ///
    /// `0x402334` then opens the slot name through `0x4024b7`; a zeroed or
    /// `*`-prefixed slot name does not open (`0x40239a`–`0x4023b1`), which is
    /// a native no-op rather than a fabricated script task.
    pub fn open_numeric_script(&mut self, name: u32, entry: usize, mount: &Mount) -> Result<bool> {
        ensure!(
            name >> 16 == 0xffff,
            "{name:#010x} is not a 0xffff0000-form numeric script name"
        );
        let slot = (name & 0xffff).min(29);
        let Some(container) = self.slots.get(&slot).cloned() else {
            return Ok(false);
        };
        if container.is_empty() || container.starts_with('*') {
            return Ok(false);
        }
        let script = mount.script_at(&container, entry).with_context(|| {
            format!(
                "numeric script name {name:#010x} resolves to slot {slot} `{container}`, \
                 entry {entry}"
            )
        })?;
        let resume = self.frame().pc;
        self.opened.push(script.label.clone());
        self.stack.push(resume);
        self.frames.push(Frame {
            script,
            pc: 0,
            unit: 0,
        });
        self.halted = false;
        Ok(true)
    }

    /// Run up to `budget` instructions or until a wait/halt.
    ///
    /// Draws are prepared through the shared decoder and submitted to `host`
    /// as one `PutVisual` each, so a recording host sees what a real host
    /// would. The host frame is pumped into the AGS.dll input block first and
    /// an installed `_CTaskWait` re-evaluates once per tick: a frame that does
    /// not wake it is consumed and yields `WaitForInput`, exactly the polling
    /// the native task scheduler does while the engine is halted.
    pub fn step(
        &mut self,
        host: &mut dyn HostServices,
        input: InputFrame,
        budget: u32,
        mount: &Mount,
        client: ClientId,
    ) -> Result<VmYield> {
        ensure!(!self.halted, "script already halted");
        self.input.pump(input);
        if self.log_window.is_some() {
            // `0x40191d`/`0x401b19`: the LogWnd owns the frame while it runs.
            let tick = {
                let window = self
                    .log_window
                    .as_mut()
                    .expect("the log window was just checked");
                window.tick(
                    &self.input,
                    input.buttons_pressed,
                    host,
                    client,
                    &mut self.next_visual,
                )?
            };
            match tick {
                crate::native::LogTick::Stay => return Ok(VmYield::WaitForInput),
                crate::native::LogTick::Close => {
                    let window = self.log_window.take().expect("the log window was checked");
                    window.close(host, client)?;
                    // The close frame belongs to the log window; the message
                    // window re-evaluates the next frame's edge triggers.
                    return Ok(VmYield::WaitForInput);
                }
            }
        }
        if self.message.is_some() {
            // `0x407dd0`: while the `MessageWnd` task runs, the script waits.
            // A `mes_a05` (log button) hit opens the `LogWnd` and leaves the
            // window waiting (`0x407fe2`); a row hit sends its index to the
            // parent (`0x4087e5`); confirm/cancel closes with the default
            // index 0 (`0x402ff1` clamps `_AgsTaskCchildMsg`, which returns 0
            // when no message was sent). The chosen option's address becomes
            // the cursor (`0x403006`), i.e. the script continues at
            // `interp+0xf0[i]`.
            let (hit, confirmed, log_click) = {
                let message = self.message.as_ref().expect("the message was just checked");
                (
                    message.hit_option(&self.input),
                    message.confirmed(&self.input),
                    message.log_requested(&self.input),
                )
            };
            if log_click {
                // `0x407fe2` calls `0x401217` on the button-run hit with no
                // history-size precondition; an empty table just pages nothing.
                let lines = self.ground.log().to_vec();
                if lines.is_empty() {
                    log::warn!(
                        "aoi message: the log button opened 0x401217 over an empty \
                         history table"
                    );
                }
                let task = crate::native::LogWnd::open(
                    host,
                    client,
                    lines,
                    &mut self.next_visual,
                )?;
                self.log_window = Some(task);
                return Ok(VmYield::WaitForInput);
            }
            let index = match (hit, confirmed) {
                (Some(index), _) => Some(index),
                (None, true) => Some(0),
                (None, false) => None,
            };
            let Some(index) = index else {
                return Ok(VmYield::WaitForInput);
            };
            let message = self.message.take().expect("the message was just checked");
            let owner = message.owner();
            let choice = message.choice(index).cloned();
            message.close(host, client)?;
            if let Some(choice) = choice {
                // `0x403006` rewrites the cursor of the interpreter that
                // executed the `0x33` — the script task whose `code_base`
                // both addresses are relative to (`0x403df3`). A script the
                // Office second frame opened while the window waited
                // (`0x41f74d`'s numeric slot) sits above that frame; its own
                // cursor is not the target.
                let frame_count = self.frames.len();
                let frame = self.frames.get_mut(owner).with_context(|| {
                    format!(
                        "the MessageWnd's producing script frame {owner} is gone; {frame_count} \
                         frame(s) are open, so the option address {:#x} has no interpreter to \
                         rewrite (0x403006)",
                        choice.address
                    )
                })?;
                frame.pc = choice.address as usize;
                if choice.v2 != 0 {
                    // `0x403051`–`0x40308a` writes `*(interp+0x11c[i]) +=
                    // interp+0x144[i]`; the pointer space behind `v2` is not
                    // decoded and retail never uses it (306/306 0x33 are
                    // absent/absent), so the delta is named, not guessed.
                    log::warn!(
                        "aoi message: option {index} carries v2={} v3={}; the native delta write \
                         (0x403051) targets an undecoded pointer space and is not applied",
                        choice.v2,
                        choice.v3
                    );
                }
            }
        }
        if self.wait.is_some() {
            let woken = self
                .wait
                .as_mut()
                .expect("the wait was just checked")
                .tick(&self.input);
            if !woken {
                return Ok(VmYield::WaitForInput);
            }
            self.wait = None;
        }
        for _ in 0..budget.max(1) {
            let pc = self.frame().pc;
            let code_len = self.frame().script.code.len();
            if pc >= code_len {
                // A script task that runs off its code section ends; the frame
                // `0x38` opened returns to its caller (the native task tree
                // does the same through `_AgsTaskChangeNext`).
                if self.frames.len() > 1 {
                    self.frames.pop();
                    let _ = self.stack.pop();
                    continue;
                }
                self.halted = true;
                return Ok(VmYield::Halted);
            }
            let unit = self.frame().unit;
            let opcode = self.frame().script.code[pc];
            self.frame_mut().pc = pc + 1;
            match opcode {
                0x01 | 0x05 | 0x06 => {}
                0x04 => match self.stack.pop() {
                    Some(target) => self.jump(target)?,
                    None => {
                        self.halted = true;
                        return Ok(VmYield::Halted);
                    }
                },
                0x02 | 0x0b => {
                    let target = self.read_u32()? as usize;
                    self.jump(target)?;
                }
                0x03 => {
                    let target = self.read_u32()? as usize;
                    let resume = self.frame().pc;
                    self.stack.push(resume);
                    self.jump(target)?;
                }
                0x07 => {
                    let value = self.operand(opcode, unit, pc)?;
                    let frames = value.number("the wait", opcode, unit, pc)?.get();
                    // `0x403338` evaluates one value and calls
                    // `_CTaskWait@16(v, 0x1403, 0x2000, 2)`: a tick budget that
                    // the three key masks can cancel. The predicate is
                    // re-evaluated at the top of every later `step`.
                    self.wait = Some(Wait {
                        frames,
                        masks: [WAIT_TRG_MASK, WAIT_CNT_MASK, WAIT_TRGEX_MASK],
                        counter: 0,
                    });
                    self.frame_mut().unit += 1;
                    return Ok(VmYield::WaitForInput);
                }
                0x0a => {
                    let target = self.branch(opcode, unit, pc)?;
                    if let Some(target) = target {
                        self.jump(target)?;
                    }
                }
                0x20 => {
                    let destination = self.operand(opcode, unit, pc)?;
                    let source = self.operand(opcode, unit, pc)?;
                    let value = source.number("the source", opcode, unit, pc)?.get();
                    self.store_number(destination, value);
                }
                0x21 | 0x22 | 0x23 | 0x24 | 0x25 => {
                    let destination = self.operand(opcode, unit, pc)?;
                    let left = self.operand(opcode, unit, pc)?;
                    let right = self.operand(opcode, unit, pc)?;
                    let left = left.number("the left operand", opcode, unit, pc)?.get();
                    let value = match right {
                        Operand::Absent => {
                            let current = destination
                                .number("the destination", opcode, unit, pc)?
                                .get();
                            arithmetic(opcode, current, left, unit, pc)?
                        }
                        other => {
                            let right = other.number("the right operand", opcode, unit, pc)?.get();
                            match opcode {
                                0x21 => left.wrapping_add(right),
                                0x22 => left.wrapping_sub(right),
                                0x23 => left.wrapping_mul(right),
                                0x24 => divide(left, right, unit, pc)?,
                                _ => remainder(left, right, unit, pc)?,
                            }
                        }
                    };
                    self.store_number(destination, value);
                }
                0x26 | 0x27 => {
                    let flag = self.operand(opcode, unit, pc)?;
                    let flag = flag.flag("the flag", opcode, unit, pc)?;
                    self.store_flag(flag, if opcode == 0x26 { 0xff } else { 0 });
                }
                0x28 => {
                    let destination = self.operand(opcode, unit, pc)?;
                    let low = self.operand(opcode, unit, pc)?;
                    let high = self.operand(opcode, unit, pc)?;
                    let low = low.number("the lower bound", opcode, unit, pc)?.get();
                    let high = high.number("the upper bound", opcode, unit, pc)?.get();
                    // `0x403b8e` calls `_AoiRandom@8(low, high)`.
                    let value = pseudo_random(low, high);
                    self.store_number(destination, value);
                }
                0x30 => {
                    // `0x403d7c` -> `0x405d08`: append `<u>` + line + `</u>`
                    // to the lazy text buffer.
                    let index = self.operand(opcode, unit, pc)?;
                    let line = self.text_of(index, "the message line", opcode, unit, pc)?;
                    self.append_message_line(&line);
                }
                0x32 => {
                    // `0x403cf5`: the speaker enters buffer A and the voice
                    // reference lands in the interpreter field.
                    let speaker = self.operand(opcode, unit, pc)?;
                    let speaker = match speaker {
                        Operand::Absent => None,
                        other => Some(self.text_of(other, "the speaker", opcode, unit, pc)?),
                    };
                    let voice = self.operand(opcode, unit, pc)?;
                    let voice = match voice {
                        Operand::Absent => None,
                        other => Some(self.text_of(other, "the voice", opcode, unit, pc)?),
                    };
                    self.speaker = speaker;
                    self.voice = voice;
                }
                0x31 => {
                    // `0x403dea`: `0x407af0` allocates the `MessageWnd` task
                    // with `code_base + cursor - 1` (`0x403df3`) as the
                    // restore address. The script task waits while the
                    // window owns the frame; the next `step` polls the
                    // confirmation masks.
                    ensure!(
                        !self.message_lines.is_empty(),
                        "opcode 0x31 at unit {unit} (pc {pc:#06x}) allocates the MessageWnd task \
                         (0x407af0, init 0x407d14) with no accumulated text; 0x30/0x33 must fill \
                         the buffer first"
                    );
                    ensure!(
                        self.message.is_none(),
                        "opcode 0x31 at unit {unit} (pc {pc:#06x}) allocates a second MessageWnd \
                         while one is open"
                    );
                    let restore = pc as u32;
                    // The window's parent is the script task running right
                    // now: `0x407af0` is `_AgsTaskAllocChild` from this
                    // interpreter, so `restore` and every `0x33` target are
                    // offsets in this frame's code section.
                    let owner = self.frames.len() - 1;
                    // `0x408859`: the builder appends the speaker line and the
                    // 0x30 lines to the ground history when the window opens
                    // (`0x40897c`/`0x408beb`), before any row is published.
                    self.ground
                        .append_message_log(self.speaker.as_deref(), &self.message_lines);
                    let task = MessageTask::open(
                        host,
                        client,
                        mount,
                        restore,
                        owner,
                        std::mem::take(&mut self.message_text),
                        std::mem::take(&mut self.message_lines),
                        self.speaker.take(),
                        self.voice.take(),
                        std::mem::take(&mut self.choices),
                        &mut self.next_visual,
                    )?;
                    self.message = Some(task);
                    self.frame_mut().unit += 1;
                    return Ok(VmYield::WaitForInput);
                }
                0x33 => {
                    // `0x403ee7`: a u32 restore address plus three tagged
                    // values appended to `interp+0xf0`/`+0x11c`/`+0x144`
                    // (bound 10, `0x403ff1`); the option text joins the same
                    // buffer with `<u>` markers.
                    let address = self.read_u32()?;
                    let text = self.operand(opcode, unit, pc)?;
                    let line = self.text_of(text, "the choice text", opcode, unit, pc)?;
                    let v2 =
                        self.optional_number(opcode, unit, pc, "the second choice value", 0)?;
                    let v3 = self.optional_number(opcode, unit, pc, "the third choice value", 1)?;
                    ensure!(
                        self.choices.len() < CHOICE_LIMIT,
                        "opcode 0x33 at unit {unit} (pc {pc:#06x}) appends an 11th choice; the \
                         interp table (interp+0x118) holds {CHOICE_LIMIT} entries (0x403ff1)"
                    );
                    // `0x403f26`–`0x403f56`: the label joins the separate
                    // option buffer (`[ebp-0x10]`, `<u>`+label+`\n`), not the
                    // 0x30 line buffer (`[ebp-0x14]`); the window builds it as
                    // `mes_b02` rows (0x4084cd).
                    self.choices.push(Choice {
                        address,
                        v2,
                        v3,
                        text: line,
                    });
                }
                0x38 => {
                    let entry = self.operand(opcode, unit, pc)?;
                    let name = self.operand(opcode, unit, pc)?;
                    self.call_script(opcode, unit, pc, entry, name, mount)?;
                }
                0x41 => host.submit(client, &[Command::StopAudio { channel: 0 }])?,
                0x42 => {
                    let number = self.operand(opcode, unit, pc)?;
                    let track = match number {
                        Operand::Absent => 0,
                        other => other.number("the sound number", opcode, unit, pc)?.get(),
                    };
                    // `0x4042c9` synthesizes the name from the number; the
                    // mount decides whether an archive carries it.
                    let asset = mount.audio_path(&format!("se{track:03}.wav"))?;
                    host.submit(
                        client,
                        &[Command::PlayAudio {
                            channel: 1,
                            voice: crysirror_core::state::AudioVoice {
                                asset,
                                looping: false,
                                gain_milli: 1000,
                            },
                        }],
                    )?;
                }
                0x4a => {
                    let slot = self.operand(opcode, unit, pc)?;
                    let text = self.operand(opcode, unit, pc)?;
                    let slot = slot.number("the script slot", opcode, unit, pc)?.get();
                    ensure!(
                        (0..30).contains(&slot),
                        "opcode 0x4a at unit {unit} (pc {pc:#06x}) writes script slot {slot}; the \
                         native table holds 30 entries"
                    );
                    let index = text.text("the script name", opcode, unit, pc)?;
                    let name =
                        self.frame().script.text(index).with_context(|| {
                            format!("script string {index} is outside the heap")
                        })?;
                    self.slots.insert(slot as u32, name);
                }
                0x52 => {
                    let asset = self.operand(opcode, unit, pc)?;
                    let index = asset.text("the image name", opcode, unit, pc)?;
                    let asset =
                        self.frame().script.text(index).with_context(|| {
                            format!("script string {index} is outside the heap")
                        })?;
                    let mut args = [0i32; 3];
                    for slot in &mut args {
                        let value = self.operand(opcode, unit, pc)?;
                        *slot = match value {
                            Operand::Absent => 0,
                            other => other.number("a draw argument", opcode, unit, pc)?.get(),
                        };
                    }
                    let call = syscalls::draw_image(mount, &asset, args)?;
                    let id = self.next_visual;
                    self.next_visual += 1;
                    host.submit(
                        client,
                        &[Command::PutVisual {
                            id,
                            node: call.command(args[2]),
                        }],
                    )?;
                    self.draws.push(call);
                }
                0x53 => {
                    // `0x40454e` evaluates two numeric operands and passes 0
                    // where `0x52` passes the string-table pointer, so
                    // `0x405fec` skips `_AgsSpriteCreatFile` (name 0) and only
                    // deletes the slot's sprite plus runs
                    // `_AgsTerritoryChangeEffect`. Operand 1 is the slot
                    // (`_AoiMathLimit(v,-1,9)`, absent -> -1, the whole
                    // 10-entry table); operand 2 the effect id (absent ->
                    // 0xa). No string is read, so the immediate is the sprite
                    // slot a preceding `0x52` filled, not an image name.
                    let slot = match self.operand(opcode, unit, pc)? {
                        Operand::Absent => -1,
                        other => other.number("the sprite slot", opcode, unit, pc)?.get(),
                    };
                    let effect = match self.operand(opcode, unit, pc)? {
                        Operand::Absent => 0xa,
                        other => other.number("the territory effect", opcode, unit, pc)?.get(),
                    };
                    let created = self
                        .draws
                        .iter()
                        .rev()
                        .find(|draw| draw.args[0] == slot)
                        .map(|draw| draw.asset.clone());
                    let detail = if slot < 0 {
                        format!(
                            "sprite table cleared; territory effect {effect} is not modelled \
                             (0x405fec with name 0)"
                        )
                    } else {
                        match created {
                            Some(asset) => format!(
                                "sprite slot {slot} (last 0x52: {asset}); territory effect \
                                 {effect} is not modelled"
                            ),
                            None => format!(
                                "sprite slot {slot} carries no 0x52 draw; territory effect \
                                 {effect} is not modelled"
                            ),
                        }
                    };
                    self.record(opcode, unit, pc, detail);
                }
                0x50 => {
                    let first = self.operand(opcode, unit, pc)?;
                    let second = self.operand(opcode, unit, pc)?;
                    let name = match first {
                        Operand::Text(index) => self
                            .frame()
                            .script
                            .text(index)
                            .unwrap_or_else(|| format!("<string {index} out of heap>")),
                        other => other.describe(),
                    };
                    self.record(
                        opcode,
                        unit,
                        pc,
                        format!("territory set: name {name} value {}", second.describe()),
                    );
                }
                0x40 => {
                    // `_AgsSoundBgmPlay@4` takes a track number, not a name; no
                    // asset path can be derived from it.
                    let track = self.operand(opcode, unit, pc)?;
                    let track = match track {
                        Operand::Absent => 0,
                        other => other.number("the track", opcode, unit, pc)?.get(),
                    };
                    self.record(
                        opcode,
                        unit,
                        pc,
                        format!("bgm play: track {track} (asset resolution unknown)"),
                    );
                }
                0x70 => {
                    // `0x4187c8`: create a ground record (name + three
                    // `_AoiMathLimit`-clamped attributes).
                    let name = self.operand(opcode, unit, pc)?;
                    let name = self.text_of(name, "the record name", opcode, unit, pc)?;
                    let mut raw = [0i32; 3];
                    for slot in &mut raw {
                        let value = self.operand(opcode, unit, pc)?;
                        *slot = match value {
                            Operand::Absent => 0,
                            other => other.number("a record attribute", opcode, unit, pc)?.get(),
                        };
                    }
                    self.menu(opcode, unit, pc)?;
                    self.ground_mut().insert(name, raw, opcode, unit, pc)?;
                }
                0x71 => {
                    // `0x4188d2`: count the rows carrying this name.
                    let name = self.operand(opcode, unit, pc)?;
                    let name = self.text_of(name, "the record name", opcode, unit, pc)?;
                    let destination = self.operand(opcode, unit, pc)?;
                    self.menu(opcode, unit, pc)?;
                    let count = self.ground.count(&name);
                    self.store_number(destination, count as i32);
                }
                0x77 => {
                    // `0x41894f`: read the three attributes by name; -1 when
                    // the table carries no such row.
                    let name = self.operand(opcode, unit, pc)?;
                    let name = self.text_of(name, "the record name", opcode, unit, pc)?;
                    let destinations = [
                        self.operand(opcode, unit, pc)?,
                        self.operand(opcode, unit, pc)?,
                        self.operand(opcode, unit, pc)?,
                    ];
                    self.menu(opcode, unit, pc)?;
                    let values = match self.ground.attributes(&name) {
                        Some(attributes) => [
                            i32::from(attributes[0]),
                            i32::from(attributes[1]),
                            i32::from(attributes[2]),
                        ],
                        None => [-1, -1, -1],
                    };
                    for (destination, value) in destinations.into_iter().zip(values) {
                        self.store_number(destination, value);
                    }
                }
                0x81 => {
                    // `0x40509a` -> `0x405d08`: append the text, then
                    // `0x423a1c` copies 100 bytes to `ground+0x3f588`. The
                    // OfficeTarget (`0x420259`/`0x420290`) sprite is modelled
                    // as a shared-text node (its GDI `_AgsSpriteCreatText`
                    // rectangle is not decoded).
                    let index = self.operand(opcode, unit, pc)?;
                    let message = self.text_of(index, "the status message", opcode, unit, pc)?;
                    self.ground.set_status(&message);
                    let status = self.ground.status().to_string();
                    let id = match self.status_visual {
                        Some(id) => id,
                        None => {
                            let id = self.next_visual;
                            self.next_visual += 1;
                            self.status_visual = Some(id);
                            id
                        }
                    };
                    crate::native::publish_status(host, client, &status, id)?;
                }
                // Opcodes whose operand layout the census fixes but whose native
                // effect is not established: advance and record, never skip.
                other => self.record_layout(other, unit, pc)?,
            }
            self.executed += 1;
            self.frame_mut().unit += 1;
        }
        Ok(VmYield::BudgetExhausted)
    }

    /// Decode and record one opcode whose effect stays open.
    fn record_layout(&mut self, opcode: u8, unit: u32, pc: usize) -> Result<()> {
        // `0xe1` is `_CTaskMoviePlay@16`: the movies are decorative opening
        // clips whose frames are Indeo 5, a shared-capability gap (SATD #1).
        // A missing decorative resource degrades to its completed form, so the
        // task ends instantly, the name is reported once and the script
        // continues instead of refusing.
        if opcode == 0xe1 {
            let name = self.operand(opcode, unit, pc)?;
            let name = match name {
                Operand::Text(index) => self
                    .frame()
                    .script
                    .text(index)
                    .unwrap_or_else(|| format!("<string {index} out of heap>")),
                other => other.describe(),
            };
            self.degrade_movie(&name);
            return Ok(());
        }
        let Some(layout) = layout(opcode) else {
            bail!(
                "opcode {opcode:#04x} at unit {unit} (pc {pc:#06x}) is not in this profile's \
                 instruction table (`0x405476` index {:#x} is undefined)",
                usize::from(opcode) - 1
            );
        };
        let handler = handler(opcode);
        let mut operands = Vec::with_capacity(layout.len());
        for kind in layout {
            if *kind {
                operands.push(self.operand(opcode, unit, pc)?);
            } else {
                operands.push(Operand::Number(Number {
                    slot: None,
                    value: self.read_u32()? as i32,
                }));
            }
        }
        if opcode == 0x30 || opcode == 0x32 || opcode == 0x33 {
            if let Some(Operand::Text(index)) = operands.first().copied() {
                if let Some(name) = self.frame().script.text(index) {
                    self.loaded.push(name);
                }
            }
        }
        let described = operands
            .iter()
            .map(|operand| operand.describe())
            .collect::<Vec<_>>()
            .join(" ");
        self.record(
            opcode,
            unit,
            pc,
            format!("handler {handler:#08x}: {described}"),
        );
        Ok(())
    }

    fn record(&mut self, opcode: u8, unit: u32, pc: usize, detail: String) {
        if self.reported.insert(opcode) {
            log::warn!(
                "aoi: opcode {opcode:#04x} at pc {pc:#06x} is open: {detail}; \
                 the instruction advances without its effect"
            );
        }
        self.unmapped.push(Unmapped {
            pc,
            opcode,
            unit,
            handler: handler(opcode),
            detail,
        });
    }

    /// Absorb one `0xe1`: the movie ends instantly and the gap is named once
    /// per movie name, not once per execution.
    fn degrade_movie(&mut self, name: &str) {
        if self.degraded.insert(name.to_string()) {
            log::warn!(
                "aoi: movie '{name}' ends instantly: its frames are Indeo 5 and no shared \
                 decoder exists (ADR 0105, SATD #1); the script continues"
            );
        }
    }

    /// `0x405d08`: append `<u>` + line + `</u>` to the message buffer.
    fn append_message_line(&mut self, line: &str) {
        // `0x403d9d`/`0x403dd6`: `<u>` then the line then `\n` (0x44648c and
        // 0x446490; the closing tag in the 03.13 note was the neighbouring
        // failure string's '>' byte).
        self.message_text.push_str("<u>");
        self.message_text.push_str(line);
        self.message_text.push('\n');
        self.message_lines.push(line.to_string());
    }

    /// Decode an optional tagged number: absent takes the native default.
    fn optional_number(
        &mut self,
        opcode: u8,
        unit: u32,
        pc: usize,
        what: &str,
        default: i32,
    ) -> Result<i32> {
        match self.operand(opcode, unit, pc)? {
            Operand::Absent => Ok(default),
            other => Ok(other.number(what, opcode, unit, pc)?.get()),
        }
    }

    /// Resolve a `0x04` text operand against the current script's heap.
    fn text_of(
        &self,
        operand: Operand,
        what: &str,
        opcode: u8,
        unit: u32,
        pc: usize,
    ) -> Result<String> {
        let index = operand.text(what, opcode, unit, pc)?;
        self.frame().script.text(index).with_context(|| {
            format!(
                "opcode {opcode:#04x} at unit {unit} (pc {pc:#06x}) names script string {index}, \
                 which is outside the heap"
            )
        })
    }

    /// Gate for the record-table opcodes (`0x70`/`0x71`/`0x77`).
    ///
    /// `0x70`'s handler (`0x4187c8`) takes the ground work block through
    /// `_AgsTaskGroundWorkGet` (IAT `0x4420ec`) and writes the first free row
    /// of the 500 x `0x1e8` table at `ground+0x33a0`; it reads no panel state
    /// and returns 0 silently when the row name is not in the ground name
    /// table (`0x167ab` -> `0x1681c`). The native session always has that
    /// block because the startup chains the `Title` task (`0x409d51`) before
    /// any script runs, and `menu_ready` records that the title assembly ran.
    /// A script replay that reaches a record opcode before the title session
    /// exists bypasses the native startup; writing the table there would
    /// fabricate a session the native program never enters, so it is refused
    /// by name (the direct-replay guard pinned by the adapter tests).
    fn menu(&self, opcode: u8, unit: u32, pc: usize) -> Result<()> {
        if self.menu_ready {
            return Ok(());
        }
        bail!(
            "opcode {opcode:#04x} at unit {unit} (pc {pc:#06x}) is a title menu command, but \
             no title panel is assembled in this session (`_MTaskAgsexButtonEntrySp`, \
             ground+0x33a0)"
        )
    }

    fn ground_mut(&mut self) -> &mut Ground {
        &mut self.ground
    }

    /// `0x0a`: two established forms, one named refusal.
    fn branch(&mut self, opcode: u8, unit: u32, pc: usize) -> Result<Option<usize>> {
        let first = self.operand(opcode, unit, pc)?;
        match first {
            Operand::Flag(first) => {
                let second = self.operand(opcode, unit, pc)?;
                // `0x4033c5` resolves a second flag; `0x4035f3` then reads the
                // u32 the `0x40` form carries.
                let second = second.flag("the compared flag", opcode, unit, pc)?;
                let target = self.read_u32()? as usize;
                let equal = (self.read_flag(first)? != 0) == (self.read_flag(second)? != 0);
                Ok(equal.then_some(target))
            }
            Operand::Number(_) => {
                let operator = self.read_byte()?;
                ensure!(
                    operator <= 5,
                    "opcode 0x0a at unit {unit} (pc {pc:#06x}) uses comparison operator \
                     {operator}; the native jump table at 0x405559 holds six entries"
                );
                let left = first.number("the left side", opcode, unit, pc)?.get();
                let right = self.operand(opcode, unit, pc)?;
                let right = right.number("the right side", opcode, unit, pc)?.get();
                let target = self.read_u32()? as usize;
                let taken = match operator {
                    0 => left == right,
                    1 => left != right,
                    2 => left > right,
                    3 => left < right,
                    4 => left >= right,
                    _ => left <= right,
                };
                Ok(taken.then_some(target))
            }
            other => bail!(
                "opcode 0x0a at unit {unit} (pc {pc:#06x}) takes {} as its first operand; the \
                 handler at 0x403370 accepts a flag (0x40/0x80 form) or a number (0x10 form) and \
                 the census layout for a literal selector disagrees with the handler, so the \
                 machine refuses to guess",
                other.describe()
            ),
        }
    }

    /// `0x38`: `0x402334(src, name, entry, 0)` opens the box entry as a task.
    ///
    /// The container operand has three established forms (03.12 design gate):
    ///
    /// * a string (`0x04`) names the container directly;
    /// * `0xffff0000`-form numbers resolve through `0x402472` to the slot
    ///   table (`gw+0x3204 + id*0x18`, `id` clamped to `0..=29`);
    /// * absent passes the interpreter state block (`0x4040dc` ->
    ///   `0x402334`); its first `0x18` bytes hold the container file name
    ///   (`0x4028fd`, `0x4399f0`), so the current script's container opens.
    ///
    /// A slot name whose first byte is `0x00` or `*` does not open, and a
    /// non-numeric, non-string name is the interpreter context passed as a
    /// `char*`: recorded, never fabricated.
    fn call_script(
        &mut self,
        opcode: u8,
        unit: u32,
        pc: usize,
        entry: Operand,
        name: Operand,
        mount: &Mount,
    ) -> Result<()> {
        let index = match entry {
            Operand::Absent => 0,
            other => other.number("the entry index", opcode, unit, pc)?.get(),
        };
        let container = match name {
            Operand::Text(index) => self.frame().script.text(index),
            Operand::Number(number) => {
                let raw = number.get() as u32;
                if raw >> 16 == 0xffff {
                    let slot = (raw & 0xffff).min(29);
                    match self.slots.get(&slot).cloned() {
                        Some(name) if !name.is_empty() && !name.starts_with('*') => Some(name),
                        // `0x402334` reads the name's first byte: `0x00` or
                        // `*` does not open, which is a native no-op.
                        _ => return Ok(()),
                    }
                } else {
                    self.record(
                        opcode,
                        unit,
                        pc,
                        format!(
                            "script call with {:#010x}, which is neither a string nor a \
                             0xffff0000-form slot name; the native dereferences it as a char*",
                            number.get()
                        ),
                    );
                    return Ok(());
                }
            }
            Operand::Absent => match self.frame().script.container().map(str::to_string) {
                Some(container) => Some(container),
                None => {
                    self.record(
                        opcode,
                        unit,
                        pc,
                        "script call with an absent container and no container name in the \
                         interpreter state block"
                            .to_string(),
                    );
                    return Ok(());
                }
            },
            other => {
                self.record(
                    opcode,
                    unit,
                    pc,
                    format!(
                        "script call without a resolveable container name ({}); the native \
                         passes the interpreter context as a char*, which never resolves",
                        other.describe()
                    ),
                );
                return Ok(());
            }
        };
        let Some(container) = container else {
            self.record(
                opcode,
                unit,
                pc,
                "script call to a missing string".to_string(),
            );
            return Ok(());
        };
        match mount.script_at(&container, index.max(0) as usize) {
            Ok(script) => {
                self.opened.push(script.label.clone());
                let resume = self.frame().pc;
                self.stack.push(resume);
                self.frames.push(Frame {
                    script,
                    pc: 0,
                    unit: 0,
                });
                Ok(())
            }
            Err(error) => {
                self.record(
                    opcode,
                    unit,
                    pc,
                    format!("script call {container}[{index}] did not open: {error:#}"),
                );
                Ok(())
            }
        }
    }

    fn jump(&mut self, target: usize) -> Result<()> {
        let len = self.frame().script.code.len();
        ensure!(
            target < len,
            "jump to {target:#x} past the {len} byte code section"
        );
        self.frame_mut().pc = target;
        Ok(())
    }

    fn read_u32(&mut self) -> Result<u32> {
        let pc = self.frame().pc;
        let bytes = self
            .frame()
            .script
            .code
            .get(pc..pc + 4)
            .context("a u32 operand runs past the code section")?;
        let value = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
        self.frame_mut().pc = pc + 4;
        Ok(value)
    }

    fn read_u16(&mut self) -> Result<u16> {
        let pc = self.frame().pc;
        let bytes = self
            .frame()
            .script
            .code
            .get(pc..pc + 2)
            .context("a u16 operand runs past the code section")?;
        let value = u16::from_le_bytes([bytes[0], bytes[1]]);
        self.frame_mut().pc = pc + 2;
        Ok(value)
    }

    fn read_byte(&mut self) -> Result<u8> {
        let pc = self.frame().pc;
        let byte = *self
            .frame()
            .script
            .code
            .get(pc)
            .context("an operand byte runs past the code section")?;
        self.frame_mut().pc = pc + 1;
        Ok(byte)
    }

    fn read_flag(&self, flag: Flag) -> Result<u8> {
        match flag {
            Flag::Slot(area, index) => Ok(self.flags.get(&(area, index)).copied().unwrap_or(0)),
            Flag::Literal(at) => Ok(self
                .literals
                .get(&at)
                .copied()
                .or_else(|| self.frame().script.code.get(at).copied())
                .with_context(|| format!("selector {at:#x} runs past the code section"))?),
        }
    }

    fn store_flag(&mut self, flag: Flag, value: u8) {
        match flag {
            Flag::Slot(area, index) => {
                self.flags.insert((area, index), value);
            }
            Flag::Literal(at) => {
                self.literals.insert(at, value);
            }
        }
    }

    fn store_number(&mut self, destination: Operand, value: i32) {
        match destination {
            Operand::Number(number) => match number.slot() {
                Some(key) => {
                    self.counters.insert(key, value);
                }
                // `0x10` resolves to the interpreter's scratch cell (`0x405b1e`);
                // a write there is discarded with the instruction.
                None => {}
            },
            // A non-number destination cannot hold a write; the native
            // dispatcher's tag check makes the same statement.
            other => self.record(
                0x20,
                self.frame().unit,
                self.frame().pc,
                format!("write to {} dropped", other.describe()),
            ),
        }
    }

    /// Resolve one tagged operand at the current pc.
    fn operand(&mut self, opcode: u8, unit: u32, pc: usize) -> Result<Operand> {
        let at = self.frame().pc;
        let tag = self.read_byte()?;
        match tag {
            0x01 => Ok(Operand::Absent),
            0x04 => Ok(Operand::Text(u32::from(self.read_u16()?))),
            0x10 => Ok(Operand::Number(Number {
                slot: None,
                value: self.read_u32()? as i32,
            })),
            0x20 | 0x22 => {
                let raw = self.read_u16()?;
                let mut slot = Area::from_bits(raw);
                if tag == 0x22 {
                    // `0x40596c`: the extra tagged value is added to the index.
                    let index = self.operand(opcode, unit, pc)?;
                    let index = index.number("the slot index", opcode, unit, pc)?.get();
                    slot.1 = slot.1.wrapping_add(index as u32) & 0x3fff;
                }
                let mut number = Number {
                    slot: Some(slot),
                    value: 0,
                };
                number.value = self.counters.get(&slot).copied().unwrap_or(0);
                Ok(Operand::Number(number))
            }
            0x80 | 0x82 => {
                let raw = self.read_u16()?;
                let mut slot = Area::from_bits(raw);
                if tag == 0x82 {
                    let index = self.operand(opcode, unit, pc)?;
                    let index = index.number("the flag index", opcode, unit, pc)?.get();
                    slot.1 = slot.1.wrapping_add(index as u32) & 0x3fff;
                }
                Ok(Operand::Flag(Flag::Slot(slot.0, slot.1)))
            }
            0x40 => {
                // `0x405901` returns `code_base + cursor` before reading the
                // selector, so the operand denotes the byte at `at + 1`.
                let _selector = self.read_byte()?;
                Ok(Operand::Flag(Flag::Literal(at + 1)))
            }
            other => bail!(
                "opcode {opcode:#04x} at unit {unit} (pc {at:#06x}) uses value tag {other:#04x}; \
                 the native value dispatcher at 0x40562d rejects it"
            ),
        }
    }

    /// Serialize the mutable interpreter state.
    ///
    /// The script frames are addressed by pc only: a restore keeps the scripts
    /// the machine was constructed with, which is what a same-script resume
    /// needs. Resource identities are never serialized; the title territory's
    /// capability path is kept as its relative spelling and rebuilt on restore.
    ///
    /// Schema `AOIVMS11` adds the title panel's port-declared key selection
    /// (`native::TitleTask::selection`), so a restored title still dispatches
    /// the row the delivery frame had stepped onto; `AOIVMS10` added the
    /// title's published scene ids, so a restored title still removes its own
    /// layers when a later hand-over frees it.
    /// The magic field is eight bytes, so the two-digit schema spells
    /// `AOIVMS11` without the NUL the one-digit schemas carry.
    /// `AOIVMS9` added the title's `GameSave(0)` window state (the
    /// `+0x08` load window; the same `0x421b10` field set the Office window
    /// already carried), so a snapshot taken on the title restores the open
    /// window instead of dropping it. `AOIVMS8` added the `MessageWnd`'s
    /// producing script frame (`0x403006`'s `interp`), so a confirmation after
    /// a restore still rewrites the frame both addresses are relative to.
    /// `AOIVMS7` added the `LogWnd` history: the ground log lines (`0x4010de`,
    /// outside the `0x44450` save block) and the open history window's top
    /// line/visual ids. `AOIVMS6` added the hundred-slot `GameSave` page model;
    /// `AOIVMS5` the Office poll and single-page save state; `AOIVMS4` the
    /// message state; `AOIVMS3` carried the ground block but no message buffer;
    /// `AOIVMS2` kept the ground block inside the title task and `AOIVMS1`
    /// predates the per-tick `_CTaskWait` predicate; all are refused for the
    /// same reason: a snapshot is never reinterpreted.
    pub fn snapshot(&self) -> Vec<u8> {
        let mut out = b"AOIVMS11".to_vec();
        out.extend_from_slice(&(self.frames.len() as u32).to_le_bytes());
        for frame in &self.frames {
            out.extend_from_slice(&(frame.pc as u32).to_le_bytes());
            out.extend_from_slice(&frame.unit.to_le_bytes());
        }
        out.extend_from_slice(&(self.counters.len() as u32).to_le_bytes());
        for ((area, index), value) in &self.counters {
            out.push(area.code());
            out.extend_from_slice(&index.to_le_bytes());
            out.extend_from_slice(&value.to_le_bytes());
        }
        out.extend_from_slice(&(self.flags.len() as u32).to_le_bytes());
        for ((area, index), value) in &self.flags {
            out.push(area.code());
            out.extend_from_slice(&index.to_le_bytes());
            out.push(*value);
        }
        out.extend_from_slice(&(self.literals.len() as u32).to_le_bytes());
        for (at, value) in &self.literals {
            out.extend_from_slice(&(*at as u32).to_le_bytes());
            out.push(*value);
        }
        out.extend_from_slice(&(self.slots.len() as u32).to_le_bytes());
        for (slot, name) in &self.slots {
            out.extend_from_slice(&slot.to_le_bytes());
            push_text(&mut out, name);
        }
        out.extend_from_slice(&(self.loaded.len() as u32).to_le_bytes());
        for name in &self.loaded {
            push_text(&mut out, name);
        }
        out.push(u8::from(self.halted));
        out.extend_from_slice(&self.next_visual.to_le_bytes());
        out.push(u8::from(self.menu_ready));
        out.push(u8::from(self.input.lock()));
        match &self.wait {
            None => out.push(0),
            Some(wait) => {
                out.push(1);
                out.extend_from_slice(&wait.frames.to_le_bytes());
                for mask in wait.masks {
                    out.extend_from_slice(&mask.to_le_bytes());
                }
                out.extend_from_slice(&wait.counter.to_le_bytes());
            }
        }
        // The ground work block: the `Title` bytes, the `0x422d0e` scalars,
        // the Office bytes (`+0x47601`/`+0x47602`/`+0x47606`), the record
        // table and the `0x81` status message.
        out.extend_from_slice(&self.ground.state());
        out.extend_from_slice(&self.ground.save_page().to_le_bytes());
        for scalar in self.ground.scalars() {
            out.extend_from_slice(&scalar.to_le_bytes());
        }
        out.extend_from_slice(&self.ground.office_bytes());
        out.extend_from_slice(&(self.ground.records().len() as u32).to_le_bytes());
        for record in self.ground.records() {
            push_text(&mut out, &record.name);
            out.extend_from_slice(&record.attributes);
        }
        push_text(&mut out, self.ground.status());
        out.extend_from_slice(&(self.ground.log().len() as u32).to_le_bytes());
        for line in self.ground.log() {
            push_text(&mut out, line);
        }
        match &self.title {
            None => out.push(0),
            Some(title) => {
                out.push(1);
                out.push(title.phase().code());
                out.extend_from_slice(&title.scroll_frames().to_le_bytes());
                let territory = title.territory();
                out.extend_from_slice(&territory.id.to_le_bytes());
                push_text(&mut out, &territory.entry);
                push_text(&mut out, territory.asset.relative());
                out.extend_from_slice(&territory.width.to_le_bytes());
                out.extend_from_slice(&territory.height.to_le_bytes());
                out.extend_from_slice(&territory.offset.to_le_bytes());
                let panel = title.panel();
                out.push(u8::from(panel.assembled()));
                out.extend_from_slice(&(panel.entries().len() as u32).to_le_bytes());
                for entry in panel.entries() {
                    push_text(&mut out, entry.sprite.as_deref().unwrap_or(""));
                    out.push(entry.action.map_or(0, MenuAction::code));
                    out.push(u8::from(entry.display));
                    out.extend_from_slice(&entry.extent.x.to_le_bytes());
                    out.extend_from_slice(&entry.extent.y.to_le_bytes());
                    out.extend_from_slice(&entry.extent.width.to_le_bytes());
                    out.extend_from_slice(&entry.extent.height.to_le_bytes());
                }
                match title.selection_index() {
                    None => out.push(0),
                    Some(index) => {
                        out.push(1);
                        out.extend_from_slice(&(index as u32).to_le_bytes());
                    }
                }
                out.push(title.dispatched().map_or(0, MenuAction::code));
                push_save(&mut out, title.save());
                out.extend_from_slice(&(title.visuals().len() as u32).to_le_bytes());
                for id in title.visuals() {
                    out.extend_from_slice(&id.to_le_bytes());
                }
            }
        }
        match &self.office {
            None => out.push(0),
            Some(office) => {
                out.push(1);
                out.push(office.phase().code());
                out.extend_from_slice(&office.territory().to_le_bytes());
                out.extend_from_slice(&(office.entries().len() as u32).to_le_bytes());
                for entry in office.entries() {
                    out.push(entry.slot);
                    push_text(&mut out, &entry.sprite);
                    out.extend_from_slice(&entry.extent.x.to_le_bytes());
                    out.extend_from_slice(&entry.extent.y.to_le_bytes());
                    out.extend_from_slice(&entry.extent.width.to_le_bytes());
                    out.extend_from_slice(&entry.extent.height.to_le_bytes());
                }
                out.extend_from_slice(&(office.missing().len() as u32).to_le_bytes());
                for name in office.missing() {
                    push_text(&mut out, name);
                }
                out.push(u8::from(office.opened()));
                out.extend_from_slice(&(office.bar().len() as u32).to_le_bytes());
                for entry in office.bar() {
                    out.push(entry.key.code());
                    push_text(&mut out, &entry.sprite);
                    out.extend_from_slice(&entry.extent.x.to_le_bytes());
                    out.extend_from_slice(&entry.extent.y.to_le_bytes());
                    out.extend_from_slice(&entry.extent.width.to_le_bytes());
                    out.extend_from_slice(&entry.extent.height.to_le_bytes());
                }
                out.extend_from_slice(&(office.bar_missing().len() as u32).to_le_bytes());
                for name in office.bar_missing() {
                    push_text(&mut out, name);
                }
                push_save(&mut out, office.save());
                match office.system() {
                    None => out.push(0),
                    Some(system) => {
                        out.push(1);
                        out.push(system.mode().code());
                        let (bgm, se) = system.volumes();
                        out.push(bgm);
                        out.push(se);
                        out.extend_from_slice(&(system.exits().len() as u32).to_le_bytes());
                        for (exit, rect) in system.exits() {
                            out.push(exit.code());
                            out.extend_from_slice(&rect.x.to_le_bytes());
                            out.extend_from_slice(&rect.y.to_le_bytes());
                            out.extend_from_slice(&rect.width.to_le_bytes());
                            out.extend_from_slice(&rect.height.to_le_bytes());
                        }
                        out.extend_from_slice(&(system.visuals().len() as u32).to_le_bytes());
                        for id in system.visuals() {
                            out.extend_from_slice(&id.to_le_bytes());
                        }
                    }
                }
            }
        }
        // The message buffer (`0x30`/`0x32`/`0x33`) and the `MessageWnd` task
        // (`0x31`). The window takes the buffer when it opens, so a snapshot
        // mid-window carries the task's copy and the pending buffer is empty.
        push_message_buffer(
            &mut out,
            &self.message_text,
            &self.message_lines,
            self.speaker.as_deref(),
            self.voice.as_deref(),
            &self.choices,
        );
        match &self.message {
            None => out.push(0),
            Some(message) => {
                out.push(1);
                out.extend_from_slice(&message.restore().to_le_bytes());
                out.extend_from_slice(&(message.owner() as u32).to_le_bytes());
                out.push(u8::from(message.displayed()));
                out.extend_from_slice(&(message.visuals().len() as u32).to_le_bytes());
                for id in message.visuals() {
                    out.extend_from_slice(&id.to_le_bytes());
                }
                push_message_buffer(
                    &mut out,
                    message.markup(),
                    message.lines(),
                    message.speaker(),
                    message.voice(),
                    message.choices(),
                );
            }
        }
        match self.status_visual {
            None => out.push(0),
            Some(id) => {
                out.push(1);
                out.extend_from_slice(&id.to_le_bytes());
            }
        }
        match &self.log_window {
            None => out.push(0),
            Some(window) => {
                out.push(1);
                out.extend_from_slice(&(window.top() as u32).to_le_bytes());
                out.extend_from_slice(&(window.visuals().len() as u32).to_le_bytes());
                for id in window.visuals() {
                    out.extend_from_slice(&id.to_le_bytes());
                }
            }
        }
        out
    }

    /// Replace the mutable state after validating every field.
    pub fn restore(&mut self, bytes: &[u8]) -> Result<()> {
        let mut cursor = Reader::new(bytes);
        ensure!(
            cursor.take(8)? == b"AOIVMS11",
            "not an aoi machine snapshot (schema AOIVMS11); an AOIVMS10 snapshot carried the \
             title's scene ids but not the panel's key selection, an AOIVMS9 snapshot carried \
             the title's GameSave window but not those ids, an AOIVMS8 snapshot \
             carried the MessageWnd's producing script frame but not the title's GameSave \
             window, an AOIVMS7 snapshot carried the LogWnd history but not that frame, an \
             AOIVMS6 snapshot carried the hundred-slot GameSave page model but not that \
             history, an AOIVMS5 snapshot carried the Office poll and single-page GameSave \
             state but not that model, an AOIVMS4 snapshot carried the message state without \
             those windows, an AOIVMS3 snapshot carried the ground block but no message \
             buffer, an AOIVMS2 snapshot kept the ground block inside the title task and an \
             AOIVMS1 snapshot predates the per-tick `_CTaskWait` predicate; none is \
             reinterpreted"
        );
        let frames = cursor.u32()? as usize;
        ensure!(
            frames == self.frames.len(),
            "snapshot holds {frames} script frames but this machine has {}",
            self.frames.len()
        );
        let mut positions = Vec::with_capacity(frames);
        for _ in 0..frames {
            let pc = cursor.u32()? as usize;
            let unit = cursor.u32()?;
            positions.push((pc, unit));
        }
        let mut counters = BTreeMap::new();
        for _ in 0..cursor.u32()? {
            let area = Area::from_code(cursor.byte()?)?;
            let index = cursor.u32()?;
            counters.insert((area, index), cursor.i32()?);
        }
        let mut flags = BTreeMap::new();
        for _ in 0..cursor.u32()? {
            let area = Area::from_code(cursor.byte()?)?;
            let index = cursor.u32()?;
            flags.insert((area, index), cursor.byte()?);
        }
        let mut literals = BTreeMap::new();
        for _ in 0..cursor.u32()? {
            let at = cursor.u32()? as usize;
            literals.insert(at, cursor.byte()?);
        }
        let mut slots = BTreeMap::new();
        for _ in 0..cursor.u32()? {
            let slot = cursor.u32()?;
            slots.insert(slot, cursor.text()?);
        }
        let mut loaded = Vec::new();
        for _ in 0..cursor.u32()? {
            loaded.push(cursor.text()?);
        }
        let halted = cursor.byte()? != 0;
        let next_visual = cursor.u32()?;
        let menu_ready = cursor.byte()? != 0;
        let lock = cursor.byte()? != 0;
        let wait = match cursor.byte()? {
            0 => None,
            1 => {
                let frames = cursor.i32()?;
                let mut masks = [0u64; 3];
                for mask in &mut masks {
                    *mask = u64::from_le_bytes(cursor.take(8)?.try_into().unwrap());
                }
                let counter = cursor.i32()?;
                Some(Wait {
                    frames,
                    masks,
                    counter,
                })
            }
            other => bail!("snapshot holds wait flag {other}"),
        };
        let mut state = [0u8; 3];
        state.copy_from_slice(cursor.take(3)?);
        let save_page = cursor.u32()?;
        ensure!(
            (save_page as usize) < crate::save::SLOT_PAGES,
            "snapshot carries save page {save_page}; the window holds {} pages",
            crate::save::SLOT_PAGES
        );
        let mut scalars = [0i32; 3];
        for scalar in &mut scalars {
            *scalar = cursor.i32()?;
        }
        let mut office_bytes = [0u8; 11];
        office_bytes.copy_from_slice(cursor.take(11)?);
        let records = cursor.u32()? as usize;
        ensure!(
            records <= RECORD_SLOTS,
            "snapshot holds {records} ground records; the table holds {RECORD_SLOTS}"
        );
        let mut rows = Vec::with_capacity(records);
        for _ in 0..records {
            let name = cursor.text()?;
            let mut attributes = [0u8; 3];
            attributes.copy_from_slice(cursor.take(3)?);
            rows.push(crate::ui::Record { name, attributes });
        }
        let status = cursor.text()?;
        let log_count = cursor.u32()? as usize;
        ensure!(
            log_count <= crate::ui::LOG_LINES,
            "snapshot holds {log_count} history lines; the table holds {}",
            crate::ui::LOG_LINES
        );
        let mut log = Vec::with_capacity(log_count);
        for _ in 0..log_count {
            log.push(cursor.text()?);
        }
        let ground = crate::ui::Ground::from_parts(
            state,
            save_page,
            scalars,
            office_bytes,
            status,
            log,
            rows,
        );
        let title = match cursor.byte()? {
            0 => None,
            1 => {
                let phase = TitlePhase::from_code(cursor.byte()?)
                    .context("snapshot holds an unknown title phase")?;
                let scroll_frames = cursor.u32()?;
                let id = cursor.u32()?;
                let entry = cursor.text()?;
                let asset = crate::native::asset_from_relative(&cursor.text()?)?;
                let width = cursor.u32()?;
                let height = cursor.u32()?;
                let offset = cursor.i32()?;
                let assembled = cursor.byte()? != 0;
                let count = cursor.u32()? as usize;
                ensure!(
                    count <= PANEL_SLOTS,
                    "snapshot holds {count} panel entries; the panel holds {PANEL_SLOTS}"
                );
                let mut entries = Vec::with_capacity(count);
                for index in 0..count {
                    let sprite = cursor.text()?;
                    let action = match cursor.byte()? {
                        0 => None,
                        code => Some(
                            MenuAction::from_code(code)
                                .context("snapshot holds an unknown menu action")?,
                        ),
                    };
                    let display = cursor.byte()? != 0;
                    let extent = crysirror_core::state::Rect {
                        x: cursor.i32()?,
                        y: cursor.i32()?,
                        width: cursor.u32()?,
                        height: cursor.u32()?,
                    };
                    entries.push(crate::ui::UiEntry {
                        id: index as u8,
                        sprite: (!sprite.is_empty()).then_some(sprite),
                        action,
                        display,
                        extent,
                    });
                }
                let panel = crate::ui::UiPanel::from_parts(entries, assembled);
                let selection = match cursor.byte()? {
                    0 => None,
                    _ => {
                        let index = cursor.u32()? as usize;
                        ensure!(
                            index < panel.actions().len(),
                            "snapshot holds title selection {index}; the stored panel binds {} \
                             rows",
                            panel.actions().len()
                        );
                        Some(index)
                    }
                };
                let dispatched = match cursor.byte()? {
                    0 => None,
                    code => Some(
                        MenuAction::from_code(code)
                            .context("snapshot holds an unknown dispatched action")?,
                    ),
                };
                let save = read_save(&mut cursor)?;
                let count = cursor.u32()? as usize;
                ensure!(
                    count <= crate::native::TITLE_BUTTONS.len() + 3,
                    "snapshot holds {count} title visual ids; the chain publishes the territory, \
                     the background pair, the assembly backdrop and {} buttons",
                    crate::native::TITLE_BUTTONS.len()
                );
                let mut visuals = Vec::with_capacity(count);
                for _ in 0..count {
                    visuals.push(cursor.u32()?);
                }
                Some(TitleTask::from_parts(
                    phase,
                    scroll_frames,
                    Territory {
                        id,
                        entry,
                        asset,
                        width,
                        height,
                        offset,
                    },
                    panel,
                    selection,
                    dispatched,
                    save,
                    visuals,
                ))
            }
            other => bail!("snapshot holds title flag {other}"),
        };
        let office = match cursor.byte()? {
            0 => None,
            1 => {
                let phase = OfficePhase::from_code(cursor.byte()?)
                    .context("snapshot holds an unknown office phase")?;
                let territory = cursor.u32()?;
                let count = cursor.u32()? as usize;
                ensure!(
                    count <= crate::native::OFFICE_PANEL.len(),
                    "snapshot holds {count} office panel entries; the panel holds {}",
                    crate::native::OFFICE_PANEL.len()
                );
                let mut entries = Vec::with_capacity(count);
                for _ in 0..count {
                    let slot = cursor.byte()?;
                    let sprite = cursor.text()?;
                    let extent = crysirror_core::state::Rect {
                        x: cursor.i32()?,
                        y: cursor.i32()?,
                        width: cursor.u32()?,
                        height: cursor.u32()?,
                    };
                    entries.push(crate::native::OfficeEntry {
                        slot,
                        sprite,
                        extent,
                    });
                }
                let missing = cursor.u32()? as usize;
                ensure!(
                    missing <= crate::native::OFFICE_PANEL.len(),
                    "snapshot holds {missing} missing office entries; the panel holds {}",
                    crate::native::OFFICE_PANEL.len()
                );
                let mut absent = Vec::with_capacity(missing);
                for _ in 0..missing {
                    absent.push(cursor.text()?);
                }
                let opened = cursor.byte()? != 0;
                let bar_count = cursor.u32()? as usize;
                ensure!(
                    bar_count <= crate::native::OFFICE_KEYS.len(),
                    "snapshot holds {bar_count} office bar entries; the bar holds {}",
                    crate::native::OFFICE_KEYS.len()
                );
                let mut bar = Vec::with_capacity(bar_count);
                for _ in 0..bar_count {
                    let key = OfficeKey::from_code(cursor.byte()?)
                        .context("snapshot holds an unknown office bar key")?;
                    let sprite = cursor.text()?;
                    let extent = crysirror_core::state::Rect {
                        x: cursor.i32()?,
                        y: cursor.i32()?,
                        width: cursor.u32()?,
                        height: cursor.u32()?,
                    };
                    bar.push(crate::native::OfficeBarEntry {
                        key,
                        sprite,
                        extent,
                    });
                }
                let bar_missing = cursor.u32()? as usize;
                ensure!(
                    bar_missing <= crate::native::OFFICE_KEYS.len(),
                    "snapshot holds {bar_missing} missing office bar entries; the bar holds {}",
                    crate::native::OFFICE_KEYS.len()
                );
                let mut bar_absent = Vec::with_capacity(bar_missing);
                for _ in 0..bar_missing {
                    bar_absent.push(cursor.text()?);
                }
                let save = read_save(&mut cursor)?;
                let system = match cursor.byte()? {
                    0 => None,
                    1 => {
                        let mode = SystemMode::from_code(cursor.byte()?)
                            .context("snapshot holds an unknown system window mode")?;
                        let bgm_volume = cursor.byte()?;
                        let se_volume = cursor.byte()?;
                        ensure!(
                            bgm_volume <= 0x0f && se_volume <= 0x0f,
                            "snapshot holds system volumes {bgm_volume}/{se_volume}; \
                             0x42498a clamps to 0..=0xf"
                        );
                        let count = cursor.u32()? as usize;
                        ensure!(
                            count <= SYSTEM_EXITS.len(),
                            "snapshot holds {count} system exit rects; the window binds {}",
                            SYSTEM_EXITS.len()
                        );
                        let mut exits = Vec::with_capacity(count);
                        for _ in 0..count {
                            let exit = SystemExit::from_code(cursor.byte()?)
                                .context("snapshot holds an unknown system exit")?;
                            exits.push((
                                exit,
                                crysirror_core::state::Rect {
                                    x: cursor.i32()?,
                                    y: cursor.i32()?,
                                    width: cursor.u32()?,
                                    height: cursor.u32()?,
                                },
                            ));
                        }
                        let count = cursor.u32()? as usize;
                        ensure!(
                            count <= 64,
                            "snapshot holds {count} system window visual ids"
                        );
                        let mut visuals = Vec::with_capacity(count);
                        for _ in 0..count {
                            visuals.push(cursor.u32()?);
                        }
                        Some(SystemWndTask::from_parts(
                            mode,
                            exits,
                            bgm_volume,
                            se_volume,
                            visuals,
                        ))
                    }
                    other => bail!("snapshot holds system window flag {other}"),
                };
                Some(OfficeTask::from_parts(
                    phase,
                    territory,
                    entries,
                    absent,
                    bar,
                    bar_absent,
                    save,
                    system,
                    opened,
                ))
            }
            other => bail!("snapshot holds office flag {other}"),
        };
        let (message_text, message_lines, speaker, voice, choices) =
            read_message_buffer(&mut cursor)?;
        let message = match cursor.byte()? {
            0 => None,
            1 => {
                let restore = cursor.u32()?;
                let owner = cursor.u32()? as usize;
                ensure!(
                    owner < frames,
                    "snapshot's MessageWnd holds producing frame {owner}; the snapshot has \
                     {frames} script frame(s)"
                );
                let displayed = cursor.byte()? != 0;
                let count = cursor.u32()? as usize;
                let mut visuals = Vec::with_capacity(count.min(256));
                for _ in 0..count {
                    visuals.push(cursor.u32()?);
                }
                let (markup, lines, speaker, voice, choices) = read_message_buffer(&mut cursor)?;
                Some(MessageTask::from_parts(
                    restore, owner, displayed, visuals, markup, lines, speaker, voice, choices,
                ))
            }
            other => bail!("snapshot holds message flag {other}"),
        };
        let status_visual = match cursor.byte()? {
            0 => None,
            1 => Some(cursor.u32()?),
            other => bail!("snapshot holds status visual flag {other}"),
        };
        let log_window = match cursor.byte()? {
            0 => None,
            1 => {
                let top = cursor.u32()? as usize;
                let count = cursor.u32()? as usize;
                ensure!(
                    count <= crate::ui::LOG_LINES,
                    "snapshot holds {count} log visuals; the history holds {}",
                    crate::ui::LOG_LINES
                );
                let mut visuals = Vec::with_capacity(count);
                for _ in 0..count {
                    visuals.push(cursor.u32()?);
                }
                Some(crate::native::LogWnd::from_parts(
                    top,
                    visuals,
                    ground.log().to_vec(),
                ))
            }
            other => bail!("snapshot holds log window flag {other}"),
        };
        ensure!(cursor.done(), "machine snapshot holds trailing bytes");
        // Validate every pc against the frame it belongs to before committing.
        for (frame, (pc, _)) in self.frames.iter().zip(&positions) {
            ensure!(
                *pc <= frame.script.code.len(),
                "snapshot pc {pc:#x} runs past the {} byte code section of {}",
                frame.script.code.len(),
                frame.script.label
            );
        }
        for (frame, (pc, unit)) in self.frames.iter_mut().zip(positions) {
            frame.pc = pc;
            frame.unit = unit;
        }
        self.counters = counters;
        self.flags = flags;
        self.literals = literals;
        self.slots = slots;
        self.loaded = loaded;
        self.halted = halted;
        self.next_visual = next_visual;
        self.menu_ready = menu_ready;
        self.input.set_lock(lock);
        self.wait = wait;
        self.ground = ground;
        self.title = title;
        self.office = office;
        self.message_text = message_text;
        self.message_lines = message_lines;
        self.speaker = speaker;
        self.voice = voice;
        self.choices = choices;
        self.message = message;
        self.status_visual = status_visual;
        self.log_window = log_window;
        Ok(())
    }
}

fn arithmetic(opcode: u8, destination: i32, value: i32, unit: u32, pc: usize) -> Result<i32> {
    Ok(match opcode {
        0x21 => destination.wrapping_add(value),
        0x22 => destination.wrapping_sub(value),
        0x23 => destination.wrapping_mul(value),
        0x24 => divide(destination, value, unit, pc)?,
        _ => remainder(destination, value, unit, pc)?,
    })
}

/// `0x4039f1` uses `idiv`, so a zero divisor traps the native process.
fn divide(left: i32, right: i32, unit: u32, pc: usize) -> Result<i32> {
    ensure!(
        right != 0,
        "opcode 0x24 at unit {unit} (pc {pc:#06x}) divides by zero; the native `idiv` faults"
    );
    Ok(left.wrapping_div(right))
}

fn remainder(left: i32, right: i32, unit: u32, pc: usize) -> Result<i32> {
    ensure!(
        right != 0,
        "opcode 0x25 at unit {unit} (pc {pc:#06x}) takes a remainder by zero; the native `idiv` \
         faults"
    );
    Ok(left.wrapping_rem(right))
}

/// `_AoiRandom@8` is the engine's generator; the adapter keeps a local
/// xorshift so a replay is deterministic instead of reading the host clock.
fn pseudo_random(low: i32, high: i32) -> i32 {
    let (low, high) = if low <= high {
        (low, high)
    } else {
        (high, low)
    };
    let span = (i64::from(high) - i64::from(low) + 1).max(1);
    let mut state = 0x2545_f491_u64 ^ (u64::from(low as u32) << 32) ^ u64::from(high as u32);
    state ^= state << 13;
    state ^= state >> 7;
    state ^= state << 17;
    (i64::from(low) + (state % span as u64) as i64) as i32
}

/// Serialize one message buffer body: markup, display rows, speaker, voice
/// and the `0x33` table. Used for the pending buffer and for an open
/// `MessageWnd` task.
fn push_message_buffer(
    out: &mut Vec<u8>,
    markup: &str,
    lines: &[String],
    speaker: Option<&str>,
    voice: Option<&str>,
    choices: &[Choice],
) {
    push_text(out, markup);
    out.extend_from_slice(&(lines.len() as u32).to_le_bytes());
    for line in lines {
        push_text(out, line);
    }
    match speaker {
        None => out.push(0),
        Some(speaker) => {
            out.push(1);
            push_text(out, speaker);
        }
    }
    match voice {
        None => out.push(0),
        Some(voice) => {
            out.push(1);
            push_text(out, voice);
        }
    }
    out.extend_from_slice(&(choices.len() as u32).to_le_bytes());
    for choice in choices {
        out.extend_from_slice(&choice.address.to_le_bytes());
        out.extend_from_slice(&choice.v2.to_le_bytes());
        out.extend_from_slice(&choice.v3.to_le_bytes());
        push_text(out, &choice.text);
    }
}

/// Read one [`push_message_buffer`] body; the row count is not pre-allocated
/// so a lying count fails on the first short read instead of reserving.
fn read_message_buffer(
    cursor: &mut Reader<'_>,
) -> Result<(
    String,
    Vec<String>,
    Option<String>,
    Option<String>,
    Vec<Choice>,
)> {
    let markup = cursor.text()?;
    let count = cursor.u32()? as usize;
    let mut lines = Vec::new();
    for _ in 0..count {
        lines.push(cursor.text()?);
    }
    let speaker = match cursor.byte()? {
        0 => None,
        1 => Some(cursor.text()?),
        other => bail!("snapshot holds speaker flag {other}"),
    };
    let voice = match cursor.byte()? {
        0 => None,
        1 => Some(cursor.text()?),
        other => bail!("snapshot holds voice flag {other}"),
    };
    let count = cursor.u32()? as usize;
    ensure!(
        count <= CHOICE_LIMIT,
        "snapshot holds {count} choices; the interp table holds {CHOICE_LIMIT}"
    );
    let mut choices = Vec::with_capacity(count);
    for _ in 0..count {
        let address = cursor.u32()?;
        let v2 = cursor.i32()?;
        let v3 = cursor.i32()?;
        let text = cursor.text()?;
        choices.push(Choice {
            address,
            v2,
            v3,
            text,
        });
    }
    Ok((markup, lines, speaker, voice, choices))
}

fn push_text(out: &mut Vec<u8>, text: &str) {
    out.extend_from_slice(&(text.len() as u16).to_le_bytes());
    out.extend_from_slice(text.as_bytes());
}

/// Serialise one `GameSave` window.
///
/// The Office `ofc_c02`/`ofc_c03` window and the title `+0x08` window are the
/// same `0x421b10` task, so both snapshot slots hold this same field set.
fn push_save(out: &mut Vec<u8>, save: Option<&SaveTask>) {
    match save {
        None => out.push(0),
        Some(save) => {
            out.push(1);
            out.push(save.mode().code());
            out.push(save.page());
            match save.slot() {
                None => out.push(0),
                Some(slot) => {
                    out.push(1);
                    out.push(slot);
                }
            }
            out.push(save.selected() as u8);
            for occupied in save.occupancy() {
                out.push(u8::from(*occupied));
            }
            out.extend_from_slice(&(save.snapshot().len() as u32).to_le_bytes());
            out.extend_from_slice(save.snapshot());
            out.extend_from_slice(&(save.slots().len() as u32).to_le_bytes());
            for rect in save.slots() {
                out.extend_from_slice(&rect.x.to_le_bytes());
                out.extend_from_slice(&rect.y.to_le_bytes());
                out.extend_from_slice(&rect.width.to_le_bytes());
                out.extend_from_slice(&rect.height.to_le_bytes());
            }
            out.extend_from_slice(&(save.tabs().len() as u32).to_le_bytes());
            for rect in save.tabs() {
                out.extend_from_slice(&rect.x.to_le_bytes());
                out.extend_from_slice(&rect.y.to_le_bytes());
                out.extend_from_slice(&rect.width.to_le_bytes());
                out.extend_from_slice(&rect.height.to_le_bytes());
            }
            out.extend_from_slice(&(save.visuals().len() as u32).to_le_bytes());
            for id in save.visuals() {
                out.extend_from_slice(&id.to_le_bytes());
            }
        }
    }
}

/// Read one `GameSave` window written by [`push_save`].
fn read_save(cursor: &mut Reader<'_>) -> Result<Option<SaveTask>> {
    match cursor.byte()? {
        0 => Ok(None),
        1 => {
            let mode = SaveMode::from_code(cursor.byte()?)
                .context("snapshot holds an unknown save mode")?;
            let page = cursor.byte()?;
            ensure!(
                (page as usize) < crate::save::SLOT_PAGES,
                "snapshot holds save page {page}; the window holds {} pages",
                crate::save::SLOT_PAGES
            );
            let slot = match cursor.byte()? {
                0 => None,
                1 => Some(cursor.byte()?),
                other => bail!("snapshot holds slot flag {other}"),
            };
            let selected = cursor.byte()? as i8;
            ensure!(
                (-2..crate::save::SLOT_TOTAL as i8).contains(&selected),
                "snapshot holds selected slot {selected}; the table holds {}",
                crate::save::SLOT_TOTAL
            );
            let mut occupancy = [false; crate::save::SLOT_TOTAL];
            for occupied in &mut occupancy {
                *occupied = cursor.byte()? != 0;
            }
            let len = cursor.u32()? as usize;
            ensure!(
                len == crate::save::GROUND_BLOCK_LEN,
                "snapshot holds a {len}-byte staged block; a slot block is 0x44450"
            );
            let snapshot = cursor.take(len)?.to_vec();
            let count = cursor.u32()? as usize;
            ensure!(
                count <= crate::save::SLOT_SLOTS,
                "snapshot holds {count} save row rects; a page holds {}",
                crate::save::SLOT_SLOTS
            );
            let mut slots = Vec::with_capacity(count);
            for _ in 0..count {
                slots.push(crysirror_core::state::Rect {
                    x: cursor.i32()?,
                    y: cursor.i32()?,
                    width: cursor.u32()?,
                    height: cursor.u32()?,
                });
            }
            let count = cursor.u32()? as usize;
            ensure!(
                count <= crate::save::SLOT_PAGES,
                "snapshot holds {count} save page tabs; the window holds {}",
                crate::save::SLOT_PAGES
            );
            let mut tabs = Vec::with_capacity(count);
            for _ in 0..count {
                tabs.push(crysirror_core::state::Rect {
                    x: cursor.i32()?,
                    y: cursor.i32()?,
                    width: cursor.u32()?,
                    height: cursor.u32()?,
                });
            }
            let count = cursor.u32()? as usize;
            ensure!(
                count <= 64,
                "snapshot holds {count} save window visual ids"
            );
            let mut visuals = Vec::with_capacity(count);
            for _ in 0..count {
                visuals.push(cursor.u32()?);
            }
            Ok(Some(SaveTask::from_parts(
                mode, page, slot, selected, occupancy, snapshot, slots, tabs, visuals,
            )))
        }
        other => bail!("snapshot holds save window flag {other}"),
    }
}

/// Bounds-checked reader for [`Machine::restore`].
struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, at: 0 }
    }

    fn take(&mut self, count: usize) -> Result<&'a [u8]> {
        let end = self.at + count;
        let slice = self
            .bytes
            .get(self.at..end)
            .context("machine snapshot ended early")?;
        self.at = end;
        Ok(slice)
    }

    fn u32(&mut self) -> Result<u32> {
        let bytes = self.take(4)?;
        Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    fn i32(&mut self) -> Result<i32> {
        Ok(self.u32()? as i32)
    }

    fn byte(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }

    fn text(&mut self) -> Result<String> {
        let count = usize::from(u16::from_le_bytes(self.take(2)?.try_into().unwrap()));
        let bytes = self.take(count)?;
        Ok(String::from_utf8_lossy(bytes).into_owned())
    }

    fn done(&self) -> bool {
        self.at == self.bytes.len()
    }
}

/// Map the host frame's button word into the AGS key word.
///
/// `_AgsKeyRun` (`0x100077ca`) fills `Trg`/`Cnt` from its own table
/// (`docs/native-api/aoi.md` §Input bit table): bit0 = `VK_LBUTTON`, bit1 =
/// `VK_RBUTTON`, bits 4..7 = `VK_UP/DOWN/LEFT/RIGHT`, bit9 = Shift, bit10 =
/// Enter, bit11 = Space, bit12 = Esc, bit13 = Ctrl, bit14 = Alt, bits 16..27
/// = F1..F12. The host word (`crysirror_core::service::buttons`) has its own
/// layout, so every key is moved onto the AGS bit it stands for instead of
/// being passed through; keys with no AGS row (letters, Tab, the page keys)
/// set nothing. The pointer press is `MOUSE_LEFT`→`MK_LBUTTON` (bit0), the
/// bit the title wait predicate (`0x1403`) and the button runner test.
///
/// The template's CTRL is the phone's cancel key and drives both the Esc bit
/// — the `GameSave`/`SystemWnd` return is `Trg & 0x1002`, which has no Ctrl
/// row — and the Ctrl bit, whose only engine reader is the held skip
/// `Cnt & 0x2000`.
pub(crate) fn ags_button_bits(bits: u64) -> u64 {
    use crysirror_core::service::buttons as host;
    /// (host bit, AGS bit) rows of the measured key table.
    const ROWS: &[(u64, u64)] = &[
        (host::MOUSE_LEFT, 1 << 0),
        (host::MOUSE_RIGHT, 1 << 1),
        (host::UP, 1 << 4),
        (host::DOWN, 1 << 5),
        (host::LEFT, 1 << 6),
        (host::RIGHT, 1 << 7),
        (host::SHIFT, 1 << 9),
        (host::ENTER, 1 << 10),
        (host::SPACE, 1 << 11),
        (host::ESCAPE, 1 << 12),
        (host::ALT, 1 << 14),
    ];
    let mut ags = 0;
    for &(host_bit, ags_bit) in ROWS {
        if bits & host_bit != 0 {
            ags |= ags_bit;
        }
    }
    if bits & host::CTRL != 0 {
        ags |= (1 << 12) | (1 << 13);
    }
    // F1..F12 sit at host bits 35..=46 and AGS bits 16..=27.
    for step in 0..12 {
        if bits & (host::F1 << step) != 0 {
            ags |= 1 << (16 + step);
        }
    }
    ags
}
