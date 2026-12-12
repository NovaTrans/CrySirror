// SPDX-License-Identifier: MPL-2.0
//! Main-thread native widgets; no handles cross into game state.
use super::*;
use std::{
    ffi::{CString, c_char},
    marker::PhantomData,
    rc::Rc,
};
unsafe extern "C" {
    fn cs_init() -> i32;
    fn cs_show();
    fn cs_visible() -> i32;
    fn cs_pump();
    fn cs_standalone_pump();
    fn cs_destroy();
    fn cs_poll(kind: *mut i32, value: *mut i32) -> i32;
    fn cs_update(
        d: *const c_char,
        selected: i32,
        slot: i32,
        a: *const c_char,
        l: *const c_char,
        s: *const c_char,
        v: *const f64,
        capture: i32,
    );
}
pub struct Frontend {
    keys: u64,
    previous: u64,
    pressed: u64,
    _main_thread: PhantomData<Rc<()>>,
}
impl Frontend {
    /// Must be created and pumped on the platform application's main thread.
    pub fn new() -> Result<Self> {
        ensure!(
            unsafe { cs_init() } != 0,
            "native settings toolkit could not initialize"
        );
        Ok(Self {
            keys: 0,
            previous: 0,
            pressed: 0,
            _main_thread: PhantomData,
        })
    }
    pub fn show(&mut self, model: &mut Settings) {
        model.visible = true;
        unsafe { cs_show() };
        self.update(model);
    }
    pub fn pump(&mut self, model: &mut Settings) {
        unsafe { cs_pump() };
        let (mut kind, mut value) = (0, 0);
        while unsafe { cs_poll(&mut kind, &mut value) } != 0 {
            let r = match kind {
                1 => {
                    model.select(value as usize);
                    Ok(())
                }
                2 => {
                    // Enter/Space used to activate Rebind belongs to the UI.
                    model.cancel();
                    self.pressed = 0;
                    let _ = model.keyboard(InputFrame {
                        buttons_down: self.keys,
                        ..Default::default()
                    });
                    let actions = model.profile();
                    if let Some(a) = actions.actions.keys().nth(value as usize) {
                        model.start_capture(a)
                    } else {
                        Ok(())
                    }
                }
                3 => {
                    model.cancel();
                    Ok(())
                }
                4 => model.restore(),
                5 => model.resolve(),
                6 => {
                    let bit = 1u64 << (value.unsigned_abs() - 1);
                    if value > 0 {
                        self.pressed |= bit & !self.keys;
                        self.keys |= bit;
                    } else {
                        self.keys &= !bit;
                    }
                    if bit == buttons::ESCAPE && value > 0 && model.capturing() {
                        model.cancel();
                        self.keys &= !bit;
                        self.pressed &= !bit;
                    }
                    Ok(())
                }
                7 => {
                    model.close();
                    self.keys = 0;
                    self.previous = 0;
                    self.pressed = 0;
                    Ok(())
                }
                8 => model.set_slot(value as usize),
                9 => {
                    self.keys = 0;
                    self.previous = 0;
                    self.pressed = 0;
                    Ok(())
                }
                _ => Ok(()),
            };
            if let Err(e) = r {
                model.status = format!("Could not apply settings: {e:#}");
            }
        }
        if model.visible && unsafe { cs_visible() } == 0 {
            model.close();
        } else if !model.visible && unsafe { cs_visible() } != 0 {
            model.visible = true;
        }
        if model.visible {
            let input = InputFrame {
                buttons_down: self.keys,
                buttons_pressed: self.pressed | (self.keys & !self.previous),
                ..Default::default()
            };
            if let Err(e) = model.keyboard(input) {
                model.status = format!("Input: {e:#}");
            }
            self.previous = self.keys;
            self.pressed = 0;
            self.update(model);
        }
    }
    fn update(&self, m: &Settings) {
        fn c(s: String) -> CString {
            CString::new(s.replace('\0', "�")).unwrap()
        }
        let d = c(m.device_labels().join("\n"));
        let a = c(m
            .profile()
            .actions
            .iter()
            .map(|(n, s)| {
                format!(
                    "{}  ←  {}",
                    label(n.rsplit('/').next().unwrap_or(n)),
                    binding_label(&s.bindings[0])
                )
            })
            .collect::<Vec<_>>()
            .join("\n"));
        let (l, v) = m.live();
        let l = c(l);
        let s = c(m.status.clone());
        let selected = m
            .selected
            .and_then(|id| m.devices.keys().position(|k| *k == id))
            .map(|i| i + 1)
            .unwrap_or(0);
        unsafe {
            cs_update(
                d.as_ptr(),
                selected as i32,
                m.slot() as i32,
                a.as_ptr(),
                l.as_ptr(),
                s.as_ptr(),
                v.as_ptr(),
                m.capturing() as i32,
            )
        };
    }
}
impl Drop for Frontend {
    fn drop(&mut self) {
        unsafe { cs_destroy() }
    }
}
pub fn run() -> Result<()> {
    let mut model = Settings::load(config_path())?;
    let mut ui = Frontend::new()?;
    let mut backend = crysirror_gamepad::Backend::start()?;
    ui.show(&mut model);
    while model.visible {
        unsafe { cs_standalone_pump() };
        ui.pump(&mut model);
        match backend.poll() {
            Ok(Some(e)) => {
                model.events(&e, backend.devices())?;
            }
            Ok(None) => {}
            Err(e) => {
                model.status = format!("Controller backend unavailable: {e:#}");
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(16));
    }
    Ok(())
}

#[cfg(target_os = "windows")]
pub fn message_hook(msg: *const std::ffi::c_void) -> bool {
    unsafe extern "C" {
        fn cs_message(msg: *const std::ffi::c_void) -> i32;
    }
    !msg.is_null() && unsafe { cs_message(msg) != 0 }
}

pub use crysirror_gamepad::Backend as DeviceBackend;

fn label(s: &str) -> String {
    s.split('_')
        .map(|word| {
            let mut c = word.chars();
            c.next()
                .map(|x| x.to_uppercase().collect::<String>() + c.as_str())
                .unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join(" ")
}
fn binding_label(b: &Binding) -> String {
    match b {
        Binding::Key { key } => label(key),
        Binding::Button { button } => label(&token(button)),
        Binding::Axis { axis, .. } => label(&token(axis)),
    }
}
