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
//! | `0x07` | `0x403338` | one value → `0x422def` → `_CTaskWait@16(value,0x1403,0x2000,2)` |
//! | `0x0a` | `0x403370` | conditional branch: flag equality or `0x10`-form comparison |
//! | `0x20` | `0x4036ea` | `*op1 = *op2` |
//! | `0x21`..`0x25` | `0x403762`..`0x403a27` | `+ - * / %`, `dest = *p2 op *p3` else `dest op= *p2` |
//! | `0x26` `0x27` | `0x403ad9` `0x403b02` | flag byte `= 0xff` / `= 0` |
//! | `0x28` | `0x403b2b` | `*op1 = _AoiRandom(*op2, *op3)` |
//! | `0x30`..`0x33` | `0x403cf5`..`0x403ee7` | string operands into engine tasks |
//! | `0x38` | `0x4040dc` | `0x402334(src, name, entry, 0)`: open a script |
//! | `0x39` | `0x4041e8` | reopen the calling script (`0x401f90` → `0x402334`) |
//! | `0x40` `0x41` `0x42` | `0x40428f` `0x4042be` `0x4042c9` | BGM play / stop / `se%03d.wav` |
//! | `0x4a` | `0x40422c` → `0x405589` | clone a 24-byte record into script slot `op1` (bound 30) |
//! | `0x50` `0x51` | `0x404340` `0x4043c5` → `0x402c9f` | territory create/change (operand meaning open) |
//! | `0x52` `0x53` | `0x404415` `0x40454e` → `0x405fec` | `_AgsSpriteCreatFile@16` + `_AgsSpritePossSet@12` |
//! | `0x60`..`0x62`, `0x66` | `0x404852`..`0x404c32` | text/asset calls into `0x407264`, `0x42354e`, `0x407a3f` |
//! | `0x70`, `0x72`..`0x77` | `0x404c9d`..`0x404f1e` | menu/UI calls into `0x41d630`..`0x41ed84` |
//! | `0x80` `0x81` | `0x405090` `0x40509a` | `0x423809` table clear / `0x423a1c` name store |
//! | `0xe0` | `0x40513b` | `_AgsTaskFreeChildAll@4(0)` |
//! | `0xe1` | `0x40514f` | `_CTaskMoviePlay@16(name, 0x1002, 0, 0)` |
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
use crate::syscalls::{self, DrawCall};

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
enum Flag {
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

/// An opcode that reaches a syscall with no host mapping at all.
///
/// It is a distinct type so a host can translate it to
/// `crysirror_core::Error::Unsupported` without matching on message text.
#[derive(Debug)]
pub struct OpenSyscall {
    /// Inventory id from [`crate::syscalls::INVENTORY`].
    pub id: &'static str,
    pub detail: String,
}

impl std::fmt::Display for OpenSyscall {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "syscall `{}` is open and does not dispatch: {}",
            self.id, self.detail
        )
    }
}

impl std::error::Error for OpenSyscall {}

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
    /// Instructions executed across every frame, for evidence prints.
    executed: u64,
    /// Scripts `0x38` opened, in order.
    opened: Vec<String>,
    /// Nested script calls (`0x03` uses the same stack for code targets).
    stack: Vec<usize>,
    halted: bool,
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
const U32_VALUE_VALUE: &[bool] = &[false, true, true];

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
        0x33 => U32_VALUE_VALUE,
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
            executed: 0,
            opened: Vec::new(),
            stack: Vec::new(),
            halted: false,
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

    /// True once the outermost frame ran off its code section, exactly as the
    /// native `GameStart` task ends: the script is over and the session belongs
    /// to whichever native task the boot allocated next.
    pub fn halted(&self) -> bool {
        self.halted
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

    /// Run up to `budget` instructions or until a wait/halt.
    ///
    /// Draws are prepared through the shared decoder and submitted to `host`
    /// as one `PutVisual` each, so a recording host sees what a real host
    /// would. `0x07` yields an absolute deadline from the host clock; its unit
    /// is 推断 (see `docs/native-api/aoi.md`): the handler hands the value
    /// straight to `_CTaskWait@16` with no conversion, and the other call sites
    /// of that export pass 2, 20 and 20000, so no static factor exists.
    pub fn step(
        &mut self,
        host: &mut dyn HostServices,
        _input: InputFrame,
        budget: u32,
        mount: &Mount,
        client: ClientId,
    ) -> Result<VmYield> {
        ensure!(!self.halted, "script already halted");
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
                    let ms = value.number("the wait", opcode, unit, pc)?.get().max(0) as u64;
                    self.frame_mut().unit += 1;
                    return Ok(VmYield::WaitUntil(host.now_ms().saturating_add(ms)));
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
                0x52 | 0x53 => {
                    let asset = self.operand(opcode, unit, pc)?;
                    let index = asset.text("the image name", opcode, unit, pc)?;
                    let asset =
                        self.frame().script.text(index).with_context(|| {
                            format!("script string {index} is outside the heap")
                        })?;
                    let count = if opcode == 0x52 { 3 } else { 1 };
                    let mut args = [0i32; 3];
                    for slot in args.iter_mut().take(count) {
                        let value = self.operand(opcode, unit, pc)?;
                        *slot = match value {
                            Operand::Absent => 0,
                            other => other.number("a draw argument", opcode, unit, pc)?.get(),
                        };
                    }
                    let call = syscalls::draw_image(mount, &asset, args)?;
                    let id = self.draws.len() as u32 + 1;
                    host.submit(
                        client,
                        &[Command::PutVisual {
                            id,
                            node: call.command(args[2]),
                        }],
                    )?;
                    self.draws.push(call);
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
        // `0xe1` is the only used opcode with no host mapping at all: the movie
        // frames are Indeo 5, a shared-capability gap (ADR 0105).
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
            return Err(anyhow::Error::new(OpenSyscall {
                id: "_CTaskMoviePlay",
                detail: format!(
                    "0xe1 at unit {unit} (pc {pc:#06x}) asks for movie {name}; the frames are \
                     Indeo 5 and no shared decoder exists (ADR 0105)"
                ),
            }));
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
    /// 141 of the 208 retail calls name a container; the remaining 67 omit it,
    /// and the native then passes the interpreter context pointer as the file
    /// name (its first byte is never a valid container, so the open fails and
    /// no task starts). Those are recorded instead of fabricated.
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
            other => {
                self.record(
                    opcode,
                    unit,
                    pc,
                    format!(
                        "script call without a container name ({}); the native passes the \
                         interpreter context as a char*, which never resolves",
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
    /// needs. Resource identities are never serialized.
    pub fn snapshot(&self) -> Vec<u8> {
        let mut out = b"AOIVMS1\0".to_vec();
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
        out
    }

    /// Replace the mutable state after validating every field.
    pub fn restore(&mut self, bytes: &[u8]) -> Result<()> {
        let mut cursor = Reader::new(bytes);
        ensure!(
            cursor.take(8)? == b"AOIVMS1\0",
            "not an aoi machine snapshot"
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

fn push_text(out: &mut Vec<u8>, text: &str) {
    out.extend_from_slice(&(text.len() as u16).to_le_bytes());
    out.extend_from_slice(text.as_bytes());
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
