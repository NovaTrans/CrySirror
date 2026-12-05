// SPDX-License-Identifier: MIT
//! Bishop script execution: the `boot.lua` start-up sequence on the shared
//! `crysirror_lua` VM, then the native BSXScript record machine.
//!
//! ## Start-up order (census E21-5, E27-6)
//!
//! 1. `data/embed.bsa` is mounted and its one entry, `boot.lua` (1,237 B of
//!    UTF-8 Lua source), runs. It seeds `math.randomseed( os.time() )`,
//!    declares the key constants, `split`, and the `CommonData`/`PrivateData`
//!    store/restore helpers, and asks the engine to load six system units
//!    through `LoadExScript`.
//! 2. `data/bsxx.dat` supplies the scene flow (`bishop-bsx-3.3`). The stream is
//!    native bytecode, so it is executed here and never by a Lua chunk loader.
//!
//! The Lua half is not a second interpreter: it is the shared
//! [`crysirror_lua::Lua`] VM, opened in the dialect the profile constant names
//! ([`DIALECT`], `Dialect::Lua51`: `boot.lua` is Lua 5.1 source). The native
//! half stays here because BSXScript is not a Lua format at all — none of the
//! shared front ends (`lua51`, `luajit`, `chunk`, `compile`) accepts it, and a
//! Lua chunk loader is never asked to.
//!
//! ## What the record machine knows
//!
//! The census froze the *form* of a materialised record, not its semantics
//! (E21-7, E22-2, E27-3):
//!
//! | Offset | Field |
//! | --- | --- |
//! | 0x00 | `u32` opcode |
//! | 0x04 | `u32` native target (op `0x231` adds the image base recorded in the runtime tables) |
//! | 0x08 | `u32` argument pointer |
//! | 0x0C, 0x20, 0x34 | three 0x14-byte slots: `kind` @+0 (0x8C/0x8D variable, 0x8F continuation, 0x90 immediate, 0x91), `ref_a` @+4, `ref_b` @+8, `reloc` @+0xC, `width` @+0xD (8/16/32/64), `u16` @+0xE, `addend` @+0x10 |
//!
//! Opcodes `0x00..=0x39`, `0x3A`, `0x3B..=0x4F`, `0x50`, `0x51..=0x5A`,
//! `0x5C..=0x5F`, `0x60`, `0x61`, `0x65`, `0x66`, `0x231`, `0x232`, `0x233`
//! reach an engine handler (four jump tables plus a comparison chain); their
//! effects are undecoded. `0x231`/`0x60` are the two native-call forms: the
//! dispatcher proves `target = [rec+4] + base` and `args = rec+8` for `0x231`,
//! and the static stream carries the same call as `0x60` with
//! `slot0.kind = 0x90`, `target = slot0.addend + base` (3,382 records, 580
//! distinct targets).
//!
//! This machine decodes that form exactly and refuses to guess an effect: every
//! record fails by name with its program counter, and the native-call records
//! fail with their target. `SATD-bishop-opcodes` and `SATD-bishop-native-calls`
//! track the gap; `SATD-bishop-script-registry` tracks the `LoadExScript` units,
//! whose bodies are not in the shipped `data/` at all.

use crate::script::{CODE_CHUNK, open_script_pack};
use anyhow::{Context, Result, bail, ensure};
use crysirror_core::{
    path::{Mount, VfsPath},
    service::{AssetReader, HostServices, InputFrame, MemoryAssetReader},
    state::ClientId,
    vm::VmYield,
};
use crysirror_lua::{Dialect, Lua, Value};
use crysirror_resource::{DecodeContext, FormatRegistry, read_all};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// The script container profile this machine executes.
pub const PROFILE: &str = "bishop-bsx-3.3";
/// Lua dialect of `boot.lua` (profile constant, `docs/native-api/bishop.md`:
/// Lua 5.1 source, `string.gmatch`/`#`/`math.randomseed` usage).
pub const DIALECT: Dialect = Dialect::Lua51;
/// The boot volume, asset-root relative: `data/embed.bsa` holds `boot.lua`.
pub const BOOT_ARCHIVE: &str = "data/embed.bsa";
/// The one entry of the boot volume.
pub const BOOT_SCRIPT: &str = "boot.lua";
/// The compiled scene flow.
pub const SCRIPT_PACK: &str = "data/bsxx.dat";
/// Native canvas extent (`bsxx.cfg`: `width = 1024`, `height = 768`).
pub const CANVAS: [u32; 2] = [1024, 768];

