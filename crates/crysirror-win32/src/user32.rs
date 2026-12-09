// SPDX-License-Identifier: MPL-2.0
//! USER32 window manager of the guest: classes, windows, the thread message
//! queue, timers, menus and focus. HWND 1 is the RGSS Player window, which
//! the host presents; its geometry, title, visibility and cursor changes
//! become [`Request`]s. Window procedures that are guest code cannot run
//! (no guest CPU): sending to them reports [`NEEDS_GUEST_CODE`].
use std::collections::{BTreeMap, VecDeque};

pub mod extra;
pub mod format;
pub mod keyboard;
pub mod metrics;
use metrics::*;

pub const MAIN: u32 = 1;
pub const DESKTOP: u32 = 0x0001_0010;
pub const NEEDS_GUEST_CODE: u32 = 0xe000_0001;
pub const INVALID_WINDOW: u32 = 1400;
const INVALID_MENU: u32 = 1401;
const CLASS_EXISTS: u32 = 1410;
const CLASS_MISSING: u32 = 1411;
const CANNOT_FIND_CLASS: u32 = 1407;
type Result<T> = std::result::Result<T, u32>;

pub mod wm {
    pub const NULL: u32 = 0;
    pub const CREATE: u32 = 1;
    pub const DESTROY: u32 = 2;
    pub const MOVE: u32 = 3;
    pub const SIZE: u32 = 5;
    pub const ACTIVATE: u32 = 6;
    pub const SETFOCUS: u32 = 7;
    pub const KILLFOCUS: u32 = 8;
    pub const ENABLE: u32 = 0x0a;
    pub const SETTEXT: u32 = 0x0c;
    pub const GETTEXT: u32 = 0x0d;
    pub const GETTEXTLENGTH: u32 = 0x0e;
    pub const PAINT: u32 = 0x0f;
    pub const CLOSE: u32 = 0x10;
    pub const QUIT: u32 = 0x12;
    pub const ERASEBKGND: u32 = 0x14;
    pub const SHOWWINDOW: u32 = 0x18;
    pub const SETFONT: u32 = 0x30;
    pub const GETFONT: u32 = 0x31;
    pub const GETICON: u32 = 0x7f;
    pub const SETICON: u32 = 0x80;
    pub const NCCREATE: u32 = 0x81;
    pub const NCDESTROY: u32 = 0x82;
    pub const NCHITTEST: u32 = 0x84;
    pub const KEYDOWN: u32 = 0x100;
    pub const KEYUP: u32 = 0x101;
    pub const CHAR: u32 = 0x102;
    pub const SYSKEYDOWN: u32 = 0x104;
    pub const SYSKEYUP: u32 = 0x105;
    pub const SYSCHAR: u32 = 0x106;
    pub const COMMAND: u32 = 0x111;
    pub const SYSCOMMAND: u32 = 0x112;
    pub const TIMER: u32 = 0x113;
    pub const MOUSEMOVE: u32 = 0x200;
    pub const LBUTTONDOWN: u32 = 0x201;
    pub const MOUSELAST: u32 = 0x20e;
    pub const MOUSELEAVE: u32 = 0x2a3;
    pub const BM_GETCHECK: u32 = 0xf0;
    pub const BM_SETCHECK: u32 = 0xf1;
}

/// Host-visible changes to the presented window.
#[derive(Clone, Debug, PartialEq)]
pub enum Request {
    Title(String),
    ClientSize([u32; 2]),
    Position([i32; 2]),
    Visible(bool),
    Minimized(bool),
    Decorated(bool),
    CursorVisible(bool),
    Warp([i32; 2]),
    /// WM_CLOSE reached the RGSS Player window procedure.
    Close,
}

/// Window procedure of a class or window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Proc {
    /// DefWindowProc semantics (system classes and DefWindowProc itself).
    Default,
    /// Guest code at this address.
    Guest(u32),
}

#[derive(Clone, Debug)]
pub struct Class {
    pub name: String,
    pub atom: u16,
    pub style: u32,
    pub proc_: Proc,
    pub cls_extra: u32,
    pub wnd_extra: u32,
    pub instance: u32,
    pub icon: u32,
    pub cursor: u32,
    pub background: u32,
    pub menu_name: u32,
    pub icon_small: u32,
    pub extra: Vec<u8>,
    system: bool,
}

