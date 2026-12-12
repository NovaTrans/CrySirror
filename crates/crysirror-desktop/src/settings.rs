// SPDX-License-Identifier: MPL-2.0
use anyhow::Result;
use crysirror_input_settings::{Settings, config_path, native::Frontend};
pub struct Host {
    pub model: Settings,
    ui: Option<Frontend>,
    was_visible: bool,
    pub lifecycle: std::collections::BTreeMap<u32, crysirror_engine::input_api::GamepadEvent>,
}
impl Host {
    pub fn new() -> Result<Self> {
        Ok(Self {
            model: Settings::load(config_path())?,
            ui: None,
            was_visible: false,
            lifecycle: Default::default(),
        })
    }
    pub fn initialize(&mut self) -> Result<()> {
        if self.ui.is_none() {
            self.ui = Some(Frontend::new()?);
        }
        Ok(())
    }
    pub fn show(&mut self) {
        if let Some(ui) = &mut self.ui {
            ui.show(&mut self.model);
        }
    }
    pub fn pump(&mut self) -> bool {
        if let Some(ui) = &mut self.ui {
            ui.pump(&mut self.model);
        }
        let changed = self.was_visible != self.model.visible;
        self.was_visible = self.model.visible;
        changed
    }
}

// The SwiftUI application has its own event loop. This owner stays on its main
// thread; only checked logical samples cross into the embedded session worker.
struct NativeApp {
    host: Host,
    source: crysirror_input_settings::native::DeviceBackend,
    navigation: crysirror_engine::input_api::ActionMap,
    input: crysirror_core::service::InputFrame,
    ready: bool,
}
thread_local! {static APP:std::cell::RefCell<Option<NativeApp>>=const {std::cell::RefCell::new(None)};}
pub fn application_input(
    op: &str,
    x: f64,
    y: f64,
    down: u64,
) -> Result<(
    crysirror_core::service::InputFrame,
    crysirror_core::service::InputSourcesFrame,
    Vec<crysirror_engine::input_api::GamepadEvent>,
)> {
    use crysirror_core::service::{InputFrame, InputSourcesFrame};
    APP.with(|cell| {
        let mut state = cell.borrow_mut();
        if state.is_none() {
            let mut host = Host::new()?;
            host.initialize()?;
            *state = Some(NativeApp {
                host,
                source: crysirror_input_settings::native::DeviceBackend::start()?,
                navigation: Default::default(),
                input: Default::default(),
                ready: false,
            });
        }
        let app = state.as_mut().unwrap();
        match op {
            "show" => {
                app.host.show();
                app.input = InputFrame::default();
                app.navigation.reset_devices();
            }
            "input" => {
                app.input.buttons_pressed |= down & !app.input.buttons_down;
                app.input.buttons_down = down;
                app.input.pointer_x = x as i32;
                app.input.pointer_y = y as i32;
            }
            "reset" => {
                app.input = InputFrame::default();
                app.host.model.reset_controls();
                app.navigation.reset_devices();
                app.source.reset_controls();
            }
            "poll" => {}
            _ => anyhow::bail!("unknown native settings operation"),
        }
        app.host.pump();
        let raw = match app.source.poll() {
            Ok(Some(e)) => {
                app.ready = true;
                e
            }
            Ok(None) => vec![],
            Err(e) => {
                app.ready = false;
                app.host.model.status = format!("Controller backend unavailable: {e:#}");
                app.navigation
                    .controller_samples()
                    .iter()
                    .map(|p| crysirror_engine::input_api::GamepadEvent::Disconnected { id: p.id })
                    .collect()
            }
        };
        let events = app.host.model.events(&raw, app.source.devices())?;
        for e in &events {
            app.navigation.inject_gamepad(*e)?;
        }
        let mut frame = if app.host.model.visible {
            InputFrame::default()
        } else {
            app.host.model.keyboard(app.input)?
        };
        app.input.buttons_pressed = 0;
        let sources = InputSourcesFrame {
            keyboard_pointer: frame,
            controller_backend: app.ready,
            controllers: if app.host.model.visible {
                vec![]
            } else {
                app.navigation.controller_samples()
            },
            extended_keys: 0,
        };
        let (d, p) = app.navigation.navigation_buttons();
        if !app.host.model.visible {
            frame.buttons_down |= d;
            frame.buttons_pressed |= p;
        }
        Ok((frame, sources, events))
    })
}
