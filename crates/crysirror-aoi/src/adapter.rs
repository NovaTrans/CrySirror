//! Player factory for the Aoi `AOIEV8` executor (`vm`), `adopt` mode.
//!
//! The adapter is a thin shell: it mounts the game directory through
//! [`crate::archive::mount_archives`] (shared `aoi/vfs` reader), opens the boot
//! script and forwards [`crysirror_core::vm::VmAdapter`] calls to
//! [`crate::vm::Machine`]. Nothing here renders, mixes or decodes: draws go out
//! as `Command::PutVisual` after the shared `aoi/iph` decoder ran, and audio as
//! `Command::PlayAudio`/`StopAudio`.
//!
//! The boot path follows the native startup: `Dragon.exe`'s first task chain
//! (`0x9d32` -> `0x409d47` -> `0x409d51`) allocates the [`crate::native::TitleTask`]
//! without opening a script, and [`AoiVm::step`] drives its four-segment chain
//! one frame per call. A configuration that names the native `GameStart`
//! script (`pro.box/pro00.txt`, opened by `0x422d72`) is parked
//! ([`crate::vm::Machine::park_game_start`]) until the title menu dispatches
//! `GameStart`; any other configured script is replayed as the boot stand-in
//! and the chain starts on the step that ends it. A `GameStart` dispatch is
//! the native three-frame chain (`0x422d0e` reset, `0x422d72` opens
//! `pro.box/pro00.txt`, `0x422d62` allocates the `Office` task and frees
//! `GameStart`); the [`crate::native::OfficeTask`]
//! init draws the in-game frame and its second frame opens the numeric slot
//! script (`ev0000.box/ev0000.txt`). The first in-game text is the native
//! `MessageWnd` (`0x31`, [`crate::native::MessageTask`]): the machine holds
//! the `0x30`/`0x32`/`0x33` buffer and the confirm masks close the window and
//! resume the script. A script task running off its code section never ends
//! the session; only `_AgsexSystemEnd` or a named failure does. No sub-task
//! that has no host mapping is faked.

use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{Context, Result, ensure};
use crysirror_core::service::{HostServices, InputFrame};
use crysirror_core::state::ClientId;
use crysirror_core::vm::{VmAdapter, VmYield};
use crysirror_runtime::AdapterRegistry;
use crysirror_runtime::model::ClientSpec;
use crysirror_runtime::runtime::VmFactory;
use serde::{Deserialize, Serialize};

use crate::archive::{Mount, mount_archives};
use crate::vm::Machine;

/// Adapter id registered in [`AdapterRegistry`].
pub const ENGINE_ID: &str = "aoi";

/// Boot configuration.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// Game directory that holds the `*.vfs` archives. Read-only.
    pub root: String,
    /// BOX8 container (`0x402334` first argument). When this and `entry`
    /// name the native `GameStart` script (`native::BOOT_CONTAINER`/
    /// `BOOT_ENTRY`) the script is parked until the title menu dispatches
    /// `GameStart`; any other pair is replayed as a boot script whose halt
    /// chains the `Title` task.
    pub container: String,
    /// Entry inside that container (`0x4024b7` index 0 in the native boot).
    pub entry: String,
}

impl Config {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            !self.root.is_empty() && self.root.len() <= 1024 && !self.root.contains('\0'),
            "aoi game root"
        );
        ensure!(
            !self.container.is_empty()
                && self.container.len() <= 64
                && !self.container.contains(['/', '\\', '\0']),
            "aoi boot container"
        );
        ensure!(
            !self.entry.is_empty()
                && self.entry.len() <= 64
                && !self.entry.contains(['/', '\\', '\0']),
            "aoi boot entry"
        );
        Ok(())
    }
}

/// One Aoi client.
pub struct AoiVm {
    client: ClientId,
    mount: Mount,
    machine: Machine,
    /// The boot script halted once and its `Title` task took over.
    title_begun: bool,
    /// The session ended (`_AgsexSystemEnd` or the post-menu script ran out).
    finished: bool,
    last_error: Option<String>,
}

