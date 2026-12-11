// Copyright (c) 2026 CrySirror contributors. MIT; see LICENSE.
//! Window/input mapping for the implemented title archive (`pasture-title-2026-06`).
//!
//! Measured by static read of the installed binary (the program is never
//! executed). Everything here comes from the window procedure at RVA `0x448a0`
//! and the input body at `0x25b20`:
//!
//! * the pointer is `GetCursorPos` (`0x25b65`) → `ScreenToClient` (`0x25b70`)
//!   against the current `GetActiveWindow` (`0x25b9a`), and the client point is
//!   kept in two `f32` globals (`0x4a3fe8`/`0x4a3fec`, stored at `0x25b82` and
//!   `0x25b92` after `cvtdq2ps`);
//! * the client extent is re-read every poll with `GetClientRect` (`0x25b9d`)
//!   and the point must pass `PtInRect` (`0x25bad`). Outside it the body jumps
//!   over every key read (`je` at `0x25bb5`), so the latches keep their previous
//!   value instead of reporting a release;
//! * keys are read with `GetAsyncKeyState`, bit 15 meaning held (`bt ax, 0xf` at
//!   `0x25bc5`/`0x25bfb`, `test cx, ax` with `ecx = 0x8000` at `0x25c31`,
//!   `test di, ax` with `edi = 0x8000` in the window branches), at the sites
//!   listed in [`POLL_SITES`]. The IAT slot is loaded three times (`0x25bbb`,
//!   `0x44a02`, `0x44a67`) and called from 15 sites: the three mouse buttons
//!   once per poll, and the six modifier virtual keys in the two paths of the
//!   `WM_KEYDOWN` (`0x100`) branch (`0x44a1f`–`0x44ade`, `0x44b09`–`0x44b9b`).
//!   The `WM_KEYUP` (`0x101`) branch polls nothing; it latches from the key
//!   message itself;
//! * the three buttons keep a previous-poll-up flag (`0x4a3ff4`–`0x4a3ff6`)
//!   next to a sticky pressed byte (`0x4a3ff1`–`0x4a3ff3`): a press is "held
//!   now and the flag was clear", and this body never clears the pressed byte
//!   when the button goes up. The modifier branches latch the left/right state
//!   bytes at `0x4a3e88`–`0x4a3e8d` on `WM_KEYDOWN` and write their key-up
//!   siblings at `0x4a3d88`–`0x4a3d8d` on `WM_KEYUP`, so an edge there is
//!   message-driven rather than poll-driven;
//! * both key branches compare only the three modifier key codes
//!   `VK_SHIFT`/`VK_CONTROL`/`VK_MENU` (`0x10`/`0x11`/`0x12`, at `0x44a15`,
//!   `0x44a62`, `0x44ab5` and `0x44bc8`, `0x44bff`, `0x44c36`). No letter,
//!   digit, arrow or function key has a poll site or a handler branch, and the
//!   image imports no other key-state source. The port's own delivery keys
//!   ([`DELIVERY_KEYS`]) are declared as such below, not as rows of this
//!   inventory.
//!
//! One port rule sits on top of the poll: a press the host frame carries
//! without the matching held bit is kept in the sampled mask for that one
//! frame, so the frame after it produces the falling edge. The Android player
//! sends `onKeyDown`/`onKeyUp` back to back, so a zero-duration `input keyevent
//! 113` can land both inside one frame interval; the embedded session keeps the
//! press edge in a sticky mask (`crysirror-desktop`'s
//! `app::embedded::Session::input`, `m.pressed |= down & !m.down`) and leaves
//! `down` clear. Without the latch the key-up byte pair the confirm mask reads
//! (`0x438f47`–`0x438f69`) never appears and the injection is invisible to the
//! game.
//!
//! That `PtInRect` jump is the *poll's* rule, and a phone has no cursor to pass
//! it: the host reports an untouched pointer as `[-1, -1]` (`Viewport::pointer`
//! outside the letterboxed presentation), which is outside the 1280x720 canvas,
//! so a pointer-gated key read never runs there. The delivery bits have no
//! native poll site to be skipped by that jump, so [`InputMap::sample`] reads
//! them outside the gate; the measured sites keep the previous latch the jump
//! leaves them, which is the native behaviour and stays pinned by test.
//!
//! The window, event loop and device stay in `crysirror-host`; this module only
//! turns the host's held bits and client-space pointer into the poll results the
//! native tick would have computed. Focus is the host's fact, not a second latch
//! here: an unfocused frame arrives with no held bits, and the falling edges come
//! out of the same previous-mask comparison. `ShowCursor(0)` (call at `0x44f8f`)
//! is a window policy: the shared host contract has no pointer-visibility
//! request, so the port leaves pointer visibility to the host instead of
//! inventing a call.

