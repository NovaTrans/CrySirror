// SPDX-License-Identifier: MPL-2.0
//! Translates CrySirror [`InputFrame`] samples into CMVS 128-code [`InputState`]
//! (0x140056780 keyboard/mouse code table).
use crysirror_cmvs_native::cmvs_host::InputState;
use crysirror_core::service::{InputFrame, buttons};

/// CrySirror `buttons::*` bits mapped to CMVS input codes (`0..128`).
const BUTTON_TO_CODE: &[(u64, usize)] = &[
    (buttons::MOUSE_LEFT, 1),
    (buttons::MOUSE_MIDDLE, 2),
    (buttons::MOUSE_RIGHT, 3),
    (buttons::BACKSPACE, 20),
    (buttons::TAB, 21),
    (buttons::ENTER, 22),
    (buttons::SHIFT, 23),
    (buttons::CTRL, 24),
    (buttons::ESCAPE, 25),
    (buttons::SPACE, 26),
    (buttons::PAGE_UP, 27),
    (buttons::PAGE_DOWN, 28),
    (buttons::END, 29),
    (buttons::HOME, 30),
    (buttons::INSERT, 31),
    (buttons::DELETE, 32),
    (buttons::UP, 33),
    (buttons::DOWN, 34),
    (buttons::LEFT, 35),
    (buttons::RIGHT, 36),
    (buttons::F1, 52),
    (buttons::F2, 53),
    (buttons::F3, 54),
    (buttons::F4, 55),
    (buttons::F5, 56),
    (buttons::F6, 57),
    (buttons::F7, 58),
    (buttons::F8, 59),
    (buttons::F9, 60),
    (buttons::F10, 61),
    (buttons::F11, 62),
    (buttons::F12, 63),
    (buttons::KEY_0, 76),
    (buttons::KEY_1, 77),
    (buttons::KEY_2, 78),
    (buttons::KEY_3, 79),
    (buttons::KEY_4, 80),
    (buttons::KEY_5, 81),
    (buttons::KEY_6, 82),
    (buttons::KEY_7, 83),
    (buttons::KEY_8, 84),
    (buttons::KEY_9, 85),
    (buttons::KEY_A, 86),
    (buttons::KEY_C, 88),
    (buttons::KEY_D, 89),
    (buttons::KEY_E, 90),
    (buttons::KEY_F, 91),
    (buttons::KEY_H, 93),
    (buttons::KEY_I, 94),
    (buttons::KEY_J, 95),
    (buttons::KEY_L, 97),
    (buttons::KEY_M, 98),
    (buttons::KEY_Q, 102),
    (buttons::KEY_R, 103),
    (buttons::KEY_S, 104),
    (buttons::KEY_W, 108),
    (buttons::KEY_Z, 111),
];

const WHEEL_UP_CODE: usize = 4;
const WHEEL_DOWN_CODE: usize = 5;

/// Applies a batch of host [`InputFrame`] samples into `state`.
/// Sub-frame presses (`buttons_pressed`) are latched as pulses so quick clicks
/// and wheel notches between VM ticks are never dropped.
pub fn apply_input_frame(state: &mut InputState, frame: &InputFrame) {
    state.set_pointer(frame.pointer_x, frame.pointer_y);
    for &(bit, code) in BUTTON_TO_CODE {
        let held = (frame.buttons_down & bit) != 0;
        let _ = state.set_key(code, held);
        if (frame.buttons_pressed & bit) != 0 {
            let _ = state.pulse(code);
        }
    }
    if ((frame.buttons_pressed | frame.buttons_down) & buttons::WHEEL_UP) != 0 {
        let _ = state.pulse(WHEEL_UP_CODE);
    }
    if ((frame.buttons_pressed | frame.buttons_down) & buttons::WHEEL_DOWN) != 0 {
        let _ = state.pulse(WHEEL_DOWN_CODE);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crysirror_cmvs_native::host::input::{ActionInput, KeyBindings};

    #[test]
    fn translates_mouse_wheel_and_keys_into_cmvs_codes() {
        let bindings = KeyBindings::parse(
            "[KEY_FUNCTION_01]\nKEY_DATA_01=1\nKEY_DATA_02=22\n[KEY_FUNCTION_02]\nKEY_DATA_01=3\nKEY_DATA_02=25\n[KEY_FUNCTION_09]\nKEY_DATA_01=24\n",
        )
        .unwrap();
        let mut state = InputState::new();
        let mut actions = ActionInput::default();

        // Sub-frame click + wheel up.
        apply_input_frame(
            &mut state,
            &InputFrame {
                buttons_down: buttons::CTRL,
                buttons_pressed: buttons::MOUSE_LEFT | buttons::WHEEL_UP | buttons::CTRL,
                pointer_x: 320,
                pointer_y: 240,
            },
        );
        state.sample(&bindings, &mut actions);
        assert_eq!(actions.pointer(), [320, 240]);
        assert!(actions.pressed(0)); // left click
        assert!(actions.held(8)); // ctrl
        assert!(actions.mouse(2)[2]); // wheel up pulse

        // Next frame without buttons_pressed: left click released, ctrl still held.
        apply_input_frame(
            &mut state,
            &InputFrame {
                buttons_down: buttons::CTRL,
                buttons_pressed: 0,
                pointer_x: 320,
                pointer_y: 240,
            },
        );
        state.sample(&bindings, &mut actions);
        assert!(!actions.pressed(0));
        assert!(actions.held(8));
        assert!(!actions.mouse(2)[2]);
    }
}
