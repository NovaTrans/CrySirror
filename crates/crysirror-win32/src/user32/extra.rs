// SPDX-License-Identifier: MPL-2.0
//! Window and session state beyond the core window manager: properties,
//! window regions, layered attributes, scroll bars, standard-control data,
//! the clipboard, the caret, hot keys, WinEvent hooks, raw input
//! registrations, display modes and deferred window positioning.
use crate::gdi::region::Region;
use std::collections::BTreeMap;

/// SetProp key: an atom (MAKEINTATOM) or a string (case-insensitive).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PropKey {
    Atom(u16),
    Name(String),
}
impl PropKey {
    pub fn matches(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Atom(a), Self::Atom(b)) => a == b,
            (Self::Name(a), Self::Name(b)) => a.eq_ignore_ascii_case(b),
            _ => false,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScrollInfo {
    pub min: i32,
    pub max: i32,
    pub page: u32,
    pub pos: i32,
    pub track: i32,
    /// ESB_* arrow disable flags.
    pub disabled: u32,
    pub shown: bool,
}
impl ScrollInfo {
    /// Clamp the position to [min, max - max(page - 1, 0)].
    pub fn clamp(&mut self) {
        if self.max < self.min {
            self.max = self.min;
        }
        let span = (self.max - self.min + 1).max(0) as u32;
        self.page = self.page.min(span);
        let top = self.max - (self.page as i32 - 1).max(0);
        self.pos = self.pos.clamp(self.min, top.max(self.min));
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Layered {
    pub key: u32,
    pub alpha: u8,
    /// LWA_COLORKEY 1, LWA_ALPHA 2.
    pub flags: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ListItem {
    pub text: String,
    pub data: u32,
    pub selected: bool,
}

/// State of the standard controls (button, edit, static, list box, combo
/// box, scroll bar, MDI client) kept by their window procedures.
#[derive(Clone, Debug, Default)]
pub struct Control {
    pub items: Vec<ListItem>,
    pub cur: i32,
    pub top: i32,
    pub caret: i32,
    pub anchor: i32,
    pub item_height: u32,
    pub extent: u32,
    /// Edit selection (start, end) in UTF-16 units.
    pub sel: (u32, u32),
    pub limit: u32,
    pub modified: bool,
    pub password: u16,
    pub undo: Option<String>,
    pub margins: u32,
    pub first_line: u32,
    pub dropped: bool,
    pub min_visible: u32,
    /// Button BST_* state bits beyond the check state (pushed 4, focus 8).
    pub state: u32,
    /// STM/BM image (type, handle).
    pub image: (u32, u32),
    pub icon: u32,
    pub cue: String,
    /// MDI client: active child and the "Window" menu with its first id.
    pub mdi_active: u32,
    pub mdi_menu: (u32, u32),
    pub mdi_maximized: bool,
}

#[derive(Clone, Debug, Default)]
pub struct WindowExt {
    pub props: Vec<(PropKey, u32)>,
    /// SetWindowRgn region in window coordinates.
    pub region: Option<Region>,
    pub layered: Option<Layered>,
    /// SB_HORZ, SB_VERT and SB_CTL bars.
    pub scroll: [ScrollInfo; 3],
    pub help_id: u32,
    pub unicode: bool,
    pub destroying: bool,
    pub affinity: u32,
    pub control: Control,
    pub feedback: BTreeMap<u32, u32>,
    /// FlashWindowEx state (flags, remaining count).
    pub flash: (u32, u32),
    pub touch: u32,
    pub composition: BTreeMap<u32, Vec<u8>>,
}

#[derive(Clone, Debug, Default)]
pub struct Clipboard {
    /// The window that opened the clipboard (Some(0) for a task).
    pub open: Option<u32>,
    pub owner: u32,
    pub viewer: u32,
    pub listeners: Vec<u32>,
    /// Format -> HGLOBAL (or GDI handle) placed with SetClipboardData;
    /// 0 marks delayed rendering.
    pub data: BTreeMap<u32, u32>,
    pub sequence: u32,
    pub emptied: bool,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Caret {
    pub hwnd: u32,
    pub bitmap: u32,
    pub size: [i32; 2],
    pub pos: [i32; 2],
    /// ShowCaret/HideCaret nesting: shown when 0.
    pub hidden: i32,
}

#[derive(Clone, Copy, Debug)]
pub struct WinEventHook {
    pub handle: u32,
    pub min: u32,
    pub max: u32,
    pub proc_: u32,
    pub process: u32,
    pub thread: u32,
    pub flags: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RawDevice {
    pub page: u16,
    pub usage: u16,
    pub flags: u32,
    pub target: u32,
}

#[derive(Clone, Copy, Debug)]
pub struct Deferred {
    pub hwnd: u32,
    pub after: u32,
    pub rect: [i32; 4],
    pub flags: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DisplayMode {
    pub width: u32,
    pub height: u32,
    pub bpp: u32,
    pub frequency: u32,
}

/// Session-wide USER32 state.
#[derive(Clone, Debug)]
pub struct Session {
    pub clipboard: Clipboard,
    pub caret: Option<Caret>,
    pub caret_blink: u32,
    /// (hwnd, id) -> (modifiers, vk)
    pub hotkeys: BTreeMap<(u32, i32), (u32, u32)>,
    pub win_events: Vec<WinEventHook>,
    pub next_handle: u32,
    pub double_click: u32,
    pub swapped_buttons: bool,
    pub extra_info: u32,
    pub message_pos: [i32; 2],
    pub message_time: u32,
    pub raw_devices: Vec<RawDevice>,
    /// The mode set with ChangeDisplaySettings (None: the host's).
    pub display_mode: Option<DisplayMode>,
    pub sys_colors: BTreeMap<u32, u32>,
    pub dpi_awareness: u32,
    pub thread_dpi: u32,
    pub deferred: BTreeMap<u32, Vec<Deferred>>,
    pub shell: [u32; 3],
    pub layout: u32,
    pub foreground_lock: bool,
    pub last_input: u32,
    pub blocked_input: bool,
    pub keyboard_layouts: Vec<u32>,
    pub layout_active: u32,
    pub ime_enabled: bool,
    pub ghosting: bool,
    pub registered_notifications: BTreeMap<u32, u32>,
    pub desktops: BTreeMap<u32, String>,
    pub stations: BTreeMap<u32, String>,
    pub locked_update: u32,
    pub sound_sentry: bool,
    pub filters: BTreeMap<(u32, u32), u32>,
    pub cursor_shown_system: bool,
    pub system_cursors: BTreeMap<u32, u32>,
}

impl Default for Session {
    fn default() -> Self {
        Self {
            clipboard: Clipboard::default(),
            caret: None,
            caret_blink: 530,
            hotkeys: BTreeMap::new(),
            win_events: Vec::new(),
            next_handle: 0,
            double_click: 500,
            swapped_buttons: false,
            extra_info: 0,
            message_pos: [0, 0],
            message_time: 0,
            raw_devices: Vec::new(),
            display_mode: None,
            sys_colors: BTreeMap::new(),
            // DPI_AWARENESS_CONTEXT_UNAWARE (-1) for a process without a manifest
            dpi_awareness: 0xffff_ffff,
            thread_dpi: 0xffff_ffff,
            deferred: BTreeMap::new(),
            shell: [0; 3],
            layout: 0,
            foreground_lock: false,
            last_input: 0,
            blocked_input: false,
            keyboard_layouts: vec![super::keyboard::LAYOUT],
            layout_active: super::keyboard::LAYOUT,
            ime_enabled: true,
            ghosting: true,
            registered_notifications: BTreeMap::new(),
            desktops: BTreeMap::from([(DESKTOP_HANDLE, "Default".into())]),
            stations: BTreeMap::from([(STATION_HANDLE, "WinSta0".into())]),
            locked_update: 0,
            sound_sentry: false,
            filters: BTreeMap::new(),
            cursor_shown_system: true,
            system_cursors: BTreeMap::new(),
        }
    }
}

pub const STATION_HANDLE: u32 = 0x0000_00a4;
pub const DESKTOP_HANDLE: u32 = 0x0000_00a8;

impl Session {
    /// A fresh handle for hooks, hot-key registrations and notifications.
    pub fn handle(&mut self, base: u32) -> u32 {
        self.next_handle += 1;
        base + self.next_handle * 4
    }
}

/// Display modes offered by EnumDisplaySettings for a host screen: the
/// host's own size and the common modes that fit inside it, each at 32, 16
/// and 8 bits per pixel, 60 Hz.
pub fn display_modes(screen: [u32; 2]) -> Vec<DisplayMode> {
    let mut sizes: Vec<[u32; 2]> = [[640, 480], [800, 600], [1024, 768], [1280, 720], [1280, 1024], [1366, 768], [1600, 900], [1920, 1080], [2560, 1440], [3840, 2160]]
        .into_iter()
        .filter(|s| s[0] <= screen[0] && s[1] <= screen[1])
        .collect();
    if !sizes.contains(&screen) {
        sizes.push(screen);
    }
    sizes.sort_unstable();
    let mut modes = Vec::new();
    for bpp in [8, 16, 32] {
        for s in &sizes {
            modes.push(DisplayMode { width: s[0], height: s[1], bpp, frequency: 60 });
        }
    }
    modes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scroll_clamp() {
        let mut s = ScrollInfo { min: 0, max: 100, page: 10, pos: 200, ..Default::default() };
        s.clamp();
        assert_eq!(s.pos, 91);
        let mut s = ScrollInfo { min: 0, max: 100, page: 0, pos: -5, ..Default::default() };
        s.clamp();
        assert_eq!(s.pos, 0);
    }

    #[test]
    fn modes_include_host() {
        let m = display_modes([1440, 900]);
        assert!(m.contains(&DisplayMode { width: 1440, height: 900, bpp: 32, frequency: 60 }));
        assert!(!m.iter().any(|x| x.width > 1440));
    }
}
