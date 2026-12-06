// SPDX-License-Identifier: MIT
//! The Bishop factory and its host registration (engine id `bishop`).
//!
//! The adapter is the composition root the 02.4 [`Machine`] was missing: it
//! validates the launch configuration, hands [`crysirror_core::vm::VmAdapter`]
//! calls to the machine, and registers the factory under `bishop` so
//! `crysirror-launch` can create a session from a project's client spec.
//!
//! ## What a session is
//!
//! Nothing is read at construction: [`Machine::new`] only builds the shared Lua
//! VM, binds the three host names (`LoadExScript`, `OutputData`, `InputData`)
//! and validates the configuration. The first admitted [`step`](BishopVm::step)
//! is the boot: `data/embed.bsa` is mounted through the shared
//! [`crysirror_resource::FormatRegistry`], `boot.lua` runs on the shared
//! [`crysirror_lua::Lua`] in [`DIALECT`], and `data/bsxx.dat` opens as the
//! `bishop-bsx-3.3` scenario container.
//!
//! ## What a session is not
//!
//! The retail boot does not reach gameplay, and this module says so instead of
//! pretending otherwise:
//!
//! - `boot.lua` requests six `LoadExScript` units whose bodies are in no shipped
//!   `data/` file, so the boot script stops there with the unit's name
//!   (`SATD-bishop-script-registry`).
//! - Every BSXScript record the machine decodes fails with its program counter
//!   and, for the two native-call forms, its target: the instruction effects are
//!   not recovered (`SATD-bishop-opcodes`, `SATD-bishop-native-calls`).
//! - `OutputData`/`InputData` have no native contract (`SATD-bishop-save`), so
//!   the original save cannot be produced from a session yet.
//!
//! `snapshot`/`restore` refuse by name because the shared Lua VM exposes no
//! state serialisation (`SATD-bishop-snapshot`): a snapshot that cannot restore
//! the script state would be a save file that silently loses the game.

use crate::vm::{BOOT_ARCHIVE, CANVAS, Machine, PROFILE, SCRIPT_PACK};
use anyhow::{Context, Result, ensure};
use crysirror_core::{
    Error,
    service::{HostServices, InputFrame},
    state::ClientId,
    vm::{VmAdapter, VmYield},
};
use crysirror_runtime::{AdapterRegistry, model::ClientSpec, runtime::VmFactory};
use std::sync::Arc;

/// Factory name and engine id, frozen by the domain proposal.
pub const ENGINE_ID: &str = "bishop";

/// Snapshot schema. No snapshot is produced yet (`SATD-bishop-snapshot`); the
/// identifier is reserved so a future format cannot collide with schema 1.
pub const SNAPSHOT_SCHEMA: u32 = 1;

/// The launch configuration.
///
/// It is the machine's own [`crate::vm::Config`] and not a second copy: the
/// launch plan, the factory and the machine all read the same `archives` and
/// `canvas` fields, and there is one validator for them.
pub use crate::vm::Config;

/// One Bishop client.
pub struct BishopVm {
    machine: Machine,
    /// The last failure, kept for [`diagnostics`](VmAdapter::diagnostics): the
    /// host boundary flattens the cause chain into one message.
    error: Option<String>,
}

impl BishopVm {
    /// A session that has not booted yet.
    ///
    /// The machine validates the configuration (canonical archive paths, the
    /// boot volume listed, canvas in range) before a session exists, so a
    /// misconfigured client fails here rather than on its first frame.
    pub fn new(client: ClientId, config: Config) -> Result<Self> {
        Ok(Self {
            machine: Machine::new(client, config).context("Bishop session")?,
            error: None,
        })
    }

    pub fn machine(&self) -> &Machine {
        &self.machine
    }

    /// The last failure text, if the session failed.
    pub fn last_error(&self) -> Option<&str> {
        self.error.as_deref()
    }
}