impl AoiVm {
    /// Mount `root` and open the boot script. No host side effect.
    pub fn new(client: ClientId, config: &Config) -> Result<Self> {
        config.validate()?;
        let mount = mount_archives(&PathBuf::from(&config.root), client)
            .with_context(|| format!("mount {}", config.root))?;
        let script = mount
            .script(&config.container, &config.entry)
            .with_context(|| format!("boot script {}/{}", config.container, config.entry))?;
        let mut machine = Machine::load(script)?;
        // The native startup task chain (`0x9d32` -> `0x409d47` -> `0x409d51`)
        // chains the `Title` task before any script runs. A configuration that
        // names the script `GameStart` frame 2 opens (`0x422d72`,
        // `pro.box/pro00.txt`) is that payload, not a startup script: parking
        // it makes the first step hand the session to the title, and the
        // `GameStart` dispatch runs it through `begin_new_game`.
        if config.container == crate::native::BOOT_CONTAINER
            && config.entry == crate::native::BOOT_ENTRY
        {
            machine.park_game_start();
        }
        Ok(Self {
            client,
            mount,
            machine,
            title_begun: false,
            finished: false,
            last_error: None,
        })
    }

    pub fn machine(&self) -> &Machine {
        &self.machine
    }

    /// Mutable access for the input gate lock and snapshot tests.
    pub fn machine_mut(&mut self) -> &mut Machine {
        &mut self.machine
    }

    pub fn mount(&self) -> &Mount {
        &self.mount
    }

