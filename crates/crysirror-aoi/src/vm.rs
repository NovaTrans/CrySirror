//! The `AOIEV8` instruction machine: the smallest honest subset of the native
//! dispatcher.
//!
//! Every opcode below is implemented from a handler body in `Dragon.exe`, not
//! from the operand *shape* alone. Evidence column: the handler address the
//! byte map at `0x405476` selects (table base `0x405372`), and the engine entry
//! point the handler calls.
//!
//! | opcode | handler | native effect (read from the handler) |
//! | --- | --- | --- |
//! | `0x01` | `0x4031c1` | nothing (jumps straight to the next instruction) |
//! | `0x02` | `0x4031c6` | read u32, jump (`0x406c34` transition) |
//! | `0x03` | `0x40321b` | push `pc + 4`, read u32, jump (call) |
//! | `0x04` | `0x4032a2` | pop the call stack, jump (return) |
//! | `0x05` | `0x40332c` | clears the accumulator; no observable effect |
//! | `0x06` | `0x403320` | clears the wait flag; no observable effect |
//! | `0x07` | `0x403338` | evaluate one value, `_CTaskWait@16` with it (ms) |
//! | `0x0b` | `0x403686` | read u32, jump |
//! | `0x20` | `0x4036ea` | `*op1 = *op2` (op1 must resolve to a variable slot) |
//! | `0x40` | `0x40428f` | `_AgsSoundBgmPlay@4` with one value |
//! | `0x41` | `0x4042be` | `_AgsSoundBgmStop@0` |
//! | `0x42` | `0x4042c9` | `_AgsSoundWavePlayFile@8` with `"se%03d.wav"` |
//! | `0x4a` | `0x40422c` | `0x405589`: copy a 24-byte record into the script table slot `op1` (limit 30) |
//! | `0x50` | `0x404340` | `0x402c9f`: territory create/change (operand meaning open) |
//! | `0x51` | `0x4043c5` | `0x402c9f` variant that reuses the previous operand |
//! | `0x52` | `0x404415` | `0x405fec` → `_AgsSpriteCreatFile@16` + `_AgsSpritePossSet@12` (draw) |
//! | `0x53` | `0x40454e` | `0x405fec` variant with one value |
//! | `0x30`,`0x32`,`0x35`,`0x81` | `0x403d7c`… | `0x405d08` → `_AgsSpriteCreatFile@16` (load a sprite from a name) |
//!
//! Operand tags are the value dispatcher at `0x40562d` (byte map `0x405c57`,
//! handler table `0x405c3b`):
//!
//! * `0x01` — "absent": the instruction substitutes its own default;
//! * `0x04` — u16 index into the task's string table (`0x405b6b`, bound
//!   `ctx->0x28`, base `ctx->0x34`; the table is filled at `0x4028a0`);
//! * `0x10` — u32 immediate (`0x405b1e`);
//! * `0x20`/`0x22` and `0x80`/`0x82` — variable slot, optionally indexed
//!   (`0x40596c`, `0x40570c`; `0x22`/`0x82` add `value * 4` to the slot);
//! * `0x40` — selector byte plus a following u32 (branch target).
//!
//! Opcodes whose handler was read but whose operands cannot be settled from the
//! code alone (`0x0a` comparison form, `0x38` script-call convention) fail
//! with a named error that carries the opcode, the instruction ordinal and the
//! pc. Nothing is skipped silently: opcodes whose control flow is known but
//! whose effect is not are recorded in [`Machine::unmapped`] instead.

use std::collections::BTreeMap;

use anyhow::{Context, Result, bail, ensure};
use crysirror_core::service::HostServices;
use crysirror_core::state::{ClientId, Command};

use crate::archive::{Mount, Script};
use crate::syscalls::{self, DrawCall};

/// Why the machine handed control back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VmYield {
    /// `0x07` reached: the script waits for this many milliseconds.
    Wait { ms: u32 },
    /// The script ran off its code section or returned from the top frame.
    Halting,
    /// The per-call instruction budget ran out; call again to continue.
    Budget,
}

/// An opcode whose *advance* is established but whose effect is not.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unmapped {
    pub pc: usize,
    pub opcode: u8,
    pub unit: u32,
    pub detail: String,
}

