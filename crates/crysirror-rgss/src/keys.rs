// SPDX-License-Identifier: MPL-2.0
//! Win32 observations within the player's own virtual keyboard and pointer.
use crysirror_core::service::{InputSourcesObservation, KeyboardLockState, buttons, extended_keys};

#[derive(Default)]
pub struct Keys {
    revision: Option<u64>,
    down: u64,
    pressed: u64,
    extra: u64,
    extra_pressed: u64,
    locks: KeyboardLockState,
    /// `down`/`extra` when the current input frame was handed to the script.
    synced: (u64, u64),
    controllers: Vec<crysirror_core::service::ControllerInputSample>,
    /// Keys held by synthesized input (keybd_event/SendInput).
    injected: Vec<bool>,
}

impl Keys {
    /// Synthesize a key transition for the guest's key-state queries.
    pub fn inject(&mut self, vk: u32, down: bool) {
        if self.injected.len() != 256 {
            self.injected = vec![false; 256];
        }
        if let Some(k) = self.injected.get_mut(vk as usize & 0xff) {
            *k = down;
        }
    }
    /// Latest controller samples (Win32 joystick APIs).
    pub fn controllers(&self) -> &[crysirror_core::service::ControllerInputSample] {
        &self.controllers
    }
    pub fn observe(&mut self, sample: InputSourcesObservation, locks: KeyboardLockState) {
        self.locks = locks;
        if self.revision == Some(sample.revision) {
            return;
        }
        self.revision = Some(sample.revision);
        let src = sample.sources;
        self.pressed |=
            src.keyboard_pointer.buttons_pressed | (src.keyboard_pointer.buttons_down & !self.down);
        self.extra_pressed |= src.extended_keys & !self.extra;
        self.down = src.keyboard_pointer.buttons_down;
        self.extra = src.extended_keys;
        self.controllers = src.controllers;
    }

    /// Records the state the script's next frame observes through GetKeyState: the buttons
    /// of the frame handed to it, and the extended keys observed with it.
    pub fn sync(&mut self, frame_down: u64) {
        self.synced = (frame_down, self.extra);
    }

    pub fn read(&mut self, vk: u32, asynchronous: bool) -> i64 {
        // GetAsyncKeyState is the live state; GetKeyState the state of the current frame
        let (live, extra) = if asynchronous { (self.down, self.extra) } else { self.synced };
        let (down, edges, bit) = if let Some(bit) = buttons::windows_virtual_key(vk) {
            (live, &mut self.pressed, bit)
        } else {
            let bit = match vk {
                0x47 => extended_keys::KEY_G,
                0x4b => extended_keys::KEY_K,
                0x4f => extended_keys::KEY_O,
                0x50 => extended_keys::KEY_P,
                0x55 => extended_keys::KEY_U,
                0x58 => extended_keys::KEY_X,
                0x59 => extended_keys::KEY_Y,
                0xbd => extended_keys::MINUS,
                0xbb => extended_keys::PLUS,
                _ => 0,
            };
            (extra, &mut self.extra_pressed, bit)
        };
        let low = if asynchronous {
            let recent = *edges & bit != 0;
            *edges &= !bit;
            recent
        } else {
            match vk {
                0x14 => self.locks.caps_lock,
                0x90 => self.locks.num_lock,
                0x91 => self.locks.scroll_lock,
                _ => false,
            }
        };
        let injected = self.injected.get(vk as usize & 0xff).copied().unwrap_or(false);
        (if down & bit != 0 || injected { -32768 } else { 0 }) | i64::from(low)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crysirror_core::{service::InputSourcesFrame, state::ClientId};
    #[test]
    fn held_and_per_key_read_edges_and_toggle_are_independent() {
        let mut keys = Keys::default();
        let mut sources = InputSourcesFrame::default();
        sources.keyboard_pointer.buttons_down = buttons::LEFT;
        sources.extended_keys = extended_keys::KEY_P;
        let sample = InputSourcesObservation {
            client: ClientId(1),
            revision: 1,
            time_ms: 10,
            sources,
        };
        let locks = KeyboardLockState {
            caps_lock: true,
            ..Default::default()
        };
        keys.observe(sample.clone(), locks);
        keys.sync(buttons::LEFT);
        assert_eq!(keys.read(0x25, false), -32768);
        assert_eq!(keys.read(0x25, true), -32767);
        keys.observe(sample, locks);
        assert_eq!(keys.read(0x25, true), -32768);
        assert_eq!(keys.read(0x50, true), -32767);
        assert_eq!(keys.read(0x14, false), 1);
        assert_eq!(keys.read(0x14, true), 0);
    }

    #[test]
    fn key_state_follows_the_handed_frame_while_async_is_live() {
        let mut keys = Keys::default();
        let mut sources = InputSourcesFrame::default();
        sources.keyboard_pointer.buttons_down = buttons::RIGHT;
        let held = InputSourcesObservation { client: ClientId(1), revision: 1, time_ms: 10, sources };
        keys.observe(held, KeyboardLockState::default());
        keys.sync(buttons::RIGHT);
        let released = InputSourcesObservation { client: ClientId(1), revision: 2, time_ms: 26, sources: InputSourcesFrame::default() };
        keys.observe(released, KeyboardLockState::default());
        assert_eq!(keys.read(0x27, false), -32768);
        assert_eq!(keys.read(0x27, true) & -32768, 0);
        keys.sync(0);
        assert_eq!(keys.read(0x27, false), 0);
    }
}