/// A frame boundary between the boot script and the scene flow.
const FRAME_MS: u64 = 16;
const LOAD_EXSCRIPT: u32 = 0;
const OUTPUT_DATA: u32 = 1;
const INPUT_DATA: u32 = 2;
/// The shared VM reports exhausted instruction budget as an error; the adapter
/// turns it into [`VmYield::BudgetExhausted`] so the host keeps the tick.
const BUDGET_ERROR: &str = "instruction budget exhausted";

/// Machine configuration. Serialised from a client spec, so unknown keys are
/// refused rather than ignored.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// BSA volumes in mount order, asset-root relative. The boot volume
    /// `data/embed.bsa` must be listed: it carries `boot.lua`.
    pub archives: Vec<String>,
    /// Native canvas extent.
    pub canvas: [u32; 2],
}

impl Config {
    pub fn validate(&self) -> Result<()> {
        ensure!(!self.archives.is_empty(), "Bishop archive list is empty");
        for archive in &self.archives {
            let path = VfsPath::new(Mount::Asset, archive)?;
            ensure!(
                path.relative() == archive,
                "Bishop archive path `{archive}` is not canonical"
            );
        }
        ensure!(
            self.archives.iter().any(|archive| archive == BOOT_ARCHIVE),
            "Bishop archive list must carry the boot volume `{BOOT_ARCHIVE}`"
        );
        ensure!(
            self.canvas.iter().all(|axis| (1..=8192).contains(axis)),
            "Bishop canvas dimensions {:?} are out of range",
            self.canvas
        );
        Ok(())
    }
}

/// The native record machine over the shared Lua VM.
///
/// Nothing runs in [`Machine::new`]: the first [`Machine::step`] mounts the boot
/// volume through the shared `FormatRegistry`, runs `boot.lua` in [`DIALECT`],
/// and opens the script pack, so two boots of the same inputs reach the same
/// state.
pub struct Machine {
    client: ClientId,
    config: Config,
    lua: Lua,
    /// `LoadExScript` requests in call order.
    chain: Vec<String>,
    pack: Option<Arc<crate::script::ScriptPack>>,
    pc: usize,
    booted: bool,
    halted: bool,
}

impl Machine {
    pub fn new(client: ClientId, config: Config) -> Result<Self> {
        config.validate()?;
        let mut lua = Lua::with_dialect(DIALECT);
        for (id, name) in [
            (LOAD_EXSCRIPT, "LoadExScript"),
            (OUTPUT_DATA, "OutputData"),
            (INPUT_DATA, "InputData"),
        ] {
            let function = lua.host_function(id);
            lua.set_global(name, function)?;
        }
        Ok(Self {
            client,
            config,
            lua,
            chain: Vec::new(),
            pack: None,
            pc: 0,
            booted: false,
            halted: false,
        })
    }

    /// The dialect the scripts ran in.
    pub fn dialect(&self) -> Dialect {
        self.lua.dialect
    }

    /// A global of the running VM, for evidence and diagnostics.
    pub fn global(&self, name: &str) -> Value {
        self.lua.global(name)
    }

    /// The `LoadExScript` unit requests the boot script made, in call order.
    pub fn boot_chain(&self) -> &[String] {
        &self.chain
    }

    /// Byte offset of the next scene record inside the pack's `code` region.
    pub fn pc(&self) -> usize {
        self.pc
    }

    pub fn halted(&self) -> bool {
        self.halted
    }

    /// The configuration in force.
    pub fn config(&self) -> &Config {
        &self.config
    }

    /// Advances one owner tick.
    ///
    /// `budget` is the instruction allowance: it becomes the shared VM's
    /// per-call instruction budget for `boot.lua`, and admission for the scene
    /// records. Exhaustion is a yield, not an error.
    pub fn step(
        &mut self,
        host: &mut dyn HostServices,
        input: InputFrame,
        budget: u32,
    ) -> Result<VmYield> {
        // Input reaches the record machine with its input instructions (02.5).
        let _ = input;
        if self.halted {
            return Ok(VmYield::Halted);
        }
        let budget = u64::from(budget);
        if !self.booted {
            if let Some(yielded) = self.boot(host, budget)? {
                return Ok(yielded);
            }
            return Ok(VmYield::WaitUntil(host.now_ms() + FRAME_MS));
        }
        let Some(pack) = self.pack.clone() else {
            self.halted = true;
            return Ok(VmYield::Halted);
        };
        let code = pack.chunk(CODE_CHUNK).unwrap_or(&[]);
        if self.pc >= code.len() {
            self.halted = true;
            return Ok(VmYield::Halted);
        }
        if budget == 0 {
            return Ok(VmYield::BudgetExhausted);
        }
        let record = Record::decode(code, self.pc)?;
        record.execute(self.pc)
    }

