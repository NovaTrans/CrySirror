// Copyright (c) 2026 CrySirror contributors. MIT; see LICENSE.
//! Tick skeleton: one admitted [`Machine::step`] is one self-posted `WM_TIMER`.
//!
//! The original host function at RVA `0x44d50` never calls the simulation
//! directly. Its pump accumulates `QueryPerformanceCounter` seconds and, when
//! the accumulator reaches 1/60 s, resets it and posts the tick itself with
//! `SendMessageW(hwnd, 0x113 /* WM_TIMER */, 1, 0)` at RVA `0x4508b`. The same
//! program also arms `SetTimer(hwnd, 1, 16, NULL)` (`push 0x10` at `0x44cef`,
//! call at `0x44cf4`), so 16 ms is its own tick period.
//!
//! Frame admission belongs to the host (`crysirror-host` owns the clock), which
//! is why the machine asks for the next deadline instead of sleeping: one
//! admitted step advances the program exactly once, and the step returns
//! [`VmYield::WaitUntil`] with the 16 ms deadline. The rule, story and render
//! stages are trait slots that later leaves fill; this leaf only fixes the
//! order (input poll first, as the tick handler reads it before anything else)
//! and the pacing arithmetic.

use crate::input::{InputMap, SampledInput};
use anyhow::{bail, Context, Result};
use crysirror_core::service::{HostServices, InputFrame};
use crysirror_core::vm::VmYield;

/// Tick period of the original program, in seconds.
///
/// The pump compares its accumulator against the IEEE-754 double
/// `0x3f91111111111111` (`= 1/60`) at RVA `0x76ad8` (`comisd` at `0x45065`,
/// `jb` skip at `0x45073`) and resets the accumulator when it posts the tick
/// (`xorps` at `0x45082`, store at `0x45085`).
pub const TICK_SECONDS: f64 = 1.0 / 60.0;

/// Deadline handed back to the host after an admitted tick, in milliseconds.
///
/// `VmYield::WaitUntil` speaks a millisecond clock while the native period is
/// 16.67 ms; the program's own timer is armed with 16 (`SetTimer` uElapse
/// `0x10` at RVA `0x44cef`), which is the value used here.
pub const TICK_INTERVAL_MS: u64 = 16;

/// Machine snapshot magic; a foreign blob fails before any section parses.
const SNAPSHOT_MAGIC: [u8; 8] = *b"PRISMTIC";
/// Machine snapshot layout version.
const SNAPSHOT_SCHEMA: u32 = 1;
/// Magic, schema, tick ordinal and the stage-section length.
const SNAPSHOT_HEADER_BYTES: usize = 24;

/// Converts a `QueryPerformanceCounter` delta to seconds the way the original
/// pump does.
///
/// The two 32-bit halves of each counter are subtracted as one 64-bit value
/// (`sub`/`sbb` at RVA `0x4500e`–`0x4501e`), delta and frequency both go
/// through the CRT u64-to-double helper at RVA `0x4a610` (`0x45025`, `0x4503e`)
/// and the results are divided (`divsd` at `0x45049`). There is no clamp in the
/// original: the accumulated sum is compared against [`TICK_SECONDS`] each pass.
///
/// `None` means the host reported a zero frequency. The original can only call
/// this with `QueryPerformanceFrequency` output, which is never zero, so a zero
/// here is a host contract violation rather than an infinite frame rate.
pub fn qpc_delta_to_secs(delta: u64, frequency: u64) -> Option<f64> {
    (frequency != 0).then(|| delta as f64 / frequency as f64)
}

/// One dispatched tick.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tick {
    /// Admission counter since boot; also the native tick ordinal.
    pub index: u64,
    /// Host clock at admission.
    pub now_ms: u64,
}

/// The stages one tick runs, in the order the native tick handler reaches them.
/// Every method is a slot for a later leaf; the defaults do nothing.
///
/// The stage methods take no host: a stage that must submit a frame, write a
/// save slot or lay out text does that work in the adapter's `step`, which
/// holds the host and runs the host-facing part of the same stage right after
/// the machine admitted the tick. The order above is what the hooks fix.
pub trait TickHooks {
    /// Input poll (RVA `0x25b20`, `0x448a0`); runs before everything else.
    fn poll_input(&mut self, _input: &SampledInput) -> Result<()> {
        Ok(())
    }
    /// Day counters, record cooldowns, the 60 s autosave deadline (08.8).
    fn advance_rules(&mut self, _tick: &Tick) -> Result<()> {
        Ok(())
    }
    /// Scene display and the wait-for-input yields (08.9).
    fn advance_story(&mut self, _tick: &Tick) -> Result<()> {
        Ok(())
    }
    /// Frame submission through the shared scene commands (08.6).
    fn draw(&mut self, _tick: &Tick) -> Result<()> {
        Ok(())
    }
    /// The stage's own port section, carried verbatim inside
    /// [`Machine::snapshot`]. Empty means the stage holds nothing a snapshot
    /// must carry.
    fn snapshot(&self) -> Vec<u8> {
        Vec::new()
    }
    /// Replace the stage state from its port section, after every check passed.
    /// A stage that carries no section refuses a non-empty one instead of
    /// ignoring bytes it does not understand.
    fn restore(&mut self, bytes: &[u8]) -> Result<()> {
        if bytes.is_empty() {
            Ok(())
        } else {
            bail!(
                "this stage carries no port section: refusing {} unexpected bytes",
                bytes.len()
            )
        }
    }
}