/// One operand after tag resolution.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Operand {
    /// `0x10`: an immediate.
    Immediate(u32),
    /// `0x01`: absent, the instruction substitutes its default.
    Absent,
    /// `0x20`/`0x80`: a variable slot.
    Variable(u32),
    /// `0x04`: an index into the string table.
    Text(u32),
    /// `0x40`: a selector byte; the following u32 is the branch target.
    Selector(u8),
}

impl Operand {
    /// Value of a value-position operand; `None` for a text or selector.
    fn number(self) -> Option<u32> {
        match self {
            Self::Immediate(value) => Some(value),
            Self::Variable(index) => Some(index),
            Self::Absent | Self::Text(_) | Self::Selector(_) => None,
        }
    }
}

/// A loaded script and its mutable state.
pub struct Machine {
    script: Script,
    pc: usize,
    unit: u32,
    vars: BTreeMap<u32, u32>,
    /// Script table slots written by `0x4a` (native limit 30).
    slots: BTreeMap<u32, String>,
    /// Sprite names loaded by `0x30`/`0x32`/`0x35`/`0x81`.
    loaded: Vec<String>,
    /// Completed draws, in order.
    draws: Vec<DrawCall>,
    /// Opcodes executed with a known advance and an unmapped effect.
    unmapped: Vec<Unmapped>,
    stack: Vec<usize>,
    halted: bool,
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
            script,
            pc: 0,
            unit: 0,
            vars: BTreeMap::new(),
            slots: BTreeMap::new(),
            loaded: Vec::new(),
            draws: Vec::new(),
            unmapped: Vec::new(),
            stack: Vec::new(),
            halted: false,
        })
    }

    pub fn script(&self) -> &Script {
        &self.script
    }

    pub fn pc(&self) -> usize {
        self.pc
    }

    /// Instruction ordinal reached so far.
    pub fn unit(&self) -> u32 {
        self.unit
    }

    pub fn draws(&self) -> &[DrawCall] {
        &self.draws
    }

    pub fn unmapped(&self) -> &[Unmapped] {
        &self.unmapped
    }

    pub fn loaded(&self) -> &[String] {
        &self.loaded
    }

    pub fn slots(&self) -> &BTreeMap<u32, String> {
        &self.slots
    }

    pub fn vars(&self) -> &BTreeMap<u32, u32> {
        &self.vars
    }

    /// Run up to `budget` instructions or until a wait/halt.
    ///
    /// Draws are prepared through the shared decoder and submitted to `host`
    /// as one `PutVisual` each, so a recording host sees the same commands a
    /// real host would.
    pub fn run(
        &mut self,
        host: &mut dyn HostServices,
        client: ClientId,
        mount: &Mount,
        budget: u32,
    ) -> Result<VmYield> {
        ensure!(!self.halted, "script already halted");
        for _ in 0..budget {
            if self.pc >= self.script.code.len() {
                self.halted = true;
                return Ok(VmYield::Halting);
            }
            let start = self.pc;
            let opcode = self.script.code[start];
            let unit = self.unit;
            // Operand reading starts just past the opcode byte.
            self.pc = start + 1;
            match opcode {
                // Pure advance: the handler jumps straight to the next one.
                0x05 | 0x06 | 0x01 => {}
                0x04 => match self.stack.pop() {
                    Some(target) => {
                        self.pc = target;
                    }
                    None => {
                        self.halted = true;
                        self.unit += 1;
                        return Ok(VmYield::Halting);
                    }
                },
                0x02 | 0x0b => {
                    let target = self.read_u32()? as usize;
                    self.jump(target, unit, opcode)?;
                }
                0x03 => {
                    let target = self.read_u32()? as usize;
                    let resume = self.pc;
                    self.stack.push(resume);
                    self.jump(target, unit, opcode)?;
                }
                0x07 => {
                    let value = self.operand(unit, opcode)?;
                    let ms = value.number().unwrap_or(0);
                    self.unit += 1;
                    return Ok(VmYield::Wait { ms });
                }
                0x20 => {
                    let destination = self.operand(unit, opcode)?;
                    let source = self.operand(unit, opcode)?;
                    let index = match destination {
                        Operand::Variable(index) => index,
                        other => bail!(
                            "opcode 0x20 at unit {unit} (pc {start:#06x}) stores into {other:?}, \
                             which is not a variable slot; the native handler only accepts one"
                        ),
                    };
                    let value = source.number().with_context(|| {
                        format!(
                            "opcode 0x20 at unit {unit} (pc {start:#06x}): source is not a number"
                        )
                    })?;
                    self.vars.insert(index, value);
                }
                0x4a => {
                    let slot = self.operand(unit, opcode)?;
                    let text = self.operand(unit, opcode)?;
                    let slot = match slot {
                        Operand::Immediate(index) => index,
                        other => bail!(
                            "opcode 0x4a at unit {unit} (pc {start:#06x}) uses {other:?} as a \
                             script-table slot; the native handler requires an immediate"
                        ),
                    };
                    let index = match text {
                        Operand::Text(index) => index,
                        other => bail!(
                            "opcode 0x4a at unit {unit} (pc {start:#06x}) uses {other:?} as a \
                             script name; the native handler requires a string reference"
                        ),
                    };
                    ensure!(
                        slot < 30,
                        "opcode 0x4a at unit {unit} (pc {start:#06x}) writes script slot {slot}; \
                         the native table holds 30 entries"
                    );
                    let name = self
                        .script
                        .text(index)
                        .with_context(|| format!("script string {index} is outside the heap"))?;
                    self.slots.insert(slot, name);
                }
                0x40 => {
                    // `_AgsSoundBgmPlay@4` takes a track number, not a name; no
                    // asset path can be derived from it, so the call is
                    // recorded instead of inventing one.
                    let track = self.number_operand(unit, opcode, -1)?;
                    self.unmapped.push(Unmapped {
                        pc: start,
                        opcode,
                        unit,
                        detail: format!("bgm play: track {track} (asset resolution unknown)"),
                    });
                }
                // Profile convention: BGM is channel 0 and sound effects are
                // channel 1; the native mixer's channel ids were not mapped.
                0x41 => host.submit(client, &[Command::StopAudio { channel: 0 }])?,
                0x42 => {
                    let number = self.number_operand(unit, opcode, 0)?;
                    let asset = format!("se{number:03}.wav");
                    host.submit(
                        client,
                        &[Command::PlayAudio {
                            channel: 1,
                            voice: audio_voice(&asset, false)?,
                        }],
                    )?;
                }
                0x30 | 0x32 | 0x35 | 0x81 => {
                    let name = self.text_operand(unit, opcode)?;
                    self.loaded.push(name);
                }
                0x52 | 0x53 => {
                    let asset = self.text_operand(unit, opcode)?;
                    let count = if opcode == 0x52 { 3 } else { 1 };
                    let mut args = [0i32; 3];
                    for slot in args.iter_mut().take(count) {
                        let value = self.operand(unit, opcode)?;
                        *slot = value.number().unwrap_or(0) as i32;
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
                0x50 | 0x51 => {
                    // Control flow is certain (two operands, then the territory
                    // helper); the helper's operand meaning is not.
                    let detail = if opcode == 0x50 {
                        let first = self.operand(unit, opcode)?;
                        let second = self.operand(unit, opcode)?;
                        let name = match first {
                            Operand::Text(index) => self
                                .script
                                .text(index)
                                .unwrap_or_else(|| format!("<string {index} out of heap>")),
                            other => format!("{other:?}"),
                        };
                        format!("territory set: name {name} value {second:?}")
                    } else {
                        "territory set: reuses the previous operand".to_string()
                    };
                    self.unmapped.push(Unmapped {
                        pc: start,
                        opcode,
                        unit,
                        detail,
                    });
                }
                0x0a => bail!(
                    "opcode 0x0a at unit {unit} (pc {start:#06x}) is a conditional branch whose \
                     operand form is not established: the handler at 0x403370 compares either two \
                     label selectors or an immediate against a 0..=5 operator, and the bytes here \
                     fit neither, so the machine refuses to guess"
                ),
                0x38 | 0x39 => bail!(
                    "opcode {opcode:#04x} at unit {unit} (pc {start:#06x}) calls another script \
                     (handler at {:#06x} → 0x402334); its two operands are read inconsistently by \
                     the callee (a slot index is dereferenced as a name pointer), so the calling \
                     convention is not established",
                    if opcode == 0x38 { 0x4040dc } else { 0x4041e8 }
                ),
                other => bail!(
                    "opcode {other:#04x} at unit {unit} (pc {start:#06x}) has no established \
                     native semantics in this profile"
                ),
            }
            self.unit += 1;
        }
        Ok(VmYield::Budget)
    }

    fn jump(&mut self, target: usize, unit: u32, opcode: u8) -> Result<()> {
        ensure!(
            target < self.script.code.len(),
            "opcode {opcode:#04x} at unit {unit} jumps to {target:#x} past the \
             {} byte code section",
            self.script.code.len()
        );
        self.pc = target;
        Ok(())
    }

    fn read_u32(&mut self) -> Result<u32> {
        let bytes = self
            .script
            .code
            .get(self.pc..self.pc + 4)
            .context("branch target runs past the code section")?;
        self.pc += 4;
        Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    fn read_u16(&mut self) -> Result<u16> {
        let bytes = self
            .script
            .code
            .get(self.pc..self.pc + 2)
            .context("operand runs past the code section")?;
        self.pc += 2;
        Ok(u16::from_le_bytes([bytes[0], bytes[1]]))
    }

    fn read_byte(&mut self) -> Result<u8> {
        let byte = *self
            .script
            .code
            .get(self.pc)
            .context("operand byte runs past the code section")?;
        self.pc += 1;
        Ok(byte)
    }

    /// Resolve one tagged operand at `pc`.
    fn operand(&mut self, unit: u32, opcode: u8) -> Result<Operand> {
        let at = self.pc;
        let tag = self.read_byte()?;
        match tag {
            0x10 => Ok(Operand::Immediate(self.read_u32()?)),
            0x01 => Ok(Operand::Absent),
            0x04 => Ok(Operand::Text(u32::from(self.read_u16()?))),
            0x20 | 0x80 => {
                let raw = self.read_u16()?;
                Ok(Operand::Variable(bank(raw)))
            }
            0x22 | 0x82 => {
                let raw = self.read_u16()?;
                let base = bank(raw);
                let index = self.operand(unit, opcode)?;
                let index = index.number().with_context(|| {
                    format!(
                        "opcode {opcode:#04x} at unit {unit} (pc {at:#06x}) indexes a variable \
                         with a non-numeric operand"
                    )
                })?;
                Ok(Operand::Variable(base.saturating_add(index)))
            }
            0x40 => Ok(Operand::Selector(self.read_byte()?)),
            other => bail!(
                "opcode {opcode:#04x} at unit {unit} (pc {at:#06x}) uses value tag {other:#04x}; \
                 the native value dispatcher rejects it"
            ),
        }
    }

    fn number_operand(&mut self, unit: u32, opcode: u8, absent: i32) -> Result<i32> {
        match self.operand(unit, opcode)? {
            Operand::Absent => Ok(absent),
            other => match other.number() {
                Some(value) => Ok(value as i32),
                None => {
                    bail!("opcode {opcode:#04x} at unit {unit} expected a number, found {other:?}")
                }
            },
        }
    }

    fn text_operand(&mut self, unit: u32, opcode: u8) -> Result<String> {
        let index = match self.operand(unit, opcode)? {
            Operand::Text(index) => index,
            other => bail!(
                "opcode {opcode:#04x} at unit {unit} expected a string reference, found {other:?}"
            ),
        };
        self.script
            .text(index)
            .with_context(|| format!("script string {index} is outside the heap"))
    }
}

/// Variable banks stay separate so `0x8000`/`0x4000` slots cannot collide with
/// the plain bank (`0x40596c` and `0x40570c` select three different bases).
fn bank(raw: u16) -> u32 {
    let index = u32::from(raw & 0x3fff);
    match raw & 0xc000 {
        0x8000 => index | 0x8000_0000,
        0x4000 => index | 0x4000_0000,
        _ => index,
    }
}

fn audio_voice(name: &str, looping: bool) -> Result<crysirror_core::state::AudioVoice> {
    Ok(crysirror_core::state::AudioVoice {
        asset: crate::archive::asset_path(name)?,
        looping,
        gain_milli: 1000,
    })
}