use anyhow::{bail, Result};
use crysirror_core::service::{buttons, InputFrame};

/// Initial client extent: `RECT {0, 0, 1280, 720}` at RVA `0x776f0`, the value
/// passed to `AdjustWindowRect` at `0x44e25` before `CreateWindowExW` at
/// `0x44e61`.
///
/// The poll re-reads the live client rect with `GetClientRect` (`0x25b9d`), so a
/// resized native window tests a different rectangle. The port fixes the logical
/// canvas at this initial extent because `crysirror-host` owns window sizing.
pub const CANVAS: [i32; 2] = [1280, 720];

/// One `GetAsyncKeyState` call site: the virtual-key code the program asks for
/// and the RVA of the call. The table is the program's poll inventory, not a
/// general Win32 translation: a key without a row is never read by the game.
///
/// Measured count in this build: 15 rows from three IAT loads, not a key list;
/// the modifier codes appear twice because each branch polls its own copy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PollSite {
    pub vk: u32,
    pub rva: u32,
}

/// The measured poll sites. `1`/`2`/`4` are `VK_LBUTTON`/`VK_RBUTTON`/
/// `VK_MBUTTON`; `0xa0`–`0xa5` are the left/right shift, control and menu keys.
pub const POLL_SITES: [PollSite; 15] = [
    PollSite { vk: 0x01, rva: 0x25bc3 },
    PollSite { vk: 0x02, rva: 0x25bf9 },
    PollSite { vk: 0x04, rva: 0x25c2a },
    PollSite { vk: 0xa0, rva: 0x44a1f },
    PollSite { vk: 0xa1, rva: 0x44a3e },
    PollSite { vk: 0xa2, rva: 0x44a72 },
    PollSite { vk: 0xa3, rva: 0x44a91 },
    PollSite { vk: 0xa4, rva: 0x44abf },
    PollSite { vk: 0xa5, rva: 0x44ade },
    PollSite { vk: 0xa0, rva: 0x44b09 },
    PollSite { vk: 0xa1, rva: 0x44b21 },
    PollSite { vk: 0xa2, rva: 0x44b46 },
    PollSite { vk: 0xa3, rva: 0x44b5e },
    PollSite { vk: 0xa4, rva: 0x44b83 },
    PollSite { vk: 0xa5, rva: 0x44b9b },
];

/// Native virtual key to host held bit.
///
/// The host model has one `SHIFT`/`CTRL`/`ALT` bit while the program keeps the
/// left and right variants in separate globals (`0x4a3e88`/`0x4a3e89`,
/// `0x4a3e8a`/`0x4a3e8b`, `0x4a3e8c`/`0x4a3e8d`). The port collapses the pair
/// here; a consumer that needs the distinction must extend the host model rather
/// than re-split the mask, so the collapse stays in one place.
pub fn map_key(vk: u32) -> Result<u64> {
    Ok(match vk {
        0x01 => buttons::MOUSE_LEFT,
        0x02 => buttons::MOUSE_RIGHT,
        0x04 => buttons::MOUSE_MIDDLE,
        0xa0 | 0xa1 => buttons::SHIFT,
        0xa2 | 0xa3 => buttons::CTRL,
        0xa4 | 0xa5 => buttons::ALT,
        other => bail!(
            "Pasture input: GetAsyncKeyState key {other:#04x} has no native poll site in \
             title archive pasture-title-2026-06"
        ),
    })
}

/// The host bits the 15 measured poll sites can raise.
///
/// The `PtInRect` jump skips those reads only; this mask is what the latches
/// keep across such a frame, so a bit the program never polls cannot be carried
/// through one.
fn polled_mask() -> Result<u64> {
    let mut mask = 0;
    for site in POLL_SITES {
        mask |= map_key(site.vk)?;
    }
    Ok(mask)
}

/// Host bits the port reads on top of [`POLL_SITES`], with no native source.
///
/// The measured inventory is the program's whole key surface: no arrow, ESC,
/// letter or function key has a poll site or a handler branch (module doc). The
/// delivery frame still carries them — `platform/android`'s `MainActivity.keyMask`
/// maps the D-pad and ESC onto `buttons::LEFT`…`buttons::ESCAPE` — so the port
/// binds them itself instead of refusing the phone's only directional keys.
/// Each bit has a named consumer: the D-pad moves the title menu's selection
/// word (`title::TitleScreen::navigate`, the same `0xc4cf5a0` the hover arm
/// stores) and ESC is the cancel edge [`back_pressed`] feeds to the screens
/// whose measured cancel path is the right press.
pub const DELIVERY_KEYS: [u64; 5] = [
    buttons::LEFT,
    buttons::RIGHT,
    buttons::UP,
    buttons::DOWN,
    buttons::ESCAPE,
];

