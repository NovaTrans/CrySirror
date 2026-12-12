// SPDX-License-Identifier: MPL-2.0
//! Device profiles shared by native host frontends. No window or GPU ownership.
use anyhow::{Context, Result, ensure};
use crysirror_core::service::{InputFrame, buttons};
use crysirror_engine::input_api::{ActionBinding, ActionMap, Binding, BindingProfile};
use crysirror_gamepad::{DeviceInfo, GamepadEvent, PadAxis, PadButton};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::PathBuf};
#[cfg(all(
    feature = "native",
    any(target_os = "macos", target_os = "windows", target_os = "linux")
))]
pub mod native;

pub mod mobile;

pub const BUTTONS: [PadButton; 17] = [
    PadButton::South,
    PadButton::East,
    PadButton::West,
    PadButton::North,
    PadButton::LeftShoulder,
    PadButton::RightShoulder,
    PadButton::LeftTrigger,
    PadButton::RightTrigger,
    PadButton::Select,
    PadButton::Start,
    PadButton::Guide,
    PadButton::LeftStick,
    PadButton::RightStick,
    PadButton::DpadUp,
    PadButton::DpadDown,
    PadButton::DpadLeft,
    PadButton::DpadRight,
];
pub const AXES: [PadAxis; 8] = [
    PadAxis::LeftX,
    PadAxis::LeftY,
    PadAxis::RightX,
    PadAxis::RightY,
    PadAxis::LeftTrigger,
    PadAxis::RightTrigger,
    PadAxis::DpadX,
    PadAxis::DpadY,
];
const BUTTON_ACTIONS: [&str; 17] = [
    "button/south",
    "button/east",
    "button/west",
    "button/north",
    "button/left_shoulder",
    "button/right_shoulder",
    "button/left_trigger",
    "button/right_trigger",
    "button/select",
    "button/start",
    "button/guide",
    "button/left_stick",
    "button/right_stick",
    "button/dpad_up",
    "button/dpad_down",
    "button/dpad_left",
    "button/dpad_right",
];
const AXIS_ACTIONS: [&str; 8] = [
    "axis/left_x",
    "axis/left_y",
    "axis/right_x",
    "axis/right_y",
    "axis/left_trigger",
    "axis/right_trigger",
    "axis/dpad_x",
    "axis/dpad_y",
];
fn token<T: Serialize>(v: T) -> String {
    serde_json::to_value(v).unwrap().as_str().unwrap().into()
}
pub fn defaults(keyboard: bool) -> BindingProfile {
    let actions = if keyboard {
        buttons::NAMES
            .iter()
            .filter(|(n, _)| !n.starts_with("mouse_") && !n.starts_with("wheel_"))
            .map(|(n, _)| (n.to_string(), Binding::Key { key: n.to_string() }))
            .collect::<Vec<_>>()
    } else {
        BUTTONS
            .into_iter()
            .map(|b| {
                (
                    format!("button/{}", token(b)),
                    Binding::Button { button: b },
                )
            })
            .chain(AXES.into_iter().map(|a| {
                (
                    format!("axis/{}", token(a)),
                    Binding::Axis {
                        axis: a,
                        scale: 1.,
                        dead_zone: 0.,
                    },
                )
            }))
            .collect()
    };
    BindingProfile {
        schema: 1,
        actions: actions
            .into_iter()
            .map(|(n, b)| {
                (
                    n,
                    ActionBinding {
                        bindings: vec![b],
                        threshold: 0.5,
                    },
                )
            })
            .collect(),
    }
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Store {
    schema: u32,
    profiles: BTreeMap<String, BindingProfile>,
}
impl Default for Store {
    fn default() -> Self {
        Self {
            schema: 1,
            profiles: BTreeMap::new(),
        }
    }
}
struct Device {
    info: DeviceInfo,
    slot: usize,
    raw: ActionMap,
    mapped: ActionMap,
    output: [f32; 25],
}
pub struct Settings {
    path: PathBuf,
    store: Store,
    devices: BTreeMap<u32, Device>,
    keyboard: ActionMap,
    selected: Option<u32>,
    pub status: String,
    capture: Option<(String, ActionMap)>,
    conflict: Option<(String, Binding)>,
    pub visible: bool,
    previous_keys: u64,
}
pub fn config_path() -> PathBuf {
    if let Some(p) = std::env::var_os("CRYSIRROR_INPUT_CONFIG") {
        return p.into();
    }
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default();
    let base = if cfg!(target_os = "windows") {
        std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or(home)
    } else if cfg!(target_os = "macos") {
        home.join("Library/Application Support")
    } else {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .unwrap_or(home.join(".config"))
    };
    base.join("CrySirror/input-profiles.json")
}
impl Settings {
    pub fn load(path: PathBuf) -> Result<Self> {
        let store: Store = match std::fs::File::open(&path) {
            Ok(file) => {
                use std::io::Read;
                let mut b = Vec::new();
                file.take(1024 * 1024 + 1).read_to_end(&mut b)?;
                ensure!(b.len() <= 1024 * 1024, "input profile file exceeds 1 MiB");
                serde_json::from_slice(&b)?
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Store::default(),
            Err(e) => return Err(e.into()),
        };
        ensure!(
            store.schema == 1 && store.profiles.len() <= 256,
            "unsupported input settings schema/limit"
        );
        for (key, p) in &store.profiles {
            validate_profile(p, key == "keyboard")?;
        }
        let mut keyboard = ActionMap::default();
        keyboard.import(
            store
                .profiles
                .get("keyboard")
                .cloned()
                .unwrap_or_else(|| defaults(true)),
        )?;
        Ok(Self {
            path,
            store,
            devices: BTreeMap::new(),
            keyboard,
            selected: None,
            status: "Choose a device. Profiles do not assign multiplayer players.".into(),
            capture: None,
            conflict: None,
            visible: false,
            previous_keys: 0,
        })
    }
    fn key(&self) -> String {
        self.selected
            .and_then(|id| self.devices.get(&id))
            .map(|d| format!("{}:{}", d.info.model, d.slot))
            .unwrap_or_else(|| "keyboard".into())
    }
    pub fn profile(&self) -> BindingProfile {
        self.selected
            .and_then(|id| self.devices.get(&id))
            .map(|d| d.mapped.export())
            .unwrap_or_else(|| self.keyboard.export())
    }
    pub fn device_labels(&self) -> Vec<String> {
        std::iter::once("Keyboard".into())
            .chain(
                self.devices
                    .values()
                    .map(|d| format!("{} — device {}", d.info.name, d.info.id)),
            )
            .collect()
    }
    pub fn select(&mut self, index: usize) {
        self.cancel();
        self.selected = index
            .checked_sub(1)
            .and_then(|i| self.devices.keys().nth(i).copied());
    }
    pub fn slot(&self) -> usize {
        self.selected
            .and_then(|id| self.devices.get(&id))
            .map(|d| d.slot)
            .unwrap_or(0)
    }
    pub fn set_slot(&mut self, slot: usize) -> Result<()> {
        ensure!(slot < 16, "invalid profile slot");
        self.cancel();
        if let Some(id) = self.selected {
            let model = self.devices[&id].info.model.clone();
            ensure!(
                !self
                    .devices
                    .iter()
                    .any(|(&other, d)| other != id && d.info.model == model && d.slot == slot),
                "That profile is in use by another connected controller"
            );
            let p = self
                .store
                .profiles
                .get(&format!("{model}:{slot}"))
                .cloned()
                .unwrap_or_else(|| defaults(false));
            let d = self.devices.get_mut(&id).unwrap();
            d.slot = slot;
            d.mapped.import(p)?;
            self.status="Profile selected. Identical controllers have no serial ID: select their slots after reconnecting.".into();
        }
        Ok(())
    }
    fn commit(&mut self, p: BindingProfile) -> Result<()> {
        validate_profile(&p, self.selected.is_none())?;
        let mut next = self.store.clone();
        next.profiles.insert(self.key(), p.clone());
        ensure!(next.profiles.len() <= 256, "profile limit reached");
        let parent = self.path.parent().context("settings path has no parent")?;
        std::fs::create_dir_all(parent)?;
        // Unique staging file; failed persistence never changes the live map.
        let bytes = serde_json::to_vec_pretty(&next)?;
        ensure!(
            bytes.len() <= 1024 * 1024,
            "input profile file exceeds 1 MiB"
        );
        let mut file = tempfile::NamedTempFile::new_in(parent)?;
        use std::io::Write;
        file.write_all(&bytes)?;
        file.as_file().sync_all()?;
        file.persist(&self.path).map_err(|e| e.error)?;
        self.store = next;
        if let Some(id) = self.selected {
            self.devices
                .get_mut(&id)
                .context("device disconnected")?
                .mapped
                .import(p)?;
        } else {
            self.keyboard.import(p)?;
        }
        self.status = "Saved.".into();
        Ok(())
    }
    pub fn restore(&mut self) -> Result<()> {
        self.cancel();
        self.commit(defaults(self.selected.is_none()))
    }
    pub fn cancel(&mut self) {
        self.capture = None;
        self.conflict = None;
        self.status = "Capture cancelled. Game input resumes when settings closes.".into();
    }
    pub fn capturing(&self) -> bool {
        self.capture.is_some() || self.conflict.is_some()
    }
    pub fn start_capture(&mut self, action: &str) -> Result<()> {
        self.cancel();
        let mut map = ActionMap::default();
        map.import(self.profile())?;
        if let Some(id) = self.selected {
            let d = &self.devices[&id];
            map.inject_gamepad(GamepadEvent::Connected {
                id,
                family: crysirror_gamepad::GamepadFamily::Generic,
            })?;
            for sample in d.raw.controller_samples() {
                for (button, value) in BUTTONS.into_iter().zip(sample.buttons) {
                    map.inject_gamepad(GamepadEvent::Button { id, button, value })?;
                }
                for (axis, value) in AXES.into_iter().zip(sample.axes) {
                    map.inject_gamepad(GamepadEvent::Axis { id, axis, value })?;
                }
            }
        }
        if self.selected.is_none() {
            let held = InputFrame {
                buttons_down: self.previous_keys,
                ..Default::default()
            };
            map.begin_frame(held);
            map.end_frame(held);
        }
        map.start_rebind(action)?;
        self.capture = Some((action.into(), map));
        self.status = format!(
            "Release, then press a control for {}. Escape cancels.",
            display_action(action)
        );
        Ok(())
    }
    fn captured(&mut self) -> Result<()> {
        let result = self.capture.as_mut().and_then(|(_, m)| m.take_rebind());
        if let Some(r) = result {
            self.capture = None;
            let compatible = matches!(
                (
                    &r.binding,
                    self.selected.is_none(),
                    r.action.starts_with("axis/")
                ),
                (Binding::Key { .. }, true, _)
                    | (Binding::Button { .. }, false, false)
                    | (Binding::Axis { .. }, false, true)
            );
            if !compatible {
                self.status="Choose a button for a button output, or move an axis for an axis output. Mapping unchanged.".into();
                return Ok(());
            }
            let p = self.profile();
            let conflicts: Vec<_> = p
                .actions
                .iter()
                .filter(|(n, b)| {
                    **n != r.action && b.bindings.iter().any(|b| same_control(b, &r.binding))
                })
                .map(|(n, _)| n.clone())
                .collect();
            if conflicts.is_empty() {
                self.apply_binding(r.action, r.binding, false)?;
            } else {
                self.status = format!(
                    "Conflicts with {}. Swap exchanges the two controls; Cancel keeps both unchanged.",
                    conflicts
                        .iter()
                        .map(|s| display_action(s))
                        .collect::<Vec<_>>()
                        .join(", ")
                );
                self.conflict = Some((r.action, r.binding));
            }
        }
        Ok(())
    }
    pub fn resolve(&mut self) -> Result<()> {
        if let Some((a, b)) = self.conflict.clone() {
            self.apply_binding(a, b, true)?;
            self.conflict = None;
        }
        Ok(())
    }
    fn apply_binding(&mut self, a: String, b: Binding, swap: bool) -> Result<()> {
        let mut p = self.profile();
        let old = p.actions[&a].bindings.clone();
        if swap {
            for (n, s) in &mut p.actions {
                if *n != a && s.bindings.iter().any(|v| same_control(v, &b)) {
                    s.bindings = old.clone();
                }
            }
        }
        p.actions.get_mut(&a).context("unknown action")?.bindings = vec![b];
        self.commit(p)
    }
    pub fn events(
        &mut self,
        events: &[GamepadEvent],
        infos: &[DeviceInfo],
    ) -> Result<Vec<GamepadEvent>> {
        ensure!(events.len() <= 8192, "input batch limit");
        let mut lifecycle = Vec::new();
        for &e in events {
            let id = match e {
                GamepadEvent::Connected { id, .. }
                | GamepadEvent::Disconnected { id }
                | GamepadEvent::Button { id, .. }
                | GamepadEvent::Axis { id, .. } => id,
            };
            match e {
                GamepadEvent::Connected { .. } => {
                    ensure!(
                        self.devices.contains_key(&id)
                            || self.devices.len() < crysirror_gamepad::MAX_GAMEPADS,
                        "controller limit"
                    );
                    let mut info =
                        infos
                            .iter()
                            .find(|d| d.id == id)
                            .cloned()
                            .unwrap_or(DeviceInfo {
                                id,
                                name: format!("Controller {id}"),
                                model: format!("unknown-{id}"),
                            });
                    info.name = info
                        .name
                        .chars()
                        .filter(|c| !c.is_control())
                        .take(128)
                        .collect();
                    ensure!(
                        !info.model.is_empty() && info.model.len() <= 128,
                        "invalid controller model identity"
                    );
                    let slot = (0..16)
                        .find(|s| {
                            !self
                                .devices
                                .values()
                                .any(|d| d.info.model == info.model && d.slot == *s)
                        })
                        .context("device slot limit")?;
                    let mut mapped = ActionMap::default();
                    mapped.import(
                        self.store
                            .profiles
                            .get(&format!("{}:{slot}", info.model))
                            .cloned()
                            .unwrap_or_else(|| defaults(false)),
                    )?;
                    mapped.inject_gamepad(e)?;
                    let mut raw = ActionMap::default();
                    raw.inject_gamepad(e)?;
                    self.devices.insert(
                        id,
                        Device {
                            info,
                            slot,
                            raw,
                            mapped,
                            output: [0.; 25],
                        },
                    );
                    lifecycle.push(e);
                }
                GamepadEvent::Disconnected { .. } => {
                    self.devices.remove(&id);
                    if self.selected == Some(id) {
                        self.select(0);
                        self.status = "Selected controller disconnected; capture cancelled.".into();
                    }
                    lifecycle.push(e);
                }
                _ => {
                    let d = self
                        .devices
                        .get_mut(&id)
                        .context("controller must connect before input")?;
                    d.raw.inject_gamepad(e)?;
                    d.mapped.inject_gamepad(e)?;
                    if self.selected == Some(id) {
                        if let Some((_, map)) = &mut self.capture {
                            map.inject_gamepad(e)?;
                        }
                        if let Err(error) = self.captured() {
                            self.status =
                                format!("Could not save mapping: {error:#}. Mapping unchanged.");
                        }
                    }
                }
            }
            self.emit(&mut lifecycle, Some(id))?;
        }
        self.emit(&mut lifecycle, None)?;
        Ok(lifecycle)
    }
    fn emit(&mut self, lifecycle: &mut Vec<GamepadEvent>, only: Option<u32>) -> Result<()> {
        // Every connected device is evaluated independently; no last-active-pad
        // collapse takes place until the existing guest input policy receives it.
        for (&id, d) in &mut self.devices {
            if only.is_some_and(|selected| selected != id) {
                continue;
            }
            for (i, b) in BUTTONS.into_iter().enumerate() {
                let v = if self.visible {
                    0.
                } else {
                    d.mapped.value(BUTTON_ACTIONS[i])?.clamp(0., 1.)
                };
                if v != d.output[i] {
                    lifecycle.push(GamepadEvent::Button {
                        id,
                        button: b,
                        value: v,
                    });
                    d.output[i] = v;
                }
            }
            for (i, a) in AXES.into_iter().enumerate() {
                let v = if self.visible {
                    0.
                } else {
                    d.mapped.value(AXIS_ACTIONS[i])?.clamp(-1., 1.)
                };
                if v != d.output[17 + i] {
                    lifecycle.push(GamepadEvent::Axis {
                        id,
                        axis: a,
                        value: v,
                    });
                    d.output[17 + i] = v;
                }
            }
        }
        Ok(())
    }
    pub fn keyboard(&mut self, input: InputFrame) -> Result<InputFrame> {
        if self.selected.is_none() {
            if let Some((_, map)) = &mut self.capture {
                map.begin_frame(input);
                map.end_frame(input);
            }
            self.captured()?;
        }
        self.keyboard.begin_frame(input);
        let mut out = input;
        for (n, bit) in buttons::NAMES {
            if self.keyboard.binding(n).is_ok() {
                out.buttons_down &= !bit;
                out.buttons_pressed &= !bit;
                if self.keyboard.is_down(n)? {
                    out.buttons_down |= bit;
                }
                if self.keyboard.pressed(n)? {
                    out.buttons_pressed |= bit;
                }
            }
        }
        self.keyboard.end_frame(input);
        self.previous_keys = input.buttons_down;
        Ok(if self.visible {
            InputFrame::default()
        } else {
            out
        })
    }
    pub fn live(&self) -> (String, [f64; 8]) {
        if let Some(d) = self.selected.and_then(|id| self.devices.get(&id)) {
            let s = d.raw.controller_samples().remove(0);
            let text = BUTTONS
                .iter()
                .zip(s.buttons)
                .map(|(b, v)| format!("{} {b:?}: {v:.2}", if v >= 0.5 { "●" } else { "○" }))
                .collect::<Vec<_>>()
                .join("   ");
            (text, s.axes.map(f64::from))
        } else {
            (
                format!(
                    "Keys: {}",
                    buttons::NAMES
                        .iter()
                        .filter(|(_, b)| self.previous_keys & b != 0)
                        .map(|(n, _)| *n)
                        .collect::<Vec<_>>()
                        .join(" + ")
                ),
                [0.; 8],
            )
        }
    }
    pub fn reset_controls(&mut self) {
        self.keyboard.reset_devices();
        for d in self.devices.values_mut() {
            d.raw.reset_devices();
            d.mapped.reset_devices();
            d.output = [0.; 25];
        }
    }
    pub fn close(&mut self) {
        self.visible = false;
        self.cancel();
        self.reset_controls();
    }
}
fn display_action(name: &str) -> String {
    name.rsplit('/').next().unwrap_or(name).replace('_', " ")
}
fn same_control(a: &Binding, b: &Binding) -> bool {
    match (a, b) {
        (Binding::Key { key: a }, Binding::Key { key: b }) => a == b,
        (Binding::Button { button: a }, Binding::Button { button: b }) => a == b,
        (Binding::Axis { axis: a, .. }, Binding::Axis { axis: b, .. }) => a == b,
        _ => false,
    }
}
fn validate_profile(p: &BindingProfile, keyboard: bool) -> Result<()> {
    let expected = defaults(keyboard);
    ensure!(
        p.actions.keys().eq(expected.actions.keys()),
        "profile action set differs from device layout"
    );
    for (n, s) in &p.actions {
        ensure!(
            s.bindings.len() == 1,
            "settings profiles require one control per action"
        );
        ensure!(
            matches!(
                (&s.bindings[0], keyboard, n.starts_with("axis/")),
                (Binding::Key { .. }, true, _)
                    | (Binding::Button { .. }, false, false)
                    | (Binding::Axis { .. }, false, true)
            ),
            "binding kind does not match output control"
        );
    }
    let bindings: Vec<_> = p.actions.values().map(|a| &a.bindings[0]).collect();
    for (i, b) in bindings.iter().enumerate() {
        ensure!(
            !bindings[..i].iter().any(|a| same_control(a, b)),
            "profile contains conflicting controls"
        );
    }
    ActionMap::default().import(p.clone())
}
#[cfg(test)]
mod tests {
    use super::*;
    use crysirror_gamepad::GamepadFamily;
    fn model() -> (tempfile::TempDir, Settings) {
        let dir = tempfile::tempdir().unwrap();
        let m = Settings::load(dir.path().join("input.json")).unwrap();
        (dir, m)
    }
    fn connect(m: &mut Settings, id: u32) {
        m.events(
            &[GamepadEvent::Connected {
                id,
                family: GamepadFamily::Xbox,
            }],
            &[DeviceInfo {
                id,
                name: "Same controller".into(),
                model: "same-model".into(),
            }],
        )
        .unwrap();
    }
    fn button(id: u32, b: PadButton, value: f32) -> GamepadEvent {
        GamepadEvent::Button {
            id,
            button: b,
            value,
        }
    }
    #[test]
    fn independent_slots_conflict_swap_persistence_and_selected_capture() {
        let (dir, mut m) = model();
        connect(&mut m, 4);
        connect(&mut m, 7);
        m.select(1);
        m.visible = true;
        m.start_capture("button/south").unwrap();
        m.events(&[button(7, PadButton::East, 1.)], &[]).unwrap();
        assert!(m.capture.is_some());
        m.events(&[button(4, PadButton::East, 1.)], &[]).unwrap();
        assert!(m.conflict.is_some());
        assert_eq!(m.profile(), defaults(false));
        m.resolve().unwrap();
        assert_eq!(
            m.profile().actions["button/south"].bindings,
            vec![Binding::Button {
                button: PadButton::East
            }]
        );
        m.select(2);
        assert_eq!(m.profile(), defaults(false));
        assert!(m.set_slot(0).is_err());
        let mut reopened = Settings::load(dir.path().join("input.json")).unwrap();
        connect(&mut reopened, 99);
        reopened.select(1);
        assert_ne!(reopened.profile(), defaults(false));
        reopened.restore().unwrap();
        assert_eq!(reopened.profile(), defaults(false));
    }
    #[test]
    fn short_pulses_two_devices_axes_and_capture_suppression() {
        let (_, mut m) = model();
        connect(&mut m, 1);
        connect(&mut m, 2);
        let events = [
            button(1, PadButton::South, 1.),
            button(1, PadButton::South, 0.),
            GamepadEvent::Axis {
                id: 2,
                axis: PadAxis::LeftX,
                value: -0.8,
            },
        ];
        let out = m.events(&events, &[]).unwrap();
        assert_eq!(out, events);
        m.visible = true;
        m.select(1);
        m.start_capture("button/east").unwrap();
        let out = m.events(&[button(1, PadButton::West, 1.)], &[]).unwrap();
        assert!(out.iter().all(|e| match e {
            GamepadEvent::Button { value, .. } | GamepadEvent::Axis { value, .. } => *value == 0.,
            _ => true,
        }));
        m.close();
        assert!(m.events(&[], &[]).unwrap().is_empty());
        m.events(&[GamepadEvent::Disconnected { id: 1 }], &[])
            .unwrap();
        assert_eq!(m.selected, None);
        assert!(!m.capturing());
    }
    #[test]
    fn keyboard_profile_is_separate_capture_cancel_and_failed_save_are_atomic() {
        let (dir, mut m) = model();
        m.visible = true;
        m.start_capture("enter").unwrap();
        m.keyboard(InputFrame {
            buttons_pressed: buttons::SPACE,
            ..Default::default()
        })
        .unwrap();
        assert!(m.conflict.is_some());
        m.cancel();
        assert_eq!(m.profile(), defaults(true));
        m.start_capture("enter").unwrap();
        m.keyboard(InputFrame {
            buttons_pressed: buttons::SPACE,
            ..Default::default()
        })
        .unwrap();
        m.resolve().unwrap();
        m.close();
        let output = m
            .keyboard(InputFrame {
                buttons_down: buttons::SPACE,
                ..Default::default()
            })
            .unwrap();
        assert_ne!(output.buttons_down & buttons::ENTER, 0);
        assert_eq!(output.buttons_down & buttons::SPACE, 0);
        let before = m.profile();
        std::fs::remove_file(dir.path().join("input.json")).unwrap();
        std::fs::create_dir(dir.path().join("input.json")).unwrap();
        assert!(m.restore().is_err());
        assert_eq!(m.profile(), before);
    }
    #[test]
    fn malformed_profile_does_not_replace_the_live_mapping() {
        let (dir, m) = model();
        let mut store = Store::default();
        store.profiles.insert("keyboard".into(), defaults(false));
        std::fs::write(
            dir.path().join("input.json"),
            serde_json::to_vec(&store).unwrap(),
        )
        .unwrap();
        assert!(Settings::load(dir.path().join("input.json")).is_err());
        assert_eq!(m.profile(), defaults(true));
    }
    #[test]
    fn disconnected_capture_and_wrong_control_kind_leave_mapping_unchanged() {
        let (_, mut m) = model();
        connect(&mut m, 1);
        m.select(1);
        m.start_capture("axis/left_x").unwrap();
        m.events(&[button(1, PadButton::South, 1.)], &[]).unwrap();
        assert_eq!(m.profile(), defaults(false));
        assert!(!m.capturing());
        m.start_capture("button/south").unwrap();
        m.events(&[GamepadEvent::Disconnected { id: 1 }], &[])
            .unwrap();
        assert!(!m.capturing());
        assert_eq!(m.selected, None);
    }
    #[test]
    fn held_keyboard_waits_for_a_new_edge_and_axis_conflicts_ignore_tuning() {
        let (_, mut m) = model();
        let held = InputFrame {
            buttons_down: buttons::SPACE,
            ..Default::default()
        };
        m.keyboard(held).unwrap();
        m.start_capture("enter").unwrap();
        m.keyboard(held).unwrap();
        assert!(m.capture.is_some());
        m.keyboard(InputFrame::default()).unwrap();
        m.keyboard(held).unwrap();
        assert!(m.conflict.is_some());
        m.cancel();
        connect(&mut m, 1);
        m.select(1);
        m.start_capture("axis/right_x").unwrap();
        m.events(
            &[GamepadEvent::Axis {
                id: 1,
                axis: PadAxis::LeftX,
                value: 0.9,
            }],
            &[],
        )
        .unwrap();
        assert!(m.conflict.is_some());
        assert_eq!(m.profile(), defaults(false));
        m.resolve().unwrap();
        assert!(matches!(
            m.profile().actions["axis/left_x"].bindings[0],
            Binding::Axis {
                axis: PadAxis::RightX,
                ..
            }
        ));
    }
    #[test]
    fn unknown_input_and_seventeenth_controller_fail_visibly() {
        let (_, mut m) = model();
        assert!(m.events(&[button(42, PadButton::South, 1.)], &[]).is_err());
        for id in 0..16 {
            connect(&mut m, id);
        }
        assert!(
            m.events(
                &[GamepadEvent::Connected {
                    id: 17,
                    family: GamepadFamily::Generic
                }],
                &[]
            )
            .is_err()
        );
        assert_eq!(m.device_labels().len(), 17);
    }
    #[test]
    fn capture_save_failure_keeps_the_game_and_previous_profile_alive() {
        let (dir, mut m) = model();
        connect(&mut m, 1);
        m.select(1);
        m.start_capture("button/south").unwrap();
        std::fs::create_dir(dir.path().join("input.json")).unwrap();
        m.events(&[button(1, PadButton::South, 1.)], &[]).unwrap();
        assert!(m.status.contains("Could not save"));
        assert_eq!(m.profile(), defaults(false));
    }
}