#[derive(Clone, Debug)]
pub struct Window {
    pub class: u16,
    pub text: String,
    pub style: u32,
    pub ex_style: u32,
    /// Window rectangle in screen coordinates.
    pub rect: [i32; 4],
    pub parent: u32,
    pub owner: u32,
    pub id: u32,
    pub instance: u32,
    pub proc_: Proc,
    pub user_data: u32,
    pub extra: Vec<u8>,
    pub menu: u32,
    pub system_menu: u32,
    pub font: u32,
    pub icons: [u32; 2],
    pub check: u32,
    pub update: Option<[i32; 4]>,
    pub maximized: bool,
    pub normal: [i32; 4],
    /// Stacking stamp among siblings: higher is nearer the top (topmost
    /// top-level windows, WS_EX_TOPMOST, stay above the others).
    pub z: u64,
    pub ext: extra::WindowExt,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Msg {
    pub hwnd: u32,
    pub message: u32,
    pub wparam: u32,
    pub lparam: u32,
    pub time: u32,
    pub pt: [i32; 2],
}
impl Msg {
    /// x86 MSG (28 bytes).
    pub fn to_bytes(&self) -> [u8; 28] {
        let mut b = [0u8; 28];
        for (i, v) in [self.hwnd, self.message, self.wparam, self.lparam, self.time, self.pt[0] as u32, self.pt[1] as u32].iter().enumerate() {
            b[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
        }
        b
    }
    pub fn from_bytes(b: &[u8; 28]) -> Self {
        let w = |i: usize| u32::from_le_bytes(b[i * 4..i * 4 + 4].try_into().unwrap());
        Self { hwnd: w(0), message: w(1), wparam: w(2), lparam: w(3), time: w(4), pt: [w(5) as i32, w(6) as i32] }
    }
}

struct Timer {
    hwnd: u32,
    id: u32,
    elapse: u32,
    due: u64,
    proc_: u32,
}

#[derive(Clone, Debug, Default)]
pub struct MenuItem {
    pub flags: u32,
    pub id: u32,
    pub text: String,
    pub submenu: u32,
    pub data: u32,
    /// Checked and unchecked mark bitmaps, and the item bitmap.
    pub bitmaps: [u32; 3],
}
#[derive(Clone, Debug, Default)]
pub struct Menu {
    pub items: Vec<MenuItem>,
    /// MENUINFO: style, max height, background brush, help id, menu data.
    pub info: [u32; 5],
    pub help: u32,
}

pub struct Accelerator {
    pub flags: u8,
    pub key: u16,
    pub cmd: u16,
}

pub struct User {
    pub classes: BTreeMap<u16, Class>,
    pub windows: BTreeMap<u32, Window>,
    pub menus: BTreeMap<u32, Menu>,
    pub accelerators: BTreeMap<u32, Vec<Accelerator>>,
    pub queue: VecDeque<Msg>,
    quit: Option<u32>,
    timers: Vec<Timer>,
    next_window: u32,
    next_menu: u32,
    next_atom: u16,
    next_timer: u32,
    pub focus: u32,
    pub active: u32,
    pub capture: u32,
    pub cursor_count: i32,
    pub cursor: u32,
    pub clip: Option<[i32; 4]>,
    pub tracking: Option<(u32, u32, u32)>,
    pub requests: Vec<Request>,
    /// Registered window message and clipboard format names (0xC000..).
    names: BTreeMap<String, u16>,
    name_text: BTreeMap<u16, String>,
    queue_seen: u32,
    pub screen: [u32; 2],
    pub work: [i32; 4],
    pub sticky: [u32; 2],
    pub screensaver: bool,
    next_z: u64,
    pub session: extra::Session,
}

impl Default for User {
    fn default() -> Self {
        let mut u = Self {
            classes: BTreeMap::new(),
            windows: BTreeMap::new(),
            menus: BTreeMap::new(),
            accelerators: BTreeMap::new(),
            queue: VecDeque::new(),
            quit: None,
            timers: Vec::new(),
            next_window: 0,
            next_menu: 0,
            next_atom: 0xc000,
            next_timer: 0,
            focus: 0,
            active: 0,
            capture: 0,
            cursor_count: 0,
            cursor: 0,
            clip: None,
            tracking: None,
            requests: Vec::new(),
            names: BTreeMap::new(),
            name_text: BTreeMap::new(),
            queue_seen: 0,
            screen: [1920, 1080],
            work: [0, 0, 1920, 1040],
            sticky: [0x1fa, 0],
            screensaver: true,
            // stamps start high so HWND_BOTTOM can go below every window
            next_z: 1 << 32,
            session: extra::Session::default(),
        };
        for name in ["Button", "Edit", "Static", "ListBox", "ComboBox", "ScrollBar", "#32770", "RGSS Player", "MDIClient", "ComboLBox", "#32768"] {
            let atom = u.next_atom;
            u.next_atom += 1;
            u.classes.insert(atom, Class {
                name: name.into(), atom, style: 0, proc_: Proc::Default, cls_extra: 0,
                wnd_extra: if name == "#32770" { 30 } else { 0 }, instance: 0, icon: 0, cursor: 0x0001_0003,
                background: if name == "RGSS Player" { 0 } else { 16 }, menu_name: 0, icon_small: 0,
                extra: Vec::new(), system: true,
            });
        }
        u
    }
}

fn fold(s: &str) -> String {
    s.to_uppercase()
}

impl User {
    /// Create the RGSS Player window: `client` is the game canvas size.
    pub fn init_main(&mut self, title: &str, client: [u32; 2], screen: [u32; 2], work: [i32; 4]) {
        if self.windows.contains_key(&MAIN) {
            return;
        }
        self.screen = screen;
        self.work = work;
        let style = 0x14ca_0000; // WS_VISIBLE|WS_CLIPSIBLINGS|WS_CAPTION|WS_SYSMENU|WS_MINIMIZEBOX
        let f = frame(style, 0x100, false);
        let (w, h) = (client[0] as i32 + f[0] + f[2], client[1] as i32 + f[1] + f[3]);
        let x = (work[0] + work[2] - w) / 2;
        let y = (work[1] + work[3] - h) / 2;
        let class = self.class_atom("RGSS Player").unwrap();
        self.windows.insert(MAIN, Window {
            class, text: title.into(), style, ex_style: 0x100, rect: [x, y, x + w, y + h], parent: 0,
            owner: 0, id: 0, instance: crate::process::IMAGE_BASE, proc_: Proc::Default, user_data: 0,
            extra: Vec::new(), menu: 0, system_menu: 0, font: 0, icons: [0; 2], check: 0, update: None,
            maximized: false, normal: [x, y, x + w, y + h], z: 0, ext: Default::default(),
        });
        self.raise(MAIN);
        self.focus = MAIN;
        self.active = MAIN;
    }

