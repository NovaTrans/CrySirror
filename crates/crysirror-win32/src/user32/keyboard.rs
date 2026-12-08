// SPDX-License-Identifier: MPL-2.0
//! Japanese 106/109 keyboard (KBDJPN) scan codes, key names and the
//! layout identity the guest reports.
pub const LAYOUT: u32 = 0x0411_0411;

/// (virtual key, scan code, extended, name)
const KEYS: &[(u8, u8, bool, &str)] = &[
    (0x08, 0x0e, false, "Backspace"), (0x09, 0x0f, false, "Tab"), (0x0d, 0x1c, false, "Enter"),
    (0x10, 0x2a, false, "Shift"), (0x11, 0x1d, false, "Ctrl"), (0x12, 0x38, false, "Alt"),
    (0x13, 0x45, false, "Pause"), (0x14, 0x3a, false, "Caps Lock"), (0x15, 0x70, false, "Kana"),
    (0x19, 0x29, false, "Kanji"), (0x1b, 0x01, false, "Esc"), (0x1c, 0x79, false, "Convert"),
    (0x1d, 0x7b, false, "Nonconvert"), (0x20, 0x39, false, "Space"), (0x21, 0x49, true, "Page Up"),
    (0x22, 0x51, true, "Page Down"), (0x23, 0x4f, true, "End"), (0x24, 0x47, true, "Home"),
    (0x25, 0x4b, true, "Left"), (0x26, 0x48, true, "Up"), (0x27, 0x4d, true, "Right"),
    (0x28, 0x50, true, "Down"), (0x2c, 0x37, true, "Prnt Scrn"), (0x2d, 0x52, true, "Insert"),
    (0x2e, 0x53, true, "Delete"),
    (0x30, 0x0b, false, "0"), (0x31, 0x02, false, "1"), (0x32, 0x03, false, "2"), (0x33, 0x04, false, "3"),
    (0x34, 0x05, false, "4"), (0x35, 0x06, false, "5"), (0x36, 0x07, false, "6"), (0x37, 0x08, false, "7"),
    (0x38, 0x09, false, "8"), (0x39, 0x0a, false, "9"),
    (0x41, 0x1e, false, "A"), (0x42, 0x30, false, "B"), (0x43, 0x2e, false, "C"), (0x44, 0x20, false, "D"),
    (0x45, 0x12, false, "E"), (0x46, 0x21, false, "F"), (0x47, 0x22, false, "G"), (0x48, 0x23, false, "H"),
    (0x49, 0x17, false, "I"), (0x4a, 0x24, false, "J"), (0x4b, 0x25, false, "K"), (0x4c, 0x26, false, "L"),
    (0x4d, 0x32, false, "M"), (0x4e, 0x31, false, "N"), (0x4f, 0x18, false, "O"), (0x50, 0x19, false, "P"),
    (0x51, 0x10, false, "Q"), (0x52, 0x13, false, "R"), (0x53, 0x1f, false, "S"), (0x54, 0x14, false, "T"),
    (0x55, 0x16, false, "U"), (0x56, 0x2f, false, "V"), (0x57, 0x11, false, "W"), (0x58, 0x2d, false, "X"),
    (0x59, 0x15, false, "Y"), (0x5a, 0x2c, false, "Z"),
    (0x5b, 0x5b, true, "Left Windows"), (0x5c, 0x5c, true, "Right Windows"), (0x5d, 0x5d, true, "Application"),
    (0x60, 0x52, false, "Num 0"), (0x61, 0x4f, false, "Num 1"), (0x62, 0x50, false, "Num 2"),
    (0x63, 0x51, false, "Num 3"), (0x64, 0x4b, false, "Num 4"), (0x65, 0x4c, false, "Num 5"),
    (0x66, 0x4d, false, "Num 6"), (0x67, 0x47, false, "Num 7"), (0x68, 0x48, false, "Num 8"),
    (0x69, 0x49, false, "Num 9"), (0x6a, 0x37, false, "Num *"), (0x6b, 0x4e, false, "Num +"),
    (0x6d, 0x4a, false, "Num -"), (0x6e, 0x53, false, "Num Del"), (0x6f, 0x35, true, "Num /"),
    (0x70, 0x3b, false, "F1"), (0x71, 0x3c, false, "F2"), (0x72, 0x3d, false, "F3"), (0x73, 0x3e, false, "F4"),
    (0x74, 0x3f, false, "F5"), (0x75, 0x40, false, "F6"), (0x76, 0x41, false, "F7"), (0x77, 0x42, false, "F8"),
    (0x78, 0x43, false, "F9"), (0x79, 0x44, false, "F10"), (0x7a, 0x57, false, "F11"), (0x7b, 0x58, false, "F12"),
    (0x90, 0x45, true, "Num Lock"), (0x91, 0x46, false, "Scroll Lock"),
    (0xa0, 0x2a, false, "Shift"), (0xa1, 0x36, false, "Right Shift"), (0xa2, 0x1d, false, "Ctrl"),
    (0xa3, 0x1d, true, "Right Ctrl"), (0xa4, 0x38, false, "Alt"), (0xa5, 0x38, true, "Right Alt"),
    (0xba, 0x28, false, ":"), (0xbb, 0x27, false, ";"), (0xbc, 0x33, false, ","), (0xbd, 0x0c, false, "-"),
    (0xbe, 0x34, false, "."), (0xbf, 0x35, false, "/"), (0xc0, 0x1a, false, "@"), (0xdb, 0x1b, false, "["),
    (0xdc, 0x7d, false, "\\"), (0xdd, 0x2b, false, "]"), (0xde, 0x0d, false, "^"), (0xe2, 0x73, false, "\\"),
    (0xf0, 0x3a, false, "Caps Lock"), (0xf2, 0x70, false, "Hiragana"), (0xf3, 0x29, false, "Hankaku"),
    (0xf4, 0x29, false, "Zenkaku"),
];