impl VmAdapter for BishopVm {
    fn engine_id(&self) -> &'static str {
        ENGINE_ID
    }

    fn snapshot_schema(&self) -> u32 {
        SNAPSHOT_SCHEMA
    }

    /// The boot script seeds helpers and requests six `LoadExScript` units
    /// before its first stop; the 1024-instruction default would stretch that
    /// over minutes at one step per frame. The host clamps this to 100_000.
    fn instruction_budget(&self) -> u32 {
        100_000
    }

    /// One owner tick on the machine.
    ///
    /// The budget is passed through unchanged: zero is an admitted tick with no
    /// instruction allowance, which the machine reports as
    /// [`VmYield::BudgetExhausted`] instead of running.
    fn step(
        &mut self,
        host: &mut dyn HostServices,
        input: InputFrame,
        instruction_budget: u32,
    ) -> crysirror_core::Result<VmYield> {
        match self.machine.step(host, input, instruction_budget) {
            Ok(yielded) => Ok(yielded),
            Err(error) => {
                let message = format!("{error:#}");
                self.error = Some(message.clone());
                Err(Error::Io(message))
            }
        }
    }

    /// Refused by name: the shared Lua VM has no state serialisation, so a
    /// snapshot could not restore the script state it claims to carry.
    fn snapshot(&self) -> crysirror_core::Result<Vec<u8>> {
        Err(Error::Unsupported(
            "Bishop snapshot: the shared Lua VM exposes no state serialisation, so a \
             snapshot could not restore the script state (SATD-bishop-snapshot)",
        ))
    }

    fn restore(&mut self, _bytes: &[u8]) -> crysirror_core::Result<()> {
        Err(Error::Unsupported(
            "Bishop restore: the shared Lua VM exposes no state serialisation \
             (SATD-bishop-snapshot)",
        ))
    }

    /// The native save is written by `OutputData`, which has no recovered
    /// contract, and the retail boot stops at `LoadExScript` before any save
    /// call (`SATD-bishop-save`). Nothing is exported rather than writing a
    /// guessed container into the user's Save mount.
    fn export_original_save(&mut self) -> crysirror_core::Result<Vec<u8>> {
        Err(Error::Unsupported(
            "Bishop original save export: OutputData has no recovered contract and the \
             boot stops at LoadExScript (SATD-bishop-save)",
        ))
    }

    fn import_original_save(&mut self, _bytes: &[u8]) -> crysirror_core::Result<()> {
        Err(Error::Unsupported(
            "Bishop original save import: InputData has no recovered contract \
             (SATD-bishop-save)",
        ))
    }

    fn diagnostics(&self) -> Vec<u8> {
        let machine = &self.machine;
        let value = serde_json::json!({
            "engine": ENGINE_ID,
            "profile": PROFILE,
            "canvas": CANVAS,
            "dialect": format!("{:?}", machine.dialect()),
            "boot_volume": BOOT_ARCHIVE,
            "script_pack": SCRIPT_PACK,
            "archives": machine.config().archives.len(),
            "boot_chain": machine.boot_chain(),
            "pc": machine.pc(),
            "halted": machine.halted(),
            "error": self.error,
        });
        serde_json::to_vec(&value).unwrap_or_default()
    }
}

/// Creates one [`BishopVm`] per client from a project's client spec.
pub struct Factory;

impl VmFactory for Factory {
    fn create(&self, client: ClientId, spec: &ClientSpec) -> Result<Box<dyn VmAdapter>> {
        ensure!(
            spec.program.is_empty(),
            "Bishop executes its native BSXScript flow; a data-VM program has nothing to run"
        );
        let config: Config = serde_json::from_value(spec.config.clone()).context("Bishop config")?;
        Ok(Box::new(BishopVm::new(client, config)?))
    }
}

/// Registers the Bishop factory. Called once per process by the launch host.
pub fn register(registry: &mut AdapterRegistry) -> Result<()> {
    registry.register(ENGINE_ID, Arc::new(Factory))?;
    Ok(())
}