    /// Track the host's actual window: client size and screen origin.
    pub fn sync_main(&mut self, client: [u32; 2], origin: Option<[i32; 2]>) {
        if let Some(w) = self.windows.get_mut(&MAIN) {
            let f = frame(w.style, w.ex_style, w.menu != 0);
            let [x, y] = origin.map_or([w.rect[0] + f[0], w.rect[1] + f[1]], |o| o);
            w.rect = [x - f[0], y - f[1], x + client[0] as i32 + f[2], y + client[1] as i32 + f[3]];
        }
    }

    pub fn class_atom(&self, name: &str) -> Option<u16> {
        let key = fold(name);
        self.classes.values().find(|c| fold(&c.name) == key).map(|c| c.atom)
    }
    pub fn find_class(&self, name: &ClassKey) -> Option<&Class> {
        self.class_key(name).and_then(|a| self.classes.get(&a))
    }
    fn class_key(&self, name: &ClassKey) -> Option<u16> {
        match name {
            ClassKey::Atom(a) => self.classes.contains_key(a).then_some(*a),
            ClassKey::Name(n) => self.class_atom(n),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn register_class(&mut self, name: &str, style: u32, proc_: Proc, cls_extra: u32, wnd_extra: u32, instance: u32,
        icon: u32, cursor: u32, background: u32, menu_name: u32, icon_small: u32) -> Result<u16> {
        if name.is_empty() || name.len() > 255 || cls_extra > 40 || wnd_extra > 40 + 0x10000 {
            return Err(87);
        }
        if let Some(a) = self.class_atom(name)
            && !self.classes[&a].system
        {
            return Err(CLASS_EXISTS);
        }
        let atom = self.next_atom;
        self.next_atom = self.next_atom.checked_add(1).ok_or(8u32)?;
        self.classes.insert(atom, Class {
            name: name.into(), atom, style, proc_, cls_extra, wnd_extra, instance, icon, cursor,
            background, menu_name, icon_small, extra: vec![0; cls_extra as usize], system: false,
        });
        Ok(atom)
    }

    pub fn unregister_class(&mut self, name: &ClassKey) -> Result<()> {
        let atom = self.class_key(name).ok_or(CLASS_MISSING)?;
        if self.classes[&atom].system {
            return Err(5);
        }
        if self.windows.values().any(|w| w.class == atom) {
            return Err(1412); // ERROR_CLASS_HAS_WINDOWS
        }
        self.classes.remove(&atom);
        Ok(())
    }

    pub fn window(&self, h: u32) -> Result<&Window> {
        self.windows.get(&h).ok_or(INVALID_WINDOW)
    }
    pub fn window_mut(&mut self, h: u32) -> Result<&mut Window> {
        self.windows.get_mut(&h).ok_or(INVALID_WINDOW)
    }
    pub fn class_of(&self, h: u32) -> Result<&Class> {
        let w = self.window(h)?;
        self.classes.get(&w.class).ok_or(INVALID_WINDOW)
    }

    /// CreateWindowEx. Creation messages only reach native procedures; a
    /// guest window procedure needs guest code for WM_NCCREATE.
    #[allow(clippy::too_many_arguments)]
    pub fn create_window(&mut self, ex: u32, class: &ClassKey, text: &str, style: u32, rect: [i32; 4],
        parent: u32, menu: u32, instance: u32) -> Result<u32> {
        let atom = self.class_key(class).ok_or(CANNOT_FIND_CLASS)?;
        let c = self.classes[&atom].clone();
        let child = style & WS_CHILD != 0;
        if child && (parent == 0 || !self.windows.contains_key(&parent)) {
            return Err(1406); // ERROR_TLW_WITH_WSCHILD
        }
        if parent != 0 && parent != DESKTOP && !self.windows.contains_key(&parent) {
            return Err(INVALID_WINDOW);
        }
        if self.windows.len() >= 4096 {
            return Err(8);
        }
        self.next_window += 1;
        let h = 0x0002_0000 + self.next_window * 2;
        // CW_USEDEFAULT (0x80000000) positions and sizes.
        let cw = i32::MIN;
        let (mut x, mut y, mut w, mut hh) = (rect[0], rect[1], rect[2], rect[3]);
        if !child {
            if x == cw {
                x = self.work[0] + 26 * (self.next_window as i32 % 8);
                y = self.work[1] + 26 * (self.next_window as i32 % 8);
            }
            if w == cw {
                w = (self.work[2] - self.work[0]) * 3 / 4;
                hh = (self.work[3] - self.work[1]) * 3 / 4;
            }
        }
        let origin = if child { self.client_origin(parent)? } else { [0, 0] };
        let r = [origin[0] + x, origin[1] + y, origin[0] + x + w.max(0), origin[1] + y + hh.max(0)];
        self.windows.insert(h, Window {
            class: atom, text: text.into(), style, ex_style: ex, rect: r, parent: if child { parent } else { 0 },
            owner: if child { 0 } else { parent }, id: if child { menu } else { 0 }, instance, proc_: c.proc_,
            user_data: 0, extra: vec![0; c.wnd_extra as usize], menu: if child { 0 } else { menu }, system_menu: 0,
            font: 0, icons: [0; 2], check: 0, update: (style & WS_VISIBLE != 0).then_some([0, 0, w, hh]),
            maximized: false, normal: r, z: 0, ext: Default::default(),
        });
        // A new window goes to the top of its siblings.
        self.raise(h);
        Ok(h)
    }

    /// DestroyWindow: children first; destroying the RGSS Player window ends
    /// the game.
    pub fn destroy_window(&mut self, h: u32) -> Result<Vec<u32>> {
        if h == MAIN {
            self.requests.push(Request::Close);
            return Ok(vec![MAIN]);
        }
        self.window(h)?;
        let mut gone = vec![h];
        let mut i = 0;
        while i < gone.len() {
            let p = gone[i];
            gone.extend(self.windows.iter().filter(|(_, w)| w.parent == p || w.owner == p).map(|(&k, _)| k).filter(|&k| k != MAIN));
            i += 1;
        }
        for &g in &gone {
            self.windows.remove(&g);
            self.timers.retain(|t| t.hwnd != g);
            self.queue.retain(|m| m.hwnd != g);
            for f in [&mut self.focus, &mut self.active, &mut self.capture] {
                if *f == g {
                    *f = 0;
                }
            }
        }
        Ok(gone)
    }

    pub fn client_origin(&self, h: u32) -> Result<[i32; 2]> {
        if h == DESKTOP || h == 0 {
            return Ok([0, 0]);
        }
        let w = self.window(h)?;
        let f = frame(w.style, w.ex_style, w.menu != 0 && w.style & WS_CHILD == 0);
        Ok([w.rect[0] + f[0], w.rect[1] + f[1]])
    }
    pub fn client_rect(&self, h: u32) -> Result<[i32; 4]> {
        if h == DESKTOP {
            return Ok([0, 0, self.screen[0] as i32, self.screen[1] as i32]);
        }
        let w = self.window(h)?;
        let f = frame(w.style, w.ex_style, w.menu != 0 && w.style & WS_CHILD == 0);
        Ok([0, 0, (w.rect[2] - w.rect[0] - f[0] - f[2]).max(0), (w.rect[3] - w.rect[1] - f[1] - f[3]).max(0)])
    }
    pub fn window_rect(&self, h: u32) -> Result<[i32; 4]> {
        if h == DESKTOP {
            return Ok([0, 0, self.screen[0] as i32, self.screen[1] as i32]);
        }
        Ok(self.window(h)?.rect)
    }

    /// SetWindowPos core: a new window rectangle in parent-client coordinates.
    pub fn set_pos(&mut self, h: u32, pos: Option<[i32; 2]>, size: Option<[i32; 2]>, show: Option<bool>) -> Result<()> {
        let parent = self.window(h)?.parent;
        let origin = self.client_origin(parent)?;
        let w = self.window_mut(h)?;
        let mut r = w.rect;
        if let Some([x, y]) = pos {
            let (dx, dy) = (origin[0] + x - r[0], origin[1] + y - r[1]);
            r = [r[0] + dx, r[1] + dy, r[2] + dx, r[3] + dy];
        }
        if let Some([cx, cy]) = size {
            r[2] = r[0] + cx.max(0);
            r[3] = r[1] + cy.max(0);
        }
        let moved = r[..2] != w.rect[..2];
        let resized = r[2] - r[0] != w.rect[2] - w.rect[0] || r[3] - r[1] != w.rect[3] - w.rect[1];
        let shift = [r[0] - w.rect[0], r[1] - w.rect[1]];
        w.rect = r;
        if !w.maximized {
            w.normal = r;
        }
        let (style, ex, menu) = (w.style, w.ex_style, w.menu != 0);
        // Child rectangles are in screen coordinates: they move with it.
        if moved {
            for d in self.descendants(h) {
                if let Some(c) = self.windows.get_mut(&d) {
                    c.rect = [c.rect[0] + shift[0], c.rect[1] + shift[1], c.rect[2] + shift[0], c.rect[3] + shift[1]];
                    c.normal = [c.normal[0] + shift[0], c.normal[1] + shift[1], c.normal[2] + shift[0], c.normal[3] + shift[1]];
                }
            }
        }
        let w = self.window_mut(h)?;
        if let Some(v) = show {
            let was = w.style & WS_VISIBLE != 0;
            if v { w.style |= WS_VISIBLE } else { w.style &= !WS_VISIBLE }
            if h == MAIN && was != v {
                self.requests.push(Request::Visible(v));
            }
        }
        if h == MAIN {
            let f = frame(style, ex, menu);
            if moved {
                self.requests.push(Request::Position([r[0], r[1]]));
            }
            if resized {
                let client = [(r[2] - r[0] - f[0] - f[2]).max(1) as u32, (r[3] - r[1] - f[1] - f[3]).max(1) as u32];
                self.requests.push(Request::ClientSize(client));
            }
        }
        Ok(())
    }

    /// Children of `parent` (0: top-level windows), topmost first.
    pub fn z_order(&self, parent: u32) -> Vec<u32> {
        let parent = if parent == DESKTOP { 0 } else { parent };
        let mut v: Vec<(bool, u64, u32)> = self
            .windows
            .iter()
            .filter(|(_, w)| w.parent == parent)
            .map(|(&h, w)| (parent == 0 && w.ex_style & WS_EX_TOPMOST != 0, w.z, h))
            .collect();
        v.sort_by(|a, b| b.cmp(a));
        v.into_iter().map(|(_, _, h)| h).collect()
    }
    /// All descendants, each before its own children, siblings topmost first.
    pub fn descendants(&self, h: u32) -> Vec<u32> {
        let mut out = Vec::new();
        for c in self.z_order(h) {
            out.push(c);
            out.extend(self.descendants(c));
        }
        out
    }
    /// Every window in painting order (bottom first; children above their
    /// parent).
    pub fn stacking(&self) -> Vec<u32> {
        fn walk(u: &User, parent: u32, out: &mut Vec<u32>) {
            for h in u.z_order(parent).into_iter().rev() {
                out.push(h);
                walk(u, h, out);
            }
        }
        let mut out = Vec::new();
        walk(self, 0, &mut out);
        out
    }
    /// Top of its siblings; owned top-level windows stay above their owner.
    pub fn raise(&mut self, h: u32) {
        self.next_z += 1;
        let z = self.next_z;
        if let Some(w) = self.windows.get_mut(&h) {
            w.z = z;
        }
        let owned: Vec<u32> = self.windows.iter().filter(|(k, w)| w.owner == h && **k != h && w.parent == 0).map(|(&k, _)| k).collect();
        for o in owned {
            self.raise(o);
        }
    }
    /// SetWindowPos hWndInsertAfter: HWND_TOP 0, HWND_BOTTOM 1, HWND_TOPMOST
    /// -1, HWND_NOTOPMOST -2, or the window to place this one below.
    pub fn insert_after(&mut self, h: u32, after: u32) -> Result<()> {
        let parent = self.window(h)?.parent;
        match after {
            0 => self.raise(h),
            1 => {
                let low = self.z_order(parent).iter().filter(|&&k| k != h).filter_map(|k| self.windows.get(k)).map(|w| w.z).min().unwrap_or(1 << 32);
                let w = self.window_mut(h)?;
                w.z = low.saturating_sub(1);
                if parent == 0 {
                    w.ex_style &= !WS_EX_TOPMOST;
                }
            }
            0xffff_ffff | 0xffff_fffe => {
                let w = self.window_mut(h)?;
                if w.parent == 0 {
                    if after == 0xffff_ffff { w.ex_style |= WS_EX_TOPMOST } else { w.ex_style &= !WS_EX_TOPMOST }
                }
                self.raise(h);
            }
            other => {
                let target = self.window(other)?;
                if target.parent != parent || other == h {
                    return Ok(());
                }
                let (tz, top) = (target.z, target.ex_style & WS_EX_TOPMOST);
                // shift the target and everything above it up by one
                let above: Vec<u32> = self.windows.iter().filter(|(_, w)| w.parent == parent && w.z >= tz).map(|(&k, _)| k).collect();
                for k in above {
                    self.windows.get_mut(&k).unwrap().z += 1;
                }
                self.next_z += 1;
                let w = self.window_mut(h)?;
                w.z = tz;
                if parent == 0 {
                    w.ex_style = (w.ex_style & !WS_EX_TOPMOST) | top;
                }
            }
        }
        Ok(())
    }
    /// The deepest visible, enabled window at a screen point (WindowFromPoint).
    pub fn window_from_point(&self, pt: [i32; 2]) -> u32 {
        let inside = |r: [i32; 4]| pt[0] >= r[0] && pt[1] >= r[1] && pt[0] < r[2] && pt[1] < r[3];
        let mut parent = 0;
        let mut found = 0;
        loop {
            let hit = self.z_order(parent).into_iter().find(|h| {
                let w = &self.windows[h];
                // a window region and a transparent layered window let points through
                let shaped = w.ext.region.as_ref().is_none_or(|r| r.contains(pt[0] - w.rect[0], pt[1] - w.rect[1]));
                let clickthrough = w.ex_style & 0x0008_0020 == 0x0008_0020;
                w.style & WS_VISIBLE != 0 && w.style & WS_DISABLED == 0 && inside(w.rect) && shaped && !clickthrough
            });
            match hit {
                Some(h) => {
                    found = h;
                    parent = h;
                }
                None => return found,
            }
        }
    }
    /// ChildWindowFromPointEx: the immediate child of `parent` at a point in
    /// its client coordinates (CWP_SKIPINVISIBLE 1, SKIPDISABLED 2,
    /// SKIPTRANSPARENT 4), the parent itself, or 0 outside its client area.
    pub fn child_from_point(&self, parent: u32, pt: [i32; 2], flags: u32) -> Result<u32> {
        let c = self.client_rect(parent)?;
        if pt[0] < 0 || pt[1] < 0 || pt[0] >= c[2] || pt[1] >= c[3] {
            return Ok(0);
        }
        let o = self.client_origin(parent)?;
        let s = [o[0] + pt[0], o[1] + pt[1]];
        Ok(self
            .z_order(parent)
            .into_iter()
            .find(|h| {
                let w = &self.windows[h];
                let r = w.rect;
                s[0] >= r[0] && s[1] >= r[1] && s[0] < r[2] && s[1] < r[3]
                    && !(flags & 1 != 0 && w.style & WS_VISIBLE == 0)
                    && !(flags & 2 != 0 && w.style & WS_DISABLED != 0)
                    && !(flags & 4 != 0 && w.ex_style & WS_EX_TRANSPARENT != 0)
            })
            .unwrap_or(parent))
    }
    /// GetWindow: GW_HWNDFIRST 0, LAST 1, NEXT 2, PREV 3, OWNER 4, CHILD 5,
    /// ENABLEDPOPUP 6.
    pub fn get_window(&self, h: u32, cmd: u32) -> Result<u32> {
        let w = self.window(h)?;
        let siblings = self.z_order(w.parent);
        let at = siblings.iter().position(|&k| k == h).unwrap_or(0);
        Ok(match cmd {
            0 => siblings.first().copied().unwrap_or(0),
            1 => siblings.last().copied().unwrap_or(0),
            2 => siblings.get(at + 1).copied().unwrap_or(0),
            3 => if at == 0 { 0 } else { siblings[at - 1] },
            4 => w.owner,
            5 => self.z_order(h).first().copied().unwrap_or(0),
            6 => self
                .z_order(0)
                .into_iter()
                .find(|k| {
                    let o = &self.windows[k];
                    o.owner == h && o.style & WS_VISIBLE != 0 && o.style & WS_DISABLED == 0
                })
                .unwrap_or(0),
            _ => return Err(87),
        })
    }
    /// GetAncestor: GA_PARENT 1, GA_ROOT 2, GA_ROOTOWNER 3.
    pub fn ancestor(&self, h: u32, flags: u32) -> Result<u32> {
        let w = self.window(h)?;
        Ok(match flags {
            1 => if w.parent == 0 { DESKTOP } else { w.parent },
            2 | 3 => {
                let mut r = h;
                for _ in 0..64 {
                    let x = &self.windows[&r];
                    let next = if x.parent != 0 { x.parent } else if flags == 3 && x.owner != 0 && self.windows.contains_key(&x.owner) { x.owner } else { 0 };
                    if next == 0 {
                        break;
                    }
                    r = next;
                }
                r
            }
            _ => return Err(87),
        })
    }
    pub fn is_child(&self, parent: u32, h: u32) -> bool {
        let mut x = h;
        for _ in 0..64 {
            match self.windows.get(&x) {
                Some(w) if w.parent == parent && parent != 0 => return true,
                Some(w) if w.parent != 0 => x = w.parent,
                _ => return false,
            }
        }
        false
    }

    /// ShowWindow: returns whether the window was visible before.
    pub fn show(&mut self, h: u32, cmd: u32) -> Result<bool> {
        let w = self.window_mut(h)?;
        let was = w.style & WS_VISIBLE != 0;
        let minimized = w.style & WS_MINIMIZE != 0;
        match cmd {
            0 => w.style &= !WS_VISIBLE,
            2 | 6 | 7 | 11 => w.style |= WS_VISIBLE | WS_MINIMIZE,
            3 => {
                w.style = (w.style | WS_VISIBLE | WS_MAXIMIZE) & !WS_MINIMIZE;
                w.maximized = true;
            }
            1 | 4 | 5 | 8 | 9 | 10 => {
                w.style = (w.style | WS_VISIBLE) & !if matches!(cmd, 1 | 9) { WS_MINIMIZE | WS_MAXIMIZE } else { 0 };
                if matches!(cmd, 1 | 9) {
                    w.maximized = false;
                }
            }
            _ => return Err(87),
        }
        let (visible, now_min) = (w.style & WS_VISIBLE != 0, w.style & WS_MINIMIZE != 0);
        if h == MAIN {
            if visible != was {
                self.requests.push(Request::Visible(visible));
            }
            if now_min != minimized {
                self.requests.push(Request::Minimized(now_min));
            }
        }
        if visible && !was {
            let size = self.client_rect(h)?;
            self.window_mut(h)?.update = Some(size);
        }
        // Activating commands bring the window to the top (SW_SHOWNOACTIVATE 4,
        // SW_SHOWMINNOACTIVE 7, SW_SHOWNA 8 and SW_HIDE do not).
        if !matches!(cmd, 0 | 4 | 7 | 8) {
            self.raise(h);
        }
        Ok(was)
    }

    pub fn set_text(&mut self, h: u32, text: &str) -> Result<()> {
        self.window_mut(h)?.text = text.into();
        if h == MAIN {
            self.requests.push(Request::Title(text.into()));
        }
        Ok(())
    }

    /// GetWindowLong/SetWindowLong value slots.
    pub fn long(&self, h: u32, index: i32) -> Result<u32> {
        let w = self.window(h)?;
        Ok(match index {
            -4 => match w.proc_ {
                Proc::Default => 0,
                Proc::Guest(a) => a,
            },
            -6 => w.instance,
            -8 => if w.style & WS_CHILD != 0 { w.parent } else { w.owner },
            -12 => w.id,
            -16 => w.style,
            -20 => w.ex_style,
            -21 => w.user_data,
            n if n >= 0 && (n as usize) + 4 <= w.extra.len() => {
                u32::from_le_bytes(w.extra[n as usize..n as usize + 4].try_into().unwrap())
            }
            _ => return Err(1413),
        })
    }

    pub fn set_long(&mut self, h: u32, index: i32, value: u32, default_proc: u32) -> Result<u32> {
        let previous = self.long(h, index)?;
        let w = self.window_mut(h)?;
        match index {
            -4 => w.proc_ = if value == 0 || value == default_proc { Proc::Default } else { Proc::Guest(value) },
            -6 => w.instance = value,
            -8 => w.owner = value,
            -12 => w.id = value,
            -16 => {
                let decorated = value & WS_CAPTION != 0;
                let changed = (w.style & WS_CAPTION != 0) != decorated;
                w.style = value;
                if h == MAIN && changed {
                    self.requests.push(Request::Decorated(decorated));
                }
            }
            -20 => w.ex_style = value,
            -21 => w.user_data = value,
            n => w.extra[n as usize..n as usize + 4].copy_from_slice(&value.to_le_bytes()),
        }
        Ok(previous)
    }

    pub fn class_long(&self, h: u32, index: i32) -> Result<u32> {
        let c = self.class_of(h)?;
        Ok(match index {
            -8 => c.menu_name,
            -10 => c.background,
            -12 => c.cursor,
            -14 => c.icon,
            -16 => c.instance,
            -18 => c.wnd_extra,
            -20 => c.cls_extra,
            -24 => match c.proc_ {
                Proc::Default => 0,
                Proc::Guest(a) => a,
            },
            -26 => c.style,
            -32 => u32::from(c.atom),
            -34 => c.icon_small,
            n if n >= 0 && (n as usize) + 4 <= c.extra.len() => {
                u32::from_le_bytes(c.extra[n as usize..n as usize + 4].try_into().unwrap())
            }
            _ => return Err(1413),
        })
    }

    pub fn set_class_long(&mut self, h: u32, index: i32, value: u32, default_proc: u32) -> Result<u32> {
        let previous = self.class_long(h, index)?;
        let atom = self.window(h)?.class;
        let c = self.classes.get_mut(&atom).ok_or(INVALID_WINDOW)?;
        match index {
            -8 => c.menu_name = value,
            -10 => c.background = value,
            -12 => c.cursor = value,
            -14 => c.icon = value,
            -16 => c.instance = value,
            -24 => c.proc_ = if value == 0 || value == default_proc { Proc::Default } else { Proc::Guest(value) },
            -26 => c.style = value,
            -34 => c.icon_small = value,
            -18 | -20 | -32 => return Err(87),
            n => c.extra[n as usize..n as usize + 4].copy_from_slice(&value.to_le_bytes()),
        }
        Ok(previous)
    }

    /// DefWindowProc and the system classes' procedures. Text transfers are
    /// left to the caller through `text`, which receives SETTEXT strings.
    pub fn default_proc(&mut self, h: u32, msg: u32, wparam: u32, _lparam: u32, text: Option<&str>) -> Result<u32> {
        self.window(h)?;
        Ok(match msg {
            wm::SETTEXT => {
                self.set_text(h, text.unwrap_or(""))?;
                1
            }
            wm::GETTEXTLENGTH => self.window(h)?.text.encode_utf16().count() as u32,
            wm::CLOSE => {
                self.destroy_window(h)?;
                0
            }
            wm::SYSCOMMAND => {
                match wparam & 0xfff0 {
                    0xf060 => return self.default_proc(h, wm::CLOSE, 0, 0, None),
                    0xf020 => { self.show(h, 6)?; }
                    0xf030 => { self.show(h, 3)?; }
                    0xf120 => { self.show(h, 9)?; }
                    _ => {}
                }
                0
            }
            wm::SETFONT => {
                self.window_mut(h)?.font = wparam;
                0
            }
            wm::GETFONT => self.window(h)?.font,
            wm::SETICON => {
                let w = self.window_mut(h)?;
                let slot = (wparam as usize).min(1);
                std::mem::replace(&mut w.icons[slot], _lparam)
            }
            wm::GETICON => self.window(h)?.icons[(wparam as usize).min(1)],
            wm::BM_GETCHECK => self.window(h)?.check,
            wm::BM_SETCHECK => {
                self.window_mut(h)?.check = wparam;
                0
            }
            wm::PAINT => {
                self.window_mut(h)?.update = None;
                0
            }
            wm::NCHITTEST => 1,
            wm::NCCREATE => 1,
            wm::ERASEBKGND => u32::from(self.class_of(h)?.background != 0),
            _ => 0,
        })
    }

    pub fn post(&mut self, msg: Msg) -> Result<()> {
        if msg.hwnd != 0 && msg.hwnd != 0xffff && !self.windows.contains_key(&msg.hwnd) {
            return Err(INVALID_WINDOW);
        }
        if self.queue.len() >= 10_000 {
            return Err(1816); // ERROR_NOT_ENOUGH_QUOTA
        }
        self.queue.push_back(msg);
        Ok(())
    }
    pub fn post_quit(&mut self, code: u32) {
        self.quit = Some(code);
    }

    pub fn set_timer(&mut self, hwnd: u32, id: u32, elapse: u32, proc_: u32, now: u64) -> Result<u32> {
        if hwnd != 0 {
            self.window(hwnd)?;
        }
        let elapse = elapse.clamp(10, 0x7fff_ffff);
        let id = if hwnd == 0 {
            self.next_timer += 1;
            0x7fff + self.next_timer
        } else {
            id
        };
        self.timers.retain(|t| !(t.hwnd == hwnd && t.id == id));
        self.timers.push(Timer { hwnd, id, elapse, due: now + u64::from(elapse), proc_ });
        Ok(if hwnd == 0 { id } else { 1 })
    }
    pub fn kill_timer(&mut self, hwnd: u32, id: u32) -> Result<()> {
        let n = self.timers.len();
        self.timers.retain(|t| !(t.hwnd == hwnd && t.id == id));
        if self.timers.len() == n { Err(87) } else { Ok(()) }
    }
    /// Milliseconds until the next timer, if any.
    pub fn next_timer(&self, now: u64) -> Option<u64> {
        self.timers.iter().map(|t| t.due.saturating_sub(now)).min()
    }

    fn matches(m: &Msg, hwnd: u32, min: u32, max: u32) -> bool {
        let window = hwnd == 0 || hwnd == u32::MAX && m.hwnd == 0 || m.hwnd == hwnd;
        let range = (min == 0 && max == 0) || (min..=max).contains(&m.message);
        window && range
    }

    /// PeekMessage/GetMessage selection order: posted messages, WM_QUIT,
    /// WM_PAINT for invalid windows, then due WM_TIMER.
    pub fn peek(&mut self, hwnd: u32, min: u32, max: u32, remove: bool, now: u64, pt: [i32; 2]) -> Option<Msg> {
        if let Some(i) = self.queue.iter().position(|m| Self::matches(m, hwnd, min, max)) {
            return Some(if remove { self.queue.remove(i).unwrap() } else { self.queue[i] });
        }
        if let Some(code) = self.quit
            && Self::matches(&Msg { message: wm::QUIT, ..Default::default() }, if hwnd == u32::MAX { 0 } else { hwnd.min(0) }, min, max)
        {
            if remove {
                self.quit = None;
            }
            return Some(Msg { message: wm::QUIT, wparam: code, time: now as u32, pt, ..Default::default() });
        }
        if let Some((&h, _)) = self.windows.iter().find(|(k, w)| w.update.is_some() && w.style & WS_VISIBLE != 0 && (hwnd == 0 || **k == hwnd))
            && Self::matches(&Msg { hwnd: h, message: wm::PAINT, ..Default::default() }, hwnd, min, max)
        {
            return Some(Msg { hwnd: h, message: wm::PAINT, time: now as u32, pt, ..Default::default() });
        }
        let due = self.timers.iter().position(|t| t.due <= now && Self::matches(&Msg { hwnd: t.hwnd, message: wm::TIMER, ..Default::default() }, hwnd, min, max))?;
        let t = &mut self.timers[due];
        let msg = Msg { hwnd: t.hwnd, message: wm::TIMER, wparam: t.id, lparam: t.proc_, time: now as u32, pt };
        if remove {
            t.due = now + u64::from(t.elapse);
        }
        Some(msg)
    }

    /// GetQueueStatus: HIWORD current QS_* types, LOWORD new since last call.
    pub fn queue_status(&mut self, flags: u32, now: u64) -> u32 {
        let mut current = 0;
        for m in &self.queue {
            current |= match m.message {
                wm::KEYDOWN..=0x109 => 1,
                wm::MOUSEMOVE => 2,
                0x201..=0x20e => 4,
                _ => 8,
            };
        }
        if self.windows.values().any(|w| w.update.is_some()) {
            current |= 0x20;
        }
        if self.timers.iter().any(|t| t.due <= now) {
            current |= 0x10;
        }
        if self.quit.is_some() {
            current |= 8;
        }
        current &= flags;
        let new = current & !self.queue_seen;
        self.queue_seen = current;
        current << 16 | new
    }

    /// The name of a registered message or clipboard format.
    pub fn registered_name(&self, atom: u32) -> Option<String> {
        u16::try_from(atom).ok().and_then(|a| self.name_text.get(&a).cloned())
    }

    pub fn register_name(&mut self, name: &str) -> Result<u32> {
        if name.is_empty() || name.len() > 255 {
            return Err(87);
        }
        let key = fold(name);
        if let Some(&a) = self.names.get(&key) {
            return Ok(u32::from(a));
        }
        let atom = 0xc000 + self.names.len() as u32 + 0x100;
        if atom > 0xffff {
            return Err(8);
        }
        self.names.insert(key, atom as u16);
        self.name_text.insert(atom as u16, name.into());
        Ok(atom)
    }

    pub fn invalidate(&mut self, h: u32, rect: Option<[i32; 4]>) -> Result<()> {
        let client = self.client_rect(h)?;
        let r = rect.unwrap_or(client);
        let w = self.window_mut(h)?;
        w.update = Some(match w.update {
            Some(u) => [u[0].min(r[0]), u[1].min(r[1]), u[2].max(r[2]), u[3].max(r[3])],
            None => r,
        });
        Ok(())
    }
    pub fn validate(&mut self, h: u32, rect: Option<[i32; 4]>) -> Result<()> {
        let w = self.window_mut(h)?;
        if let (Some(u), Some(r)) = (w.update, rect) {
            if r[0] <= u[0] && r[1] <= u[1] && r[2] >= u[2] && r[3] >= u[3] {
                w.update = None;
            }
        } else {
            w.update = None;
        }
        Ok(())
    }

    // Menus
    pub fn create_menu(&mut self) -> Result<u32> {
        if self.menus.len() >= 4096 {
            return Err(8);
        }
        self.next_menu += 1;
        let h = 0x0003_0000 + self.next_menu * 2;
        self.menus.insert(h, Menu::default());
        Ok(h)
    }
    pub fn menu(&mut self, h: u32) -> Result<&mut Menu> {
        self.menus.get_mut(&h).ok_or(INVALID_MENU)
    }
    /// Locate an item by command (searching submenus) or position.
    pub fn find_item(&self, h: u32, item: u32, by_position: bool) -> Option<(u32, usize)> {
        let menu = self.menus.get(&h)?;
        if by_position {
            return ((item as usize) < menu.items.len()).then_some((h, item as usize));
        }
        for (i, it) in menu.items.iter().enumerate() {
            if it.submenu == 0 && it.id == item {
                return Some((h, i));
            }
            if it.submenu != 0 {
                if let Some(found) = self.find_item(it.submenu, item, false) {
                    return Some(found);
                }
                if it.id == item {
                    return Some((h, i));
                }
            }
        }
        None
    }
    pub fn destroy_menu(&mut self, h: u32) {
        if let Some(m) = self.menus.remove(&h) {
            for it in m.items {
                if it.submenu != 0 {
                    self.destroy_menu(it.submenu);
                }
            }
        }
    }
    pub fn system_menu(&mut self, h: u32, revert: bool) -> Result<u32> {
        let current = self.window(h)?.system_menu;
        if revert {
            if current != 0 {
                self.destroy_menu(current);
                self.window_mut(h)?.system_menu = 0;
            }
            return Ok(0);
        }
        if current != 0 {
            return Ok(current);
        }
        let m = self.create_menu()?;
        for (id, text, flags) in [(0xf120, "元のサイズに戻す(&R)", 1), (0xf010, "移動(&M)", 0), (0xf000, "サイズ変更(&S)", 1),
            (0xf020, "最小化(&N)", 0), (0xf030, "最大化(&X)", 1), (0, "", 0x800), (0xf060, "閉じる(&C)\tAlt+F4", 0)] {
            self.menu(m)?.items.push(MenuItem { flags, id, text: text.into(), submenu: 0, data: 0, bitmaps: [0; 3] });
        }
        self.window_mut(h)?.system_menu = m;
        Ok(m)
    }

    pub fn cursor_shown(&self) -> bool {
        self.cursor_count >= 0
    }
}

/// A class named by string or by atom (MAKEINTATOM).
#[derive(Clone, Debug)]
pub enum ClassKey {
    Atom(u16),
    Name(String),
}