    pub fn last_error(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    /// True once the Office task reached its poll chain (`0x41fbf9` /
    /// `0x41fc80`) and reads the input block every frame.
    fn office_poll_live(&self) -> bool {
        self.machine
            .office()
            .is_some_and(|office| office.phase() == crate::native::OfficePhase::Waiting)
    }

    /// `0x424794`..`0x424dd9`: apply one proven `SystemWnd` volume item.
    ///
    /// The window's slider geometry is not decoded (the `sys_b16/b17/b20/b21`
    /// `EntrySp` rectangles stay open), so a host draws its own controls and
    /// forwards the level here. Codes are
    /// [`crate::native::SYSTEM_VOLUME_ITEMS`] (0 = BGM, 1 = SE); the level
    /// clamps to the native `0..=0xf` (`0x42498a`) and the window emits
    /// `Command::SetAudioGain` on the item's shared channel. An unknown code
    /// fails by name.
    pub fn set_system_sound_option(
        &mut self,
        host: &mut dyn HostServices,
        code: u32,
        value: u32,
    ) -> crysirror_core::Result<u16> {
        let result = (|| -> anyhow::Result<u16> {
            let system = self
                .machine
                .office_mut()
                .and_then(crate::native::OfficeTask::system_mut)
                .context("0x424794: no SystemWnd is open")?;
            system.set_sound_option(host, self.client, code, value)
        })();
        match result {
            Ok(gain) => Ok(gain),
            Err(error) => {
                let text = format!("{error:#}");
                self.last_error = Some(text);
                Err(vm_error(error))
            }
        }
    }

    /// One Office poll frame; records and maps the failure like `step`.
    fn office_step(
        &mut self,
        host: &mut dyn HostServices,
        input: Option<InputFrame>,
    ) -> crysirror_core::Result<VmYield> {
        let outcome = self
            .machine
            .office_step(host, input, &self.mount, self.client)
            .map_err(|error| {
                let text = format!("{error:#}");
                self.last_error = Some(text);
                vm_error(error)
            })?;
        // `0x425006`: the SystemWnd `sys_c02` question confirmed runs
        // `_AgsexSystemEnd`; the session is over.
        if outcome == VmYield::Halted {
            self.finished = true;
        }
        Ok(outcome)
    }

    /// `0x40a1a9`: dispatch the poll segment's hit entry.
    ///
    /// `GameStart` (`0x422ce0`) is the native three-frame chain: frame 1
    /// (`0x422d0e`) resets the ground block, frame 2 (`0x422d72`) opens
    /// `pro.box/pro00.txt` as the script task and frame 3 (`0x422d62`)
    /// allocates the `Office` task and frees `GameStart`. The `Office` init
    /// frame then draws the in-game screen and the second frame opens the
    /// numeric slot script (`ev0000.box/ev0000.txt`). A script task running
    /// off its code section no longer ends the session: `Office` owns it.
    /// `_AgsexSystemEnd` ends the session; the other three slots have no host
    /// behaviour and fail by name.
    ///
    /// `GameSave` (`0x40a1a9` entry `+0x08`) is the title's load window: the
    /// hit opens `0x421b10(0)`, the same [`crate::native::SaveTask`] the
    /// Office `ofc_c03` key opens. The window owns the following frames until
    /// it returns (`0x1002`) or a slot loads; a load hands over through
    /// `0x4228af` (`GameStart(0)` → `Office`), never through a second title
    /// dispatch.
    ///
    /// The poll input belongs to the title frame that dispatched; the native
    /// GameStart frames run on later engine frames, so the chain steps with an
    /// empty frame. Re-pumping the dispatching tap would let a `MessageWnd`
    /// opened by `pro00` (or a fresh `0x07` wait) confirm on the same frame
    /// that selected the title entry.
    fn dispatch(
        &mut self,
        action: crate::ui::MenuAction,
        host: &mut dyn HostServices,
        budget: u32,
    ) -> crysirror_core::Result<VmYield> {
        match action {
            crate::ui::MenuAction::GameStart => {
                let outcome = (|| -> anyhow::Result<VmYield> {
                    let script = crate::native::game_start(&self.mount)?;
                    let idle = InputFrame::default();
                    // `0x40a1d9`: the poll frees the `Title` task it dispatched
                    // from, and that task's teardown deletes its territory, so
                    // the title layers leave the scene before `Office` paints.
                    self.machine.close_title(host, self.client)?;
                    // Frames 1 and 2: the new-game reset and the pro00 task.
                    self.machine.begin_new_game(script)?;
                    let _ =
                        self.machine
                            .step(host, idle, budget.max(1), &self.mount, self.client)?;
                    // Frame 3: allocate `Office` (init `0x41f1ac` draws the
                    // first in-game frame) and free `GameStart`.
                    self.machine.begin_office(host, &self.mount, self.client)?;
                    // `0x41f74d`: the numeric slot script.
                    let opened = self.machine.office_second(&self.mount)?;
                    if opened {
                        let outcome = self.machine.step(
                            host,
                            idle,
                            budget.max(1),
                            &self.mount,
                            self.client,
                        )?;
                        if outcome == VmYield::Halted {
                            return Ok(VmYield::WaitForInput);
                        }
                        return Ok(outcome);
                    }
                    Ok(VmYield::WaitForInput)
                })();
                match outcome {
                    Ok(outcome) => Ok(outcome),
                    Err(error) => {
                        let text = format!("{error:#}");
                        self.last_error = Some(text);
                        // The title is gone once `GameStart` dispatched; a
                        // hand-over that failed leaves no task to drive, so
                        // the session ends with the named error instead of an
                        // empty live session.
                        self.finished = true;
                        Err(vm_error(error))
                    }
                }
            }
            crate::ui::MenuAction::SystemEnd => {
                self.finished = true;
                Ok(VmYield::Halted)
            }
            crate::ui::MenuAction::GameSave => {
                let outcome = self
                    .machine
                    .open_title_load(host, &self.mount, self.client);
                match outcome {
                    Ok(()) => Ok(VmYield::WaitForInput),
                    Err(error) => {
                        let text = format!("{error:#}");
                        self.last_error = Some(text);
                        Err(vm_error(error))
                    }
                }
            }
            other => {
                let text = format!(
                    "{} dispatches no host behaviour in this adapter",
                    other.native()
                );
                self.last_error = Some(text);
                Err(crysirror_core::Error::Unsupported(other.native()))
            }
        }
    }
}

fn vm_error(error: anyhow::Error) -> crysirror_core::Error {
    crysirror_core::Error::Io(format!("{error:#}"))
}

impl VmAdapter for AoiVm {
    fn engine_id(&self) -> &'static str {
        ENGINE_ID
    }

    fn snapshot_schema(&self) -> u32 {
        11
    }

