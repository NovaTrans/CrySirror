// SPDX-License-Identifier: MPL-2.0
//! Unity's per-player keyboard composition and committed text over the
//! presenter's client-scoped text input session.
use super::{Engine, Shared, on};
use crate::native::host as guest_error;
use crysirror_core::{
    Error,
    service::{HostServices, TextInputSessionHandle, TextInputSessionSpec},
    state::ClientId,
};
use crysirror_dotnet::clr::{Runtime, Value};
use glam::Vec2;
use std::sync::Arc;

#[derive(Clone, Debug, Default)]
pub(crate) struct Ime {
    mode: i32,
    field: bool,
    requested: bool,
    cursor: Option<Vec2>,
    preedit: Arc<String>,
}

#[derive(Default)]
pub(crate) struct TextSession {
    handle: Option<TextInputSessionHandle>,
}

impl TextSession {
    pub(crate) fn poll(
        &mut self,
        e: &Engine,
        host: &mut dyn HostServices,
        client: ClientId,
    ) -> anyhow::Result<()> {
        let (capture, spec) = {
            let mut input = e.input()?;
            let ime = &mut input.ime;
            let capture = std::mem::take(&mut ime.requested) || ime.field || ime.mode == 1;
            let spec = TextInputSessionSpec {
                capture,
                ime_allowed: ime.mode == 1 || (ime.mode == 0 && ime.field),
                cursor_area: ime.cursor.map(|p| {
                    let pixel = |v: f32| v.round().clamp(-16777216., 16777216.) as i32;
                    [pixel(p.x), pixel(p.y), 1, 1]
                }),
                ..Default::default()
            };
            (capture, spec)
        };
        if !capture {
            if let Some(handle) = self.handle {
                match host.release_text_input_session(client, handle) {
                    Ok(()) | Err(Error::NotFound) => (),
                    Err(err) => return Err(err.into()),
                }
                self.handle = None;
                e.input()?.ime.preedit = Default::default();
            }
            return Ok(());
        }
        let handle = match self.handle {
            Some(handle) => handle,
            None => match host.open_text_input_session(client, spec.clone()) {
                Ok(handle) => {
                    self.handle = Some(handle);
                    handle
                }
                Err(
                    Error::Unsupported("text input presenter")
                    | Error::Limit("text input focus lease"),
                ) => return Ok(()),
                Err(err) => return Err(err.into()),
            },
        };
        let mut info = match host.text_input_session_info(client, handle) {
            Ok(info) => info,
            Err(Error::NotFound) => {
                self.handle = None;
                e.input()?.ime.preedit = Default::default();
                return Ok(());
            }
            Err(err) => return Err(err.into()),
        };
        if info.spec != spec {
            match host.configure_text_input_session(client, handle, spec) {
                Ok(()) => (),
                Err(
                    Error::Unsupported("text input presenter")
                    | Error::Limit("text input focus lease"),
                ) => {
                    e.input()?.ime.preedit = Default::default();
                    return Ok(());
                }
                Err(err) => return Err(err.into()),
            }
            info = host.text_input_session_info(client, handle)?;
        }
        let mut input = e.input()?;
        input.ime.preedit = if info.focused && info.spec.ime_allowed {
            info.preedit
        } else {
            Default::default()
        };
        if !info.committed.is_empty() {
            let committed = host.take_text_input_committed(client, handle)?;
            input.text.push_str(&committed);
        }
        Ok(())
    }
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    const INPUT: &str = "UnityEngine.Input";
    for class in [INPUT, "UnityEngine.GUIUtility"] {
        on(
            vm,
            e,
            class,
            &["get_compositionString"],
            0,
            true,
            |e, vm, _| {
                let value = {
                    let mut input = e.input()?;
                    input.ime.requested = true;
                    input.ime.preedit.clone()
                };
                e.string(vm, &value)
            },
        );
        on(
            vm,
            e,
            class,
            &[
                "INTERNAL_get_compositionCursorPos",
                "get_compositionCursorPos_Injected",
            ],
            1,
            true,
            |e, vm, a| {
                let point = e.input()?.ime.cursor.unwrap_or_default();
                e.layouts.put_vec2(vm, &a[0], point)?;
                Ok(None)
            },
        );
        on(
            vm,
            e,
            class,
            &[
                "INTERNAL_set_compositionCursorPos",
                "set_compositionCursorPos_Injected",
            ],
            1,
            true,
            |e, vm, a| {
                let point = e.layouts.vec2(vm, &a[0])?;
                let mut input = e.input()?;
                input.ime.cursor = Some(point);
                Ok(None)
            },
        );
    }
    on(vm, e, INPUT, &["get_inputString"], 0, true, |e, vm, _| {
        let text = {
            let mut input = e.input()?;
            input.ime.requested = true;
            let mut text: String = input.text.chars().filter(char::is_ascii).collect();
            if input.ime.preedit.is_empty() {
                if input.keys_down.contains(&8) {
                    text.push('\u{8}');
                }
                if input.keys_down.contains(&13) || input.keys_down.contains(&271) {
                    text.push('\n');
                }
            }
            text
        };
        e.string(vm, &text)
    });
    on(
        vm,
        e,
        INPUT,
        &["get_imeCompositionMode"],
        0,
        true,
        |e, _, _| Ok(Some(Value::I32(e.input()?.ime.mode))),
    );
    on(
        vm,
        e,
        INPUT,
        &["set_imeCompositionMode"],
        1,
        true,
        |e, _, a| {
            let value = a[0].as_i32()?;
            if !(0..=2).contains(&value) {
                return Err(guest_error(format!(
                    "unsupported IMECompositionMode {value}"
                )));
            }
            let mut input = e.input()?;
            input.ime.mode = value;
            if value == 2 {
                input.ime.preedit = Default::default();
            }
            Ok(None)
        },
    );
    on(
        vm,
        e,
        "UnityEngine.GUIUtility",
        &["set_textFieldInput"],
        1,
        true,
        |e, _, a| {
            e.input()?.ime.field = a[0].as_i32()? != 0;
            Ok(None)
        },
    );
}
