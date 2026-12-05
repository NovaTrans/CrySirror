// SPDX-License-Identifier: MPL-2.0
use super::{InputState, key_code};
use crate::managed::Value as Field;
use crate::native::{
    R,
    assets::{Files, Source},
};
use anyhow::Context;
use crysirror_core::service::{InputFrame, buttons};
use glam::Vec2;
use std::sync::LazyLock;

#[derive(Clone, Debug)]
pub(super) struct Axis {
    name: String,
    positive: [Option<i32>; 2],
    negative: [Option<i32>; 2],
    kind: i64,
    coordinate: i64,
    gravity: f32,
    sensitivity: f32,
    snap: bool,
    invert: bool,
    raw: f32,
    value: f32,
}

fn absent(name: &str) -> crysirror_dotnet::clr::Error {
    crysirror_dotnet::clr::Error::Managed {
        type_name: "System.ArgumentException".into(),
        message: format!("Input Axis {name} is not set up."),
        stack_trace: Vec::new(),
    }
}

static KEYS: LazyLock<Vec<(u64, i32)>> = LazyLock::new(|| {
    buttons::NAMES
        .iter()
        .filter_map(|&(name, mask)| {
            let unity_name = match mask {
                buttons::SHIFT => "left shift",
                buttons::CTRL => "left ctrl",
                buttons::ALT => "left alt",
                buttons::PAGE_UP => "page up",
                buttons::PAGE_DOWN => "page down",
                buttons::MOUSE_LEFT => "mouse 0",
                buttons::MOUSE_RIGHT => "mouse 1",
                buttons::MOUSE_MIDDLE => "mouse 2",
                _ => name,
            };
            key_code(unity_name).map(|code| (mask, code))
        })
        .collect()
});

impl InputState {
    pub(crate) fn load(files: &Files, file: usize) -> anyhow::Result<Self> {
        let mut result = Self::default();
        let Some(info) = files.files[file]
            .file
            .objects
            .iter()
            .find(|o| o.class_id == 13)
        else {
            return Ok(result);
        };
        let source = Source {
            file,
            path_id: info.path_id,
        };
        if files.tree(source).is_none() {
            return Ok(result);
        }
        let fields = files.decode(source)?;
        for axis in fields.array("m_Axes").context("InputManager.m_Axes")? {
            let Field::Struct(a) = axis else {
                anyhow::bail!("invalid InputAxis record")
            };
            let key = |field| a.string(field).and_then(key_code);
            result.axes.push(Axis {
                name: a.string("m_Name").context("InputAxis.m_Name")?.to_owned(),
                positive: [key("positiveButton"), key("altPositiveButton")],
                negative: [key("negativeButton"), key("altNegativeButton")],
                gravity: a.float("gravity").context("InputAxis.gravity")? as f32,
                sensitivity: a.float("sensitivity").context("InputAxis.sensitivity")? as f32,
                snap: a.bool("snap").unwrap_or(false),
                invert: a.bool("invert").unwrap_or(false),
                kind: a.int("type").context("InputAxis.type")?,
                coordinate: a.int("axis").context("InputAxis.axis")?,
                raw: 0.,
                value: 0.,
            });
        }
        Ok(result)
    }

    pub(crate) fn update_axes(&mut self, dt: f32) {
        for axis in &mut self.axes {
            let sign = if axis.invert { -1. } else { 1. };
            if axis.kind == 0 {
                let held =
                    |keys: &[Option<i32>]| keys.iter().flatten().any(|key| self.keys.contains(key));
                axis.raw = sign
                    * (i32::from(held(&axis.positive)) - i32::from(held(&axis.negative))) as f32;
                if axis.snap && axis.value * axis.raw < 0. {
                    axis.value = 0.;
                }
                let rate = if axis.raw == 0. {
                    axis.gravity
                } else {
                    axis.sensitivity
                };
                let limit = (rate * dt).max(0.);
                axis.value += (axis.raw - axis.value).clamp(-limit, limit);
            } else if axis.kind == 1 {
                axis.raw = sign
                    * axis.sensitivity
                    * match axis.coordinate {
                        0 => self.mouse_delta.x,
                        1 => self.mouse_delta.y,
                        2 => self.scroll.y,
                        _ => 0.,
                    };
                axis.value = axis.raw;
            }
            // No joystick axes are sampled on the current InputFrame contract.
        }
    }