/// (virtual key, scan code, extended, name) of every key on the layout.
pub fn keys() -> &'static [(u8, u8, bool, &'static str)] {
    KEYS
}

/// MapVirtualKey for MAPVK_VK_TO_VSC (0), VSC_TO_VK (1), VK_TO_CHAR (2),
/// VSC_TO_VK_EX (3) and VK_TO_VSC_EX (4).
pub fn map_virtual_key(code: u32, kind: u32) -> u32 {
    match kind {
        0 | 4 => {
            let vk = match code {
                0x10 => 0xa0,
                0x11 => 0xa2,
                0x12 => 0xa4,
                c => c,
            };
            KEYS.iter()
                .find(|k| u32::from(k.0) == vk)
                .map_or(0, |k| u32::from(k.1) | if kind == 4 && k.2 { 0xe000 } else { 0 })
        }
        1 | 3 => {
            let extended = code & 0xff00 == 0xe000;
            let scan = code & 0xff;
            KEYS.iter()
                .filter(|k| u32::from(k.1) == scan && (kind == 1 || k.2 == extended))
                .find(|k| if kind == 1 { !matches!(k.0, 0xa0..=0xa5) } else { matches!(k.0, 0xa0..=0xa5) || !matches!(k.0, 0x10..=0x12) })
                .map_or(0, |k| u32::from(k.0))
        }
        2 => match code {
            0x30..=0x39 | 0x41..=0x5a => code,
            0x60..=0x69 => code - 0x30,
            0x6a => u32::from(b'*'),
            0x6b => u32::from(b'+'),
            0x6d => u32::from(b'-'),
            0x6e => u32::from(b'.'),
            0x6f => u32::from(b'/'),
            0x08 | 0x09 | 0x0d | 0x1b | 0x20 => code,
            0xba => u32::from(b':'),
            0xbb => u32::from(b';'),
            0xbc => u32::from(b','),
            0xbd => u32::from(b'-'),
            0xbe => u32::from(b'.'),
            0xbf => u32::from(b'/'),
            0xc0 => u32::from(b'@'),
            0xdb => u32::from(b'['),
            0xdc | 0xe2 => u32::from(b'\\'),
            0xdd => u32::from(b']'),
            0xde => u32::from(b'^'),
            _ => 0,
        },
        _ => 0,
    }
}

/// GetKeyNameText from a WM_KEYDOWN lParam (bits 16-23 scan code, bit 24
/// extended, bit 25 "don't care" about left/right).
pub fn key_name(lparam: u32) -> Option<&'static str> {
    let scan = (lparam >> 16 & 0xff) as u8;
    let extended = lparam >> 24 & 1 != 0;
    let found = KEYS.iter().find(|k| k.1 == scan && k.2 == extended)?;
    Some(found.3)
}