    fn step(
        &mut self,
        host: &mut dyn HostServices,
        input: InputFrame,
        budget: u32,
    ) -> crysirror_core::Result<VmYield> {
        if self.finished {
            return Ok(VmYield::Halted);
        }
        // A script task that ran off its code section does not end the
        // session any more (03.12): before the title it hands over to the
        // `Title` task, and after the title menu the `Office` task owns the
        // session. From 03.15 the Office poll chain (`0x41fbf9`/`0x41fc80`)
        // reads the same pumped input block every frame.
        if self.machine.halted() {
            if self.machine.has_title() {
                // The `GameStart` script is over: the `Title` task owns the
                // session. One call is one frame of its chain, so the host
                // pumps input at its own frame rate and the poll segment sees
                // the same pointer/keys.
                let tick = self
                    .machine
                    .title_step(host, input, &self.mount, self.client)
                    .map_err(|error| {
                        let text = format!("{error:#}");
                        self.last_error = Some(text);
                        vm_error(error)
                    })?;
                return match tick {
                    crate::native::TitleTick::Waiting => Ok(VmYield::WaitForInput),
                    crate::native::TitleTick::Dispatched(action) => {
                        self.dispatch(action, host, budget)
                    }
                };
            }
            if !self.title_begun {
                // No script owns the session: the boot stand-in ended, or the
                // native `GameStart` script was parked at startup. This is
                // the one hand-over: the scroll paint goes out here and the
                // session stays up.
                self.machine
                    .begin_title(host, &self.mount, self.client)
                    .map_err(|error| {
                        let text = format!("{error:#}");
                        self.last_error = Some(text);
                        vm_error(error)
                    })?;
                self.title_begun = true;
                return Ok(VmYield::WaitForInput);
            }
            // 03.15: the Office poll chain (and an open window) owns the
            // frame; the halted script tasks wait.
            if self.office_poll_live() {
                return self.office_step(host, Some(input));
            }
            // 03.12: a script task's end is not the session's end.
            return Ok(VmYield::WaitForInput);
        }
        let outcome = self
            .machine
            .step(host, input, budget.max(1), &self.mount, self.client)
            .map_err(|error| {
                let text = format!("{error:#}");
                self.last_error = Some(text);
                vm_error(error)
            })?;
        if outcome == VmYield::Halted {
            if !self.title_begun {
                self.machine
                    .begin_title(host, &self.mount, self.client)
                    .map_err(|error| {
                        let text = format!("{error:#}");
                        self.last_error = Some(text);
                        vm_error(error)
                    })?;
                self.title_begun = true;
                return Ok(VmYield::WaitForInput);
            }
            if self.office_poll_live() {
                self.office_step(host, None)?;
            }
            // A script that ran out after the title menu dispatched is the
            // script task ending, not the session: the `Office` task and the
            // ground block stay live.
            return Ok(VmYield::WaitForInput);
        }
        if self.office_poll_live() {
            // The script frame consumed this frame's pump (`_AgsKeyRun` runs
            // once per engine frame); the bar and any open window read the
            // same block, so no second pump.
            self.office_step(host, None)?;
        }
        Ok(outcome)
    }

    fn snapshot(&self) -> crysirror_core::Result<Vec<u8>> {
        Ok(self.machine.snapshot())
    }

    fn restore(&mut self, bytes: &[u8]) -> crysirror_core::Result<()> {
        self.machine
            .restore(bytes)
            .map_err(|error| crysirror_core::Error::Io(format!("{error:#}")))
    }

    fn diagnostics(&self) -> Vec<u8> {
        serde_json::to_vec(&serde_json::json!({
            "engine": ENGINE_ID,
            "script": self.machine.script().label,
            "pc": self.machine.pc(),
            "unit": self.machine.unit(),
            "depth": self.machine.depth(),
            "draws": self.machine.draws().len(),
            "recorded": self.machine.unmapped().len(),
            "degraded": self.machine.degraded(),
            "slots": self.machine.slots().len(),
            "counters": self.machine.counters().len(),
            "flags": self.machine.flags().len(),
            "title": self.machine.title().map(|title| format!("{:?}", title.phase())),
            "office": self.machine.office().map(|office| format!("{:?}", office.phase())),
            "ground": {
                "at_4704c": self.machine.ground().at_4704c(),
                "at_47298": self.machine.ground().at_47298(),
                "at_475fc": self.machine.ground().at_475fc(),
            },
            "wait": self.machine.wait().map(|wait| wait.counter),
            "message": self.machine.message().map(|message| message.restore()),
            "message_rows": self.machine.message().map(|message| message.lines().len()),
            "error": self.last_error,
        }))
        .unwrap_or_default()
    }
}

struct Factory;

impl VmFactory for Factory {
    fn create(&self, client: ClientId, spec: &ClientSpec) -> Result<Box<dyn VmAdapter>> {
        ensure!(
            spec.program.is_empty(),
            "Aoi executes native AOIEV8 scripts, not data VM actions"
        );
        let config: Config = serde_json::from_value(spec.config.clone()).context("aoi config")?;
        Ok(Box::new(AoiVm::new(client, &config)?))
    }
}

/// Register the `aoi` factory. Called from `crysirror-launch`'s registry.
pub fn register(registry: &mut AdapterRegistry) -> Result<()> {
    registry.register(ENGINE_ID, Arc::new(Factory))
}