    /// Mounts the boot volume and runs the start-up script, then opens the
    /// script pack. `Some` reports a yield raised while booting.
    fn boot(&mut self, host: &mut dyn HostServices, budget: u64) -> Result<Option<VmYield>> {
        let volume = self.read_asset(host, BOOT_ARCHIVE)?;
        let script = open_boot_script(self.client, volume)?;
        let name = format!("{BOOT_ARCHIVE}:{BOOT_SCRIPT}");
        let chunk = self.lua.load_any(&script, &name).with_context(|| {
            format!("Bishop boot script `{name}` is not a {PROFILE} Lua chunk")
        })?;
        let run = {
            let Machine { lua, chain, .. } = self;
            lua.budget = budget;
            let mut bridge = Bridge { chain };
            lua.call(&chunk, Vec::new(), &mut bridge)
        };
        if let Err(error) = run {
            if exhausted(&error) {
                return Ok(Some(VmYield::BudgetExhausted));
            }
            return Err(error.context(format!("Bishop boot script `{name}`")));
        }
        let pack = self.read_asset(host, SCRIPT_PACK)?;
        let pack = open_script_pack(&pack)
            .with_context(|| format!("Bishop script pack `{SCRIPT_PACK}`"))?;
        self.pack = Some(Arc::new(pack));
        self.pc = 0;
        self.booted = true;
        Ok(None)
    }

    fn read_asset(&self, host: &mut dyn HostServices, name: &str) -> Result<Vec<u8>> {
        let path = VfsPath::new(Mount::Asset, name)?;
        host.read(self.client, &path)
            .with_context(|| format!("Bishop asset `{name}`"))
    }
}

/// Opens the boot volume through the shared format registry and reads its
/// `boot.lua` entry. The volume is small (1,274 B in the sample); large volumes
/// stay with ranged readers.
fn open_boot_script(client: ClientId, volume: Vec<u8>) -> Result<Vec<u8>> {
    let mut registry = FormatRegistry::default();
    crate::archive::register_formats(&mut registry)?;
    let context = DecodeContext::new(client);
    let source: Arc<dyn AssetReader> = Arc::new(MemoryAssetReader(Arc::from(volume)));
    let (_, archive) = registry.open(source, Some(crate::archive::FORMAT_ID), &context)?;
    let entry = archive.resolve(BOOT_SCRIPT).with_context(|| {
        format!("Bishop boot volume `{BOOT_ARCHIVE}` has no `{BOOT_SCRIPT}` entry")
    })?;
    let reader = archive.open(entry, &context)?;
    read_all(reader.as_ref(), context.limits.max_entry_size)
}

/// The shared VM's budget error, mapped to a yield.
fn exhausted(error: &anyhow::Error) -> bool {
    error
        .chain()
        .any(|cause| cause.to_string().contains(BUDGET_ERROR))
}

/// Lua host bindings the boot script reaches.
struct Bridge<'a> {
    chain: &'a mut Vec<String>,
}

impl crysirror_lua::Host for Bridge<'_> {
    fn call(&mut self, _lua: &mut Lua, id: u32, args: Vec<Value>) -> Result<Vec<Value>> {
        match id {
            LOAD_EXSCRIPT => {
                let Some(Value::Str(name)) = args.first() else {
                    bail!("Bishop LoadExScript expects a unit name string");
                };
                let name = String::from_utf8_lossy(name).into_owned();
                self.chain.push(name.clone());
                // `boot.lua` requests ScrollBar, CHInfoWindow, territory,
                // training, day_result and check_achievement; none of those unit
                // bodies are in the shipped `data/` (not in any `.bsa`, not in
                // `data/bsxx.dat`), so the engine's own registry is the only
                // source and it is not readable. Returning nil would report a
                // load that never happened.
                bail!(
                    "Bishop LoadExScript unit `{name}` has no readable body: the engine registry is not in `data/` (SATD-bishop-script-registry)"
                )
            }
            OUTPUT_DATA => bail!("Bishop OutputData has no native contract yet (SATD-bishop-save)"),
            INPUT_DATA => bail!("Bishop InputData has no native contract yet (SATD-bishop-save)"),
            other => bail!("unknown Bishop Lua host function id {other}"),
        }
    }
}

/// A materialised BSXScript record, in the census form.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Record {
    pub op: u32,
    /// `u32` @0x04: native target for op `0x231`.
    pub target: u32,
    /// `u32` @0x08: argument pointer.
    pub args: u32,
    pub slots: [Slot; 3],
}