/// GetKeyboardType: Japanese keyboard, 106/109-key subtype, 12 function keys.
pub fn keyboard_type(which: u32) -> u32 {
    match which {
        0 => 7,
        1 => 2,
        2 => 12,
        _ => 0,
    }
}

/// Shifted characters of the JIS layout for the unshifted base character.
fn shifted(c: u8) -> u8 {
    match c {
        b'1' => b'!', b'2' => b'"', b'3' => b'#', b'4' => b'$', b'5' => b'%', b'6' => b'&',
        b'7' => b'\'', b'8' => b'(', b'9' => b')', b'-' => b'=', b'^' => b'~', b'\\' => b'|',
        b'@' => b'`', b'[' => b'{', b';' => b'+', b':' => b'*', b']' => b'}', b',' => b'<',
        b'.' => b'>', b'/' => b'?', other => other,
    }
}

/// ToUnicode/ToAscii for the JIS layout: the character a virtual key
/// produces with a 256-byte key state (bit 7 down, bit 0 toggled).
/// Ctrl with a letter gives the control code; Ctrl with Alt gives nothing.
pub fn to_char(vk: u32, state: &[u8]) -> Option<u16> {
    let down = |k: usize| state.get(k).is_some_and(|s| s & 0x80 != 0);
    let toggled = |k: usize| state.get(k).is_some_and(|s| s & 1 != 0);
    let (shift, ctrl, alt) = (down(0x10), down(0x11), down(0x12));
    if ctrl && alt {
        return None;
    }
    let base = map_virtual_key(vk, 2);
    if base == 0 {
        return None;
    }
    let b = base as u8;
    if ctrl {
        return match b {
            b'A'..=b'Z' => Some(u16::from(b - b'A' + 1)),
            b'@' => Some(0),
            b'[' => Some(0x1b),
            b'\\' => Some(0x1c),
            b']' => Some(0x1d),
            b'^' => Some(0x1e),
            0x08 => Some(0x7f),
            0x0d => Some(0x0a),
            _ => None,
        };
    }
    // numeric keypad keys keep their character
    if (0x60..=0x6f).contains(&vk) {
        return Some(u16::from(b));
    }
    Some(u16::from(match b {
        b'A'..=b'Z' => {
            if shift != toggled(0x14) { b } else { b + 32 }
        }
        c if shift => shifted(c),
        c => c,
    }))
}

/// VkKeyScan: the virtual key in the low byte and the shift state
/// (1 Shift, 2 Ctrl, 4 Alt) in the high byte; 0xffff when no key types it.
pub fn vk_key_scan(ch: u16) -> u16 {
    if ch < 0x20 {
        return match ch {
            0x08 | 0x09 | 0x0d | 0x1b => ch,
            0x01..=0x1a => 0x200 | (ch + 0x40),
            _ => 0xffff,
        };
    }
    let Ok(c) = u8::try_from(ch) else { return 0xffff };
    for vk in (0x20u32..0xe3).filter(|v| !(0x60..=0x6f).contains(v)) {
        let base = map_virtual_key(vk, 2);
        if base == 0 {
            continue;
        }
        let b = base as u8;
        if b.is_ascii_uppercase() {
            if c == b {
                return 0x100 | vk as u16;
            }
            if c == b + 32 {
                return vk as u16;
            }
            continue;
        }
        if c == b {
            return vk as u16;
        }
        if shifted(b) != b && c == shifted(b) {
            return 0x100 | vk as u16;
        }
    }
    0xffff
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn characters_round_trip() {
        let mut state = [0u8; 256];
        assert_eq!(to_char(0x41, &state), Some(u16::from(b'a')));
        state[0x10] = 0x80;
        assert_eq!(to_char(0x41, &state), Some(u16::from(b'A')));
        assert_eq!(to_char(0x32, &state), Some(u16::from(b'"')));
        state[0x10] = 0;
        state[0x11] = 0x80;
        assert_eq!(to_char(0x43, &state), Some(3));
        assert_eq!(vk_key_scan(u16::from(b'a')), 0x41);
        assert_eq!(vk_key_scan(u16::from(b'A')), 0x141);
        assert_eq!(vk_key_scan(u16::from(b'"')), 0x132);
        assert_eq!(vk_key_scan(u16::from(b'@')), 0xc0);
    }
}