    pub(super) fn axis_value(&self, name: &str, raw: bool) -> R<f32> {
        self.axes
            .iter()
            .filter(|a| a.name == name)
            .map(|a| if raw { a.raw } else { a.value })
            .reduce(|a, b| if b.abs() > a.abs() { b } else { a })
            .ok_or_else(|| absent(name))
    }

    pub(super) fn axis_button(&self, name: &str, edge: usize) -> R<bool> {
        let keys = match edge {
            0 => &self.keys,
            1 => &self.keys_down,
            _ => &self.keys_up,
        };
        self.axes
            .iter()
            .filter(|a| a.name == name)
            .map(|a| a.positive.iter().flatten().any(|key| keys.contains(key)))
            .reduce(|a, b| a || b)
            .ok_or_else(|| absent(name))
    }
    /// Host pointer coordinates use the canvas top-left. Unity uses the
    /// bottom-left, including when a cursor moves outside the game window.
    pub(crate) fn receive(&mut self, input: InputFrame, height: f32) {
        self.mouse = Vec2::new(input.pointer_x as f32, height - input.pointer_y as f32);
        self.mouse_delta = self
            .last_mouse
            .replace(self.mouse)
            .map_or(Vec2::ZERO, |last| self.mouse - last);
        self.keys_down.clear();
        self.keys_up.clear();
        for &(mask, code) in KEYS.iter() {
            let was_down = self.keys.contains(&code);
            let down = input.buttons_down & mask != 0;
            let pressed = !was_down && (down || input.buttons_pressed & mask != 0);
            if pressed {
                self.keys_down.insert(code);
            }
            if !down && (was_down || pressed) {
                self.keys_up.insert(code);
            }
            if down {
                self.keys.insert(code);
            } else if was_down {
                self.keys.remove(&code);
            }
        }
        for (index, code) in [323, 324, 325].into_iter().enumerate() {
            self.buttons[index] = self.keys.contains(&code);
            self.pressed[index] = self.keys_down.contains(&code);
            self.released[index] = self.keys_up.contains(&code);
        }
        self.scroll.y = i32::from(input.buttons_pressed & buttons::WHEEL_UP != 0) as f32
            - i32::from(input.buttons_pressed & buttons::WHEEL_DOWN != 0) as f32;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_edges_match_unity_keyboard_and_mouse_queries() {
        let mut state = InputState::default();
        let frame = InputFrame {
            buttons_down: buttons::MOUSE_LEFT | buttons::ESCAPE,
            buttons_pressed: buttons::MOUSE_LEFT | buttons::ESCAPE | buttons::WHEEL_DOWN,
            pointer_x: 70,
            pointer_y: 10,
        };
        state.receive(frame, 720.);
        assert_eq!(state.mouse, Vec2::new(70., 710.));
        assert_eq!(state.scroll.y, -1.);
        assert!(state.buttons[0] && state.pressed[0] && state.keys_down.contains(&27));
        state.receive(
            InputFrame {
                buttons_pressed: 0,
                ..frame
            },
            720.,
        );
        assert!(state.buttons[0] && !state.pressed[0] && state.keys.contains(&27));
        assert!(state.keys_down.is_empty());
        state.receive(InputFrame::default(), 720.);
        assert!(state.released[0] && state.keys_up.contains(&27));
        state.receive(
            InputFrame {
                buttons_pressed: buttons::MOUSE_RIGHT,
                ..Default::default()
            },
            720.,
        );
        assert!(state.pressed[1] && state.released[1] && !state.buttons[1]);
    }
}