/// Whether the delivery frame carries the ESC press edge.
///
/// The item box takes its back binding as a flag (`game::ItemScreen::update`)
/// and closes unconditionally on it, so it must not receive the right button's
/// edge: that path keeps its measured hover guard (`0x4154db`) inside the body.
pub fn escape_pressed(input: &InputFrame) -> bool {
    input.buttons_pressed & buttons::ESCAPE != 0
}

/// The cancel press edge: the port's ESC key, or the right button.
///
/// The measured cancel is the right press byte (`0x4a3ff2`): it closes the DATA
/// and settings screens and clears a DATA selection (`0x423db2`, `0x42f6ec`,
/// `0x42417e`, `0x2f6ec`). ESC has no native poll site, so the port feeds that
/// same byte from the host's ESCAPE bit ([`escape_pressed`]) instead of growing
/// a second cancel state.
pub fn back_pressed(input: &InputFrame) -> bool {
    escape_pressed(input) || input.buttons_pressed & buttons::MOUSE_RIGHT != 0
}

/// What one tick's poll returns, in host-bit terms.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SampledInput {
    /// Client-space pointer, kept even when it leaves the canvas.
    pub pointer: [i32; 2],
    /// `PtInRect` result; the measured poll sites are only read while this is
    /// true.
    pub inside: bool,
    /// Latched held mask: the last accepted poll of the measured sites, plus
    /// any press this frame carried without its held bit (the one-frame latch
    /// in [`InputMap::sample`]). The delivery bits are read on every frame, so
    /// they appear here whether or not the pointer is inside the canvas.
    pub down: u64,
    /// Keys held now that were not held at the previous accepted poll.
    pub pressed: u64,
    /// Keys the previous accepted poll held that this one does not.
    ///
    /// The button body only latches presses; the falling edge comes from the
    /// host frame, so consumers must not read it as a native latch. A key the
    /// host reported as a press alone appears here on the frame after it.
    pub released: u64,
}

/// Native poll state: the last accepted held mask.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct InputMap {
    previous_down: u64,
}

impl InputMap {
    pub fn new() -> Self {
        Self::default()
    }

    /// Polls the way the native tick does: pointer first, then the button and
    /// key sites only while the pointer is inside the client extent.
    ///
    /// Outside that extent the native body jumps over every read (`je` at
    /// `0x25bb5`), leaving the latches at their previous value, so the measured
    /// sites report their last accepted mask with no edges. The delivery bits
    /// are not read at those sites: the phone's parked pointer is outside this
    /// canvas (module doc), and gating them there dropped every D-pad press the
    /// delivery frame sends before the first touch.
    pub fn sample(&mut self, input: &InputFrame) -> Result<SampledInput> {
        let pointer = [input.pointer_x, input.pointer_y];
        let inside = (0..CANVAS[0]).contains(&input.pointer_x)
            && (0..CANVAS[1]).contains(&input.pointer_y);
        let mut down = 0;
        let mut host_pressed = 0;
        if inside {
            for site in POLL_SITES {
                let bit = map_key(site.vk)?;
                if input.buttons_down & bit != 0 {
                    down |= bit;
                }
                // The host reports the press edge for clicks that end inside one
                // tick; the native poll latch alone would drop such a tap.
                if input.buttons_pressed & bit != 0 {
                    host_pressed |= bit;
                }
            }
        } else {
            down |= self.previous_down & polled_mask()?;
        }
        for bit in DELIVERY_KEYS {
            if input.buttons_down & bit != 0 {
                down |= bit;
            }
            if input.buttons_pressed & bit != 0 {
                host_pressed |= bit;
            }
        }
        // The latch: a press the frame carries without its held bit is that
        // frame's held state. It gives the injection one frame of `down`, so
        // the next frame's comparison is the falling edge the game consumes
        // (the Ctrl key-up pair `0x4a3d8a`/`0x4a3d8b` of the confirm mask).
        down |= host_pressed;
        let sampled = SampledInput {
            pointer,
            inside,
            down,
            pressed: (down & !self.previous_down) | host_pressed,
            released: self.previous_down & !down,
        };
        self.previous_down = down;
        Ok(sampled)
    }
}
