// SPDX-License-Identifier: MPL-2.0
//! RPG_RT logical keys over host buttons, with the editor's key repeat.
use crysirror_core::service::buttons as b;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Key {
    Down = 0,
    Left,
    Right,
    Up,
    Decision,
    Cancel,
    Shift,
    N0,
    N1,
    N2,
    N3,
    N4,
    N5,
    N6,
    N7,
    N8,
    N9,
    Plus,
    Minus,
    Mul,
    Div,
    Period,
    PageUp,
    PageDown,
}
const COUNT: usize = 24;

fn mask(k: Key) -> u64 {
    match k {
        Key::Down => b::DOWN,
        Key::Left => b::LEFT,
        Key::Right => b::RIGHT,
        Key::Up => b::UP,
        Key::Decision => b::ENTER | b::SPACE | b::KEY_Z,
        Key::Cancel => b::ESCAPE | b::KEY_C | b::KEY_V | b::KEY_B | b::KEY_N | b::INSERT | b::MOUSE_RIGHT,
        Key::Shift => b::SHIFT,
        Key::N0 => b::KEY_0,
        Key::N1 => b::KEY_1,
        Key::N2 => b::KEY_2,
        Key::N3 => b::KEY_3,
        Key::N4 => b::KEY_4,
        Key::N5 => b::KEY_5,
        Key::N6 => b::KEY_6,
        Key::N7 => b::KEY_7,
        Key::N8 => b::KEY_8,
        Key::N9 => b::KEY_9,
        Key::Plus => 0,
        Key::Minus => 0,
        Key::Mul => 0,
        Key::Div => 0,
        Key::Period => 0,
        Key::PageUp => b::PAGE_UP | b::KEY_Q,
        Key::PageDown => b::PAGE_DOWN | b::KEY_W,
    }
}
const ALL: [Key; COUNT] = [
    Key::Down,
    Key::Left,
    Key::Right,
    Key::Up,
    Key::Decision,
    Key::Cancel,
    Key::Shift,
    Key::N0,
    Key::N1,
    Key::N2,
    Key::N3,
    Key::N4,
    Key::N5,
    Key::N6,
    Key::N7,
    Key::N8,
    Key::N9,
    Key::Plus,
    Key::Minus,
    Key::Mul,
    Key::Div,
    Key::Period,
    Key::PageUp,
    Key::PageDown,
];

#[derive(Default, Clone)]
pub struct Input {
    held: [u32; COUNT],
    triggered: [bool; COUNT],
    /// Direction keys in press order; the most recent wins.
    dir_order: Vec<Key>,
}
impl Input {
    pub fn update(&mut self, down: u64, edges: u64) {
        for (i, k) in ALL.iter().enumerate() {
            let m = mask(*k);
            let is_down = m != 0 && down & m != 0;
            let edge = m != 0 && edges & m != 0;
            self.triggered[i] = edge || (is_down && self.held[i] == 0);
            if is_down || edge {
                self.held[i] = self.held[i].saturating_add(1);
            } else {
                self.held[i] = 0;
            }
            if i < 4 {
                if self.held[i] == 1 {
                    self.dir_order.retain(|d| d != k);
                    self.dir_order.push(*k);
                } else if self.held[i] == 0 {
                    self.dir_order.retain(|d| d != k);
                }
            }
        }
    }
    pub fn pressed(&self, k: Key) -> bool {
        self.held[k as usize] > 0
    }
    pub fn triggered(&self, k: Key) -> bool {
        self.triggered[k as usize]
    }
    /// Trigger plus auto-repeat after 23 frames every 4 frames.
    pub fn repeated(&self, k: Key) -> bool {
        let h = self.held[k as usize];
        self.triggered(k) || (h >= 23 && (h - 23) % 4 == 0)
    }
    /// Map direction 0..3 (up, right, down, left) of the newest held arrow.
    pub fn dir4(&self) -> Option<i32> {
        self.dir_order.last().map(|k| match k {
            Key::Up => 0,
            Key::Right => 1,
            Key::Down => 2,
            _ => 3,
        })
    }
    pub fn clear(&mut self) {
        self.triggered = [false; COUNT];
    }
}