/// One 0x14-byte operand slot.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Slot {
    pub kind: u32,
    pub ref_a: u32,
    pub ref_b: u32,
    pub reloc: bool,
    /// 8, 16, 32 or 64 bits.
    pub width: u8,
    pub addend: u32,
}

pub(crate) const RECORD_LEN: usize = 0x48;
const SLOT_LEN: usize = 0x14;
const SLOT_AT: usize = 0x0C;
const NATIVE_CALL: u32 = 0x231;
const NATIVE_CALL_IMMEDIATE: u32 = 0x60;
const KIND_IMMEDIATE: u32 = 0x90;
const KIND_VARIABLE: [u32; 2] = [0x8C, 0x8D];

impl Record {
    /// Decodes one record at `pc`. Truncated records and operand widths outside
    /// 8/16/32/64 bits fail by name.
    pub(crate) fn decode(code: &[u8], pc: usize) -> Result<Self> {
        let rest = code.get(pc..).context("Bishop record offset")?;
        ensure!(
            rest.len() >= RECORD_LEN,
            "Bishop script pc 0x{pc:x}: truncated record (0x{:x} of 0x{RECORD_LEN:x} bytes)",
            rest.len()
        );
        let mut slots = [Slot::default(); 3];
        for (index, slot) in slots.iter_mut().enumerate() {
            let at = SLOT_AT + index * SLOT_LEN;
            let width = rest[at + 0x0D];
            ensure!(
                matches!(width, 8 | 16 | 32 | 64),
                "Bishop script pc 0x{pc:x}: slot {index} operand width {width} is not 8, 16, 32 or 64 bits"
            );
            *slot = Slot {
                kind: u32::from_le_bytes(rest[at..at + 4].try_into()?),
                ref_a: u32::from_le_bytes(rest[at + 4..at + 8].try_into()?),
                ref_b: u32::from_le_bytes(rest[at + 8..at + 0x0C].try_into()?),
                reloc: rest[at + 0x0C] != 0,
                width,
                addend: u32::from_le_bytes(rest[at + 0x10..at + 0x14].try_into()?),
            };
        }
        Ok(Self {
            op: u32::from_le_bytes(rest[..4].try_into()?),
            target: u32::from_le_bytes(rest[4..8].try_into()?),
            args: u32::from_le_bytes(rest[8..0x0C].try_into()?),
            slots,
        })
    }

    /// Refuses to invent an effect. Every record fails with its program
    /// counter; the native-call forms also name their target.
    fn execute(&self, pc: usize) -> Result<VmYield> {
        match self.op {
            NATIVE_CALL => bail!(
                "Bishop script pc 0x{pc:x}: native call 0x{:08x} (args @0x{:x}) is not bound (SATD-bishop-native-calls)",
                self.target,
                self.args
            ),
            NATIVE_CALL_IMMEDIATE => {
                let slot = self.slots[0];
                if slot.kind == KIND_IMMEDIATE {
                    bail!(
                        "Bishop script pc 0x{pc:x}: native call 0x{:08x} is not bound (SATD-bishop-native-calls)",
                        slot.addend
                    )
                }
                if KIND_VARIABLE.contains(&slot.kind) {
                    bail!(
                        "Bishop script pc 0x{pc:x}: native call through variable slot 0x{:x} has no static target (SATD-bishop-native-calls)",
                        slot.ref_a
                    )
                }
                bail!(
                    "Bishop script pc 0x{pc:x}: native call slot kind 0x{:x} is not a census form (SATD-bishop-native-calls)",
                    slot.kind
                )
            }
            op if dispatched(op) => bail!(
                "Bishop script pc 0x{pc:x}: instruction 0x{op:02x} reaches an engine handler (census E21-6) but has no decoded semantics (SATD-bishop-opcodes)"
            ),
            op => bail!("Bishop script pc 0x{pc:x}: unknown BSXScript instruction 0x{op:x}"),
        }
    }
}

/// The opcode ranges the engine dispatches (census E21-6: tables at 0x753B90,
/// 0x753C96, 0x753D08 plus the comparison chain; 0x60/0x232 from the record
/// census E27-3/E27-4).
const DISPATCH: &[(u32, u32)] = &[
    (0x00, 0x39),
    (0x3A, 0x3A),
    (0x3B, 0x4F),
    (0x50, 0x50),
    (0x51, 0x5A),
    (0x5C, 0x5F),
    (0x60, 0x61),
    (0x65, 0x66),
    (0x231, 0x233),
];

fn dispatched(op: u32) -> bool {
    DISPATCH
        .iter()
        .any(|(low, high)| (*low..=*high).contains(&op))
}