/// Stand-in for a machine whose stages are not connected yet.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NoHooks;

impl TickHooks for NoHooks {}

/// The program's tick loop over host-provided input and clock.
#[derive(Debug)]
pub struct Machine<H: TickHooks = NoHooks> {
    input: InputMap,
    hooks: H,
    ticks: u64,
}

impl<H: TickHooks> Machine<H> {
    /// Boot state: no tick admitted, no key latch set.
    pub fn new(hooks: H) -> Self {
        Self { input: InputMap::new(), hooks, ticks: 0 }
    }

    /// The stage slots, for inspection by the owner of the machine.
    pub fn hooks(&self) -> &H {
        &self.hooks
    }

    /// The stage slots, for the owner's state transitions: a validated
    /// restore, or a day advance the host drives at a screen boundary.
    pub fn hooks_mut(&mut self) -> &mut H {
        &mut self.hooks
    }

    /// Ticks admitted since boot.
    pub fn ticks(&self) -> u64 {
        self.ticks
    }

    /// Advances one tick. `budget` is the host's allowance for this admission:
    /// zero means the host grants no work, so nothing is dispatched and the
    /// machine stays exactly where it was.
    pub fn step(
        &mut self,
        host: &mut dyn HostServices,
        input: InputFrame,
        budget: u32,
    ) -> Result<VmYield> {
        if budget == 0 {
            return Ok(VmYield::BudgetExhausted);
        }
        let now = host.now_ms();
        let sampled = self.input.sample(&input)?;
        let tick = Tick { index: self.ticks, now_ms: now };
        self.hooks.poll_input(&sampled)?;
        self.hooks.advance_rules(&tick)?;
        self.hooks.advance_story(&tick)?;
        self.hooks.draw(&tick)?;
        self.ticks += 1;
        Ok(VmYield::WaitUntil(now.saturating_add(TICK_INTERVAL_MS)))
    }

    /// Returns to the boot state, so the same inputs dispatch the same ticks.
    pub fn reboot(&mut self) {
        self.input = InputMap::new();
        self.ticks = 0;
    }

    /// Serialises the tick ordinal and the stage section.
    ///
    /// The input latch is deliberately not carried: a press or release edge is
    /// a host fact, and restoring one would synthesize an edge the host never
    /// sent. A restored machine therefore starts with no latch, which can only
    /// drop an edge across the restore, never invent one.
    pub fn snapshot(&self) -> Result<Vec<u8>> {
        let stages = self.hooks.snapshot();
        let length = u32::try_from(stages.len()).context("stage section length")?;
        let mut out = Vec::with_capacity(SNAPSHOT_HEADER_BYTES + stages.len());
        out.extend_from_slice(&SNAPSHOT_MAGIC);
        out.extend_from_slice(&SNAPSHOT_SCHEMA.to_le_bytes());
        out.extend_from_slice(&self.ticks.to_le_bytes());
        out.extend_from_slice(&length.to_le_bytes());
        out.extend_from_slice(&stages);
        Ok(out)
    }

    /// Restores at a safepoint; the stage section is applied only after every
    /// header field and the section length validate.
    pub fn restore(&mut self, bytes: &[u8]) -> Result<()> {
        if bytes.len() < SNAPSHOT_HEADER_BYTES {
            bail!(
                "machine snapshot length {} < {SNAPSHOT_HEADER_BYTES}",
                bytes.len()
            );
        }
        if bytes[..8] != SNAPSHOT_MAGIC {
            bail!("machine snapshot magic {:?} != {:?}", &bytes[..8], SNAPSHOT_MAGIC);
        }
        let schema = u32::from_le_bytes(bytes[8..12].try_into().unwrap());
        if schema != SNAPSHOT_SCHEMA {
            bail!("machine snapshot schema {schema} != {SNAPSHOT_SCHEMA}");
        }
        let ticks = u64::from_le_bytes(bytes[12..20].try_into().unwrap());
        let length = u32::from_le_bytes(bytes[20..24].try_into().unwrap()) as usize;
        if bytes.len() != SNAPSHOT_HEADER_BYTES + length {
            bail!(
                "machine snapshot length {} != {} (stage section {length})",
                bytes.len(),
                SNAPSHOT_HEADER_BYTES + length
            );
        }
        self.hooks.restore(&bytes[SNAPSHOT_HEADER_BYTES..])?;
        self.ticks = ticks;
        Ok(())
    }
}
