// SPDX-License-Identifier: MPL-2.0
//! Main-thread native mobile protocol. Platform objects never cross this boundary.
use super::*;
mod trackpad;
use crysirror_core::service::InputSourcesFrame;
use crysirror_gamepad::{GamepadFamily, touch};
use serde_json::{Value, json};

pub fn touch_layout(q: &Value) -> Result<Value> {
    let dimension = |name: &str| -> Result<f32> {
        let value = q[name].as_f64().context("touch layout size required")?;
        ensure!(value >= 1. && value <= 16384., "invalid touch layout size");
        Ok(value as f32)
    };
    Ok(json!({"keys": touch::layout(dimension("width")?, dimension("height")?)}))
}

pub struct MobileInput {
    settings: Settings,
    navigation: ActionMap,
    physical: BTreeMap<u32, [f32; 25]>,
    blocked: BTreeMap<u32, [bool; 25]>,
    keys: u64,
    blocked_keys: u64,
    pointer: InputFrame,
    mouse: trackpad::Trackpad,
}
pub struct Output {
    pub frame: InputFrame,
    pub sources: InputSourcesFrame,
    pub events: Vec<GamepadEvent>,
    pub view: Value,
}
impl MobileInput {
    pub fn load(path: PathBuf) -> Result<Self> {
        Ok(Self {
            settings: Settings::load(path)?,
            navigation: ActionMap::default(),
            physical: BTreeMap::new(),
            blocked: BTreeMap::new(),
            keys: 0,
            blocked_keys: 0,
            pointer: InputFrame::default(),
            mouse: trackpad::Trackpad::default(),
        })
    }
    fn reset(&mut self) {
        self.blocked = self
            .physical
            .iter()
            .map(|(&id, values)| (id, values.map(|v| v.abs() > 0.1)))
            .collect();
        self.blocked_keys |= self.keys;
        self.settings.cancel();
        self.settings.reset_controls();
        self.navigation.reset_devices();
        self.mouse.cancel();
        if self.mouse.enabled {
            self.pointer.buttons_down = 0;
            self.pointer.buttons_pressed = 0;
        } else {
            self.pointer = InputFrame::default();
        }
    }
    pub fn command(&mut self, q: &Value) -> Result<Output> {
        let mut events = vec![];
        let mut infos = vec![];
        let kind = q["kind"].as_str().unwrap_or("");
        self.pointer.buttons_pressed = 0;
        let mut cursor = None;
        match kind {
            "trackpad" => {
                if self.settings.visible && q["phase"] != "disable" {
                    self.mouse.cancel();
                    cursor = Some(json!({}));
                } else {
                    cursor = Some(self.mouse.command(q, &mut self.pointer)?);
                }
            }
            "connect" | "touch_connect" => {
                let id = id(q)?;
                if !self.physical.contains_key(&id) {
                    let (name, model) = if kind == "touch_connect" {
                        ("Touch controls", "touch:standard")
                    } else {
                        (
                            q["name"].as_str().context("controller name required")?,
                            q["model"].as_str().context("controller model required")?,
                        )
                    };
                    ensure!(
                        !model.is_empty() && model.len() <= 128,
                        "invalid model identity"
                    );
                    ensure!(self.physical.len() < 16, "controller limit");
                    infos.push(DeviceInfo {
                        id,
                        name: name.into(),
                        model: model.into(),
                    });
                    events.push(GamepadEvent::Connected {
                        id,
                        family: GamepadFamily::Generic,
                    });
                }
            }
            "disconnect" | "touch_disconnect" => {
                let id = id(q)?;
                events.push(GamepadEvent::Disconnected { id });
                self.physical.remove(&id);
                self.blocked.remove(&id);
            }
            "sample" | "touch_buttons" => {
                let id = id(q)?;
                let sample = if kind == "touch_buttons" {
                    let mask = q["mask"].as_u64().context("touch button mask required")?;
                    touch::sample(u32::try_from(mask)?).context("invalid touch button mask")?
                } else {
                    let values = q["values"].as_array().context("sample values required")?;
                    ensure!(values.len() == 25, "sample needs 17 buttons and 8 axes");
                    // Validate the entire packet before mutating held/capture state.
                    let mut sample = [0.; 25];
                    for (i, v) in values.iter().enumerate() {
                        let value = v.as_f64().context("finite sample required")?;
                        ensure!(value.is_finite(), "finite sample required");
                        sample[i] = value.clamp(
                            if i < 17 || i == 21 || i == 22 {
                                0.
                            } else {
                                -1.
                            },
                            1.,
                        ) as f32;
                    }
                    sample
                };
                let previous = self
                    .physical
                    .get_mut(&id)
                    .context("controller must connect first")?;
                let blocked = self.blocked.entry(id).or_insert([false; 25]);
                for i in 0..25 {
                    if blocked[i] && sample[i].abs() <= 0.1 {
                        blocked[i] = false;
                    }
                    if !blocked[i] && sample[i] != previous[i] {
                        events.push(if i < 17 {
                            GamepadEvent::Button {
                                id,
                                button: BUTTONS[i],
                                value: sample[i],
                            }
                        } else {
                            GamepadEvent::Axis {
                                id,
                                axis: AXES[i - 17],
                                value: sample[i],
                            }
                        });
                    }
                }
                *previous = sample;
            }
            "keys" => {
                self.keys = q["down"]
                    .as_u64()
                    .or_else(|| q["down"].as_str().and_then(|s| s.parse().ok()))
                    .context("key mask required")?;
                self.blocked_keys &= self.keys;
                if self.settings.visible && self.keys & buttons::ESCAPE != 0 {
                    self.settings.cancel();
                }
            }
            "pointer" => {
                let x = q["x"].as_f64().unwrap_or(0.);
                let y = q["y"].as_f64().unwrap_or(0.);
                ensure!(x.is_finite() && y.is_finite(), "finite pointer required");
                if !self.mouse.enabled {
                    self.pointer.pointer_x = x as i32;
                    self.pointer.pointer_y = y as i32;
                }
                self.pointer.buttons_down = q["down"].as_u64().unwrap_or(0);
            }
            "show" => {
                self.settings.visible = true;
                self.navigation.reset_devices();
                self.mouse.cancel();
                self.pointer.buttons_down = 0;
                if !self.mouse.enabled {
                    self.pointer = InputFrame::default();
                }
            }
            "close" => {
                self.reset();
                self.settings.close();
            }
            "reset" => self.reset(),
            "select" => self
                .settings
                .select(q["index"].as_u64().context("device index required")? as usize),
            "slot" => self
                .settings
                .set_slot(q["index"].as_u64().context("slot required")? as usize)?,
            "capture" => self
                .settings
                .start_capture(q["action"].as_str().context("action required")?)?,
            "cancel" => self.settings.cancel(),
            "swap" => self.settings.resolve()?,
            "defaults" => self.settings.restore()?,
            "poll" => {}
            _ => anyhow::bail!("unknown mobile input operation"),
        }
        // Analog triggers expose both pressure buttons and axes. Deliver the
        // requested category first so its companion cannot cancel axis capture.
        if self
            .settings
            .capture
            .as_ref()
            .is_some_and(|(action, _)| action.starts_with("axis/"))
        {
            events.sort_by_key(|event| !matches!(event, GamepadEvent::Axis { .. }));
        }
        let mapped = self.settings.events(&events, &infos)?;
        for info in infos {
            self.physical.insert(info.id, [0.; 25]);
        }
        for &event in &mapped {
            self.navigation.inject_gamepad(event)?;
        }
        let keyboard = self.settings.keyboard(InputFrame {
            buttons_down: self.keys & !self.blocked_keys,
            ..Default::default()
        })?;
        let mut frame = keyboard;
        if !self.settings.visible {
            frame.pointer_x = self.pointer.pointer_x;
            frame.pointer_y = self.pointer.pointer_y;
            frame.buttons_down |= self.pointer.buttons_down;
            frame.buttons_pressed |= self.pointer.buttons_pressed;
        }
        let sources = InputSourcesFrame {
            keyboard_pointer: frame,
            controller_backend: true,
            controllers: if self.settings.visible {
                vec![]
            } else {
                self.navigation.controller_samples()
            },
            extended_keys: 0,
        };
        let (down, pressed) = self.navigation.navigation_buttons();
        if !self.settings.visible {
            frame.buttons_down |= down;
            frame.buttons_pressed |= pressed;
        }
        if let Some(view) = cursor {
            return Ok(Output {
                frame,
                sources,
                events: mapped,
                view,
            });
        }
        let (live, axes) = self.settings.live();
        let selected = self
            .settings
            .selected
            .and_then(|id| self.settings.devices.keys().position(|key| *key == id))
            .map(|i| i + 1)
            .unwrap_or(0);
        let actions: Vec<_> = self
            .settings
            .profile()
            .actions
            .into_iter()
            .map(|(action, b)| json!({"action":action,"binding":b.bindings[0]}))
            .collect();
        Ok(Output {
            frame,
            sources,
            events: mapped,
            view: json!({"devices":self.settings.device_labels(),
            "selected":selected, "slot":self.settings.slot(), "actions":actions, "live":live, "axes":axes,
            "status":self.settings.status,"capture":self.settings.capturing(),"conflict":self.settings.conflict.is_some(),"visible":self.settings.visible}),
        })
    }
}
fn id(q: &Value) -> Result<u32> {
    if matches!(
        q["kind"].as_str(),
        Some("touch_connect" | "touch_disconnect" | "touch_buttons")
    ) {
        return Ok(touch::DEVICE_ID);
    }
    let id = u32::try_from(q["id"].as_u64().context("device id required")?)?;
    ensure!(id != touch::DEVICE_ID, "reserved touch controller ID");
    Ok(id)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn touch_chords_preserve_pointer_hardware_and_release_edges() {
        let dir = tempfile::tempdir().unwrap();
        let mut m = MobileInput::load(dir.path().join("input.json")).unwrap();
        m.command(&json!({"kind":"connect","id":1,"name":"Pad","model":"usb"}))
            .unwrap();
        m.command(&json!({"kind":"pointer","x":12,"y":21,"down":buttons::MOUSE_LEFT}))
            .unwrap();
        m.command(&json!({"kind":"touch_connect"})).unwrap();
        let chord = (1 << 15) | (1 << 13) | (1 << 6) | 1;
        let out = m
            .command(&json!({"kind":"touch_buttons","mask":chord}))
            .unwrap();
        let nav = buttons::UP | buttons::LEFT | buttons::ENTER;
        assert_eq!(out.frame.buttons_pressed & nav, nav);
        assert_eq!(
            out.sources.keyboard_pointer.buttons_down,
            buttons::MOUSE_LEFT
        );
        assert_eq!(out.sources.controllers.len(), 2);
        let pad = &out.sources.controllers[1];
        assert_eq!(pad.id, touch::DEVICE_ID);
        assert_eq!(&pad.axes[4..], &[1., 0., -1., 1.]);
        assert_eq!(out.sources.controllers[0].buttons, [0.; 17]);
        let out = m
            .command(&json!({"kind":"touch_buttons","mask":1}))
            .unwrap();
        assert_eq!(out.frame.buttons_pressed, 0);
        assert_eq!(out.frame.buttons_down, buttons::MOUSE_LEFT | buttons::ENTER);
        let out = m.command(&json!({"kind":"touch_disconnect"})).unwrap();
        assert_eq!(out.frame.buttons_down, buttons::MOUSE_LEFT);
        assert_eq!(out.sources.controllers.len(), 1);
    }

    #[test]
    fn touch_cancel_and_modal_do_not_replay_a_held_press() {
        let dir = tempfile::tempdir().unwrap();
        let mut m = MobileInput::load(dir.path().join("input.json")).unwrap();
        let send = |mask| json!({"kind":"touch_buttons","mask":mask});
        assert!(m.command(&send(1)).is_err());
        m.command(&json!({"kind":"touch_connect"})).unwrap();
        assert!(m.command(&send(1 << 20)).is_err());
        for kind in ["show", "reset"] {
            assert_ne!(
                m.command(&send(1)).unwrap().frame.buttons_pressed & buttons::ENTER,
                0
            );
            let out = m.command(&json!({"kind":kind})).unwrap();
            assert_eq!(out.frame.buttons_down, 0);
            if kind == "show" {
                assert!(out.sources.controllers.is_empty());
                m.command(&json!({"kind":"close"})).unwrap();
            }
            assert_eq!(m.command(&send(1)).unwrap().frame.buttons_pressed, 0);
            m.command(&send(0)).unwrap();
        }
    }

    #[test]
    fn two_virtual_controllers_hotplug_capture_and_neutral_gate() {
        let dir = tempfile::tempdir().unwrap();
        let mut m = MobileInput::load(dir.path().join("input.json")).unwrap();
        for id in [1, 2] {
            m.command(&json!({"kind":"connect","id":id,"name":"Virtual","model":"virtual"}))
                .unwrap();
        }
        let mut sample = [0.; 25];
        sample[0] = 1.;
        sample[17] = -0.8;
        let out = m
            .command(&json!({"kind":"sample","id":2,"values":sample}))
            .unwrap();
        assert_eq!(out.sources.controllers.len(), 2);
        assert_ne!(out.frame.buttons_pressed & buttons::ENTER, 0);
        assert_eq!(out.sources.controllers[1].axes[0], -0.8);
        m.command(&json!({"kind":"show"})).unwrap();
        m.command(&json!({"kind":"select","index":1})).unwrap();
        m.command(&json!({"kind":"capture","action":"button/east"}))
            .unwrap();
        let out = m
            .command(&json!({"kind":"sample","id":1,"values":sample}))
            .unwrap();
        assert_eq!(out.frame.buttons_down, 0);
        assert!(out.sources.controllers.is_empty());
        assert_eq!(out.view["conflict"], true);
        m.command(&json!({"kind":"swap"})).unwrap();
        m.command(&json!({"kind":"close"})).unwrap();
        assert_eq!(
            m.command(&json!({"kind":"sample","id":1,"values":sample}))
                .unwrap()
                .frame
                .buttons_down,
            0
        );
        m.command(&json!({"kind":"sample","id":1,"values":vec![0.;25]}))
            .unwrap();
        assert_eq!(
            m.command(&json!({"kind":"sample","id":1,"values":sample}))
                .unwrap()
                .sources
                .controllers[0]
                .buttons[1],
            1.
        );
        m.command(&json!({"kind":"capture","action":"button/south"}))
            .unwrap();
        let out = m.command(&json!({"kind":"disconnect","id":1})).unwrap();
        assert_eq!(out.view["selected"], 0);
        assert_eq!(out.view["capture"], false);
        assert_eq!(out.sources.controllers.len(), 1);
    }
    #[test]
    fn analog_trigger_axis_capture_prefers_axis_over_companion_button() {
        let dir = tempfile::tempdir().unwrap();
        let mut m = MobileInput::load(dir.path().join("input.json")).unwrap();
        m.command(&json!({"kind":"connect","id":1,"name":"Trigger","model":"trigger"}))
            .unwrap();
        m.command(&json!({"kind":"show"})).unwrap();
        m.command(&json!({"kind":"select","index":1})).unwrap();
        m.command(&json!({"kind":"capture","action":"axis/right_trigger"}))
            .unwrap();
        let mut values = [0.; 25];
        values[6] = 0.8;
        values[21] = 0.8;
        let out = m
            .command(&json!({"kind":"sample","id":1,"values":values}))
            .unwrap();
        assert_eq!(out.view["conflict"], true);
        m.command(&json!({"kind":"swap"})).unwrap();
        assert!(matches!(
            m.settings.profile().actions["axis/right_trigger"].bindings[0],
            Binding::Axis {
                axis: PadAxis::LeftTrigger,
                ..
            }
        ));
    }
    #[test]
    fn normalization_keyboard_and_bad_packets() {
        let dir = tempfile::tempdir().unwrap();
        let mut m = MobileInput::load(dir.path().join("input.json")).unwrap();
        m.command(&json!({"kind":"connect","id":4,"name":"Test","model":"test"}))
            .unwrap();
        let mut values = [2.; 25];
        values[17] = -2.;
        values[21] = -1.;
        let out = m
            .command(&json!({"kind":"sample","id":4,"values":values}))
            .unwrap();
        assert_eq!(out.sources.controllers[0].axes[0], -1.);
        assert_eq!(out.sources.controllers[0].axes[4], 0.);
        assert!(
            m.command(&json!({"kind":"sample","id":4,"values":[0]}))
                .is_err()
        );
        m.command(&json!({"kind":"keys","down":buttons::SPACE}))
            .unwrap();
        m.command(&json!({"kind":"reset"})).unwrap();
        assert_eq!(
            m.command(&json!({"kind":"poll"}))
                .unwrap()
                .frame
                .buttons_down,
            0
        );
        m.command(&json!({"kind":"keys","down":0})).unwrap();
        assert_ne!(
            m.command(&json!({"kind":"keys","down":buttons::SPACE}))
                .unwrap()
                .frame
                .buttons_pressed,
            0
        );
    }
}
