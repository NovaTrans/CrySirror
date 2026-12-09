// SPDX-License-Identifier: MPL-2.0
//! Menu windows built on [`crate::gfx::Window`]: selectable lists, command
//! windows, help text and the common actor/gauge drawing.
use crate::assets::{Assets, Image};
use crate::gfx::{Canvas, Frame, Glyphs, Text, Window};
use crate::input::{Input, Key};
use std::rc::Rc;
use std::sync::Arc;

/// Drawing context shared by scenes.
pub struct Ctx<'a> {
    pub assets: &'a Assets,
    pub glyphs: &'a mut Glyphs,
    pub meta: Option<&'a Arc<dyn crysirror_core::service::ImageMetadata>>,
    pub fonts: Option<&'a Arc<dyn crysirror_core::service::FontLibrary>>,
    pub system: Option<Rc<Image>>,
    pub stretch: bool,
    pub frame: &'a mut Frame,
}
impl Ctx<'_> {
    pub fn text(&mut self) -> Text<'_> {
        Text { glyphs: self.glyphs, meta: self.meta, fonts: self.fonts, system: self.system.as_deref(), complete: true }
    }
    pub fn draw_window(&mut self, w: &mut Window) {
        let sys = self.system.clone();
        w.draw(self.frame, sys.as_deref(), self.stretch);
    }
    /// Background colour of the system graphic (used by battle gauges).
    pub fn system_color(&self, index: i32) -> [u8; 4] {
        match &self.system {
            Some(s) => {
                let p = s.pixel((index % 10 * 16 + 8) as u32, (48 + index / 10 * 16 + 8) as u32);
                [p[0], p[1], p[2], 255]
            }
            None => [255, 255, 255, 255],
        }
    }
}

pub const COLOR_DEFAULT: i32 = 0;
pub const COLOR_SYSTEM: i32 = 1;
pub const COLOR_CRITICAL: i32 = 4;
pub const COLOR_KNOCKOUT: i32 = 5;
pub const COLOR_DISABLED: i32 = 3;

#[derive(Clone, Debug, Default)]
pub struct Entry {
    pub text: String,
    pub enabled: bool,
}
impl Entry {
    pub fn new(text: impl Into<String>, enabled: bool) -> Self {
        Self { text: text.into(), enabled }
    }
}

/// A window with a cursor over rows of `cols` items.
pub struct Selectable {
    pub win: Window,
    pub index: i32,
    pub cols: i32,
    pub count: i32,
    pub top_row: i32,
    pub row_h: i32,
    pub dirty: bool,
    pub wrap: bool,
}
impl Selectable {
    pub fn new(x: i32, y: i32, w: i32, h: i32, cols: i32) -> Self {
        Self { win: Window::new(x, y, w, h), index: 0, cols: cols.max(1), count: 0, top_row: 0, row_h: 16, dirty: true, wrap: true }
    }
    pub fn page_rows(&self) -> i32 {
        ((self.win.h - 16) / self.row_h).max(1)
    }
    pub fn item_rect(&self, i: i32) -> [i32; 4] {
        let w = (self.win.w - 16) / self.cols;
        [i % self.cols * w, i / self.cols * self.row_h, w, self.row_h]
    }
    pub fn set_count(&mut self, n: i32) {
        self.count = n;
        let rows = (n + self.cols - 1) / self.cols;
        self.win.resize_contents(self.win.w - 16, (rows * self.row_h).max(self.row_h));
        if self.index >= n {
            self.index = (n - 1).max(0);
        }
        self.dirty = true;
    }
    fn update_cursor(&mut self) {
        if self.index < 0 || self.count == 0 {
            self.win.cursor = [0; 4];
            return;
        }
        let row = self.index / self.cols;
        let page = self.page_rows();
        if row < self.top_row {
            self.top_row = row;
        } else if row > self.top_row + page - 1 {
            self.top_row = row - page + 1;
        }
        self.win.oy = self.top_row * self.row_h;
        let r = self.item_rect(self.index);
        self.win.cursor = [r[0], r[1] - self.win.oy, r[2], r[3]];
        let rows = (self.count + self.cols - 1) / self.cols;
        self.win.up_arrow = self.top_row > 0;
        self.win.down_arrow = self.top_row + page < rows;
    }
    /// Moves the cursor; returns true when it moved (for the cursor sound).
    pub fn update(&mut self, input: &Input) -> bool {
        self.win.update();
        let old = self.index;
        if self.win.active && self.count > 0 && self.index >= 0 {
            let n = self.count;
            let c = self.cols;
            if input.repeated(Key::Down) && (self.index < n - c || (self.wrap && c == 1 && input.triggered(Key::Down))) {
                self.index = if self.index + c < n { self.index + c } else { self.index % c };
            }
            if input.repeated(Key::Up) && (self.index >= c || (self.wrap && c == 1 && input.triggered(Key::Up))) {
                self.index = if self.index >= c { self.index - c } else { ((n - 1) / c) * c + self.index % c };
                if self.index >= n {
                    self.index = n - 1;
                }
            }
            if c > 1 {
                if input.repeated(Key::Right) && self.index < n - 1 {
                    self.index += 1;
                }
                if input.repeated(Key::Left) && self.index > 0 {
                    self.index -= 1;
                }
            }
            let page = self.page_rows() * c;
            if input.repeated(Key::PageDown) {
                self.index = (self.index + page).min(n - 1);
            }
            if input.repeated(Key::PageUp) {
                self.index = (self.index - page).max(0);
            }
        }
        self.update_cursor();
        old != self.index
    }
    pub fn draw(&mut self, ctx: &mut Ctx<'_>) {
        self.update_cursor();
        ctx.draw_window(&mut self.win);
    }
}

/// Vertical command list with a fixed width.
pub struct Command {
    pub sel: Selectable,
    pub items: Vec<Entry>,
    pub align: i32,
}
impl Command {
    pub fn new(items: Vec<Entry>, width: i32, max_rows: Option<i32>) -> Self {
        let rows = max_rows.unwrap_or(items.len() as i32).max(1);
        let mut sel = Selectable::new(0, 0, width, rows * 16 + 16, 1);
        sel.set_count(items.len() as i32);
        Self { sel, items, align: 0 }
    }
    pub fn horizontal(items: Vec<Entry>, width: i32) -> Self {
        let n = items.len() as i32;
        let mut sel = Selectable::new(0, 0, width, 32, n.max(1));
        sel.set_count(n);
        Self { sel, items, align: 1 }
    }
    pub fn set_enabled(&mut self, i: usize, e: bool) {
        if let Some(it) = self.items.get_mut(i)
            && it.enabled != e
        {
            it.enabled = e;
            self.sel.dirty = true;
        }
    }
    pub fn draw(&mut self, ctx: &mut Ctx<'_>) {
        if self.sel.dirty {
            self.sel.win.contents.clear();
            let mut t = ctx.text();
            for (i, it) in self.items.iter().enumerate() {
                let r = self.sel.item_rect(i as i32);
                t.draw_aligned(&mut self.sel.win.contents, r[0] + 4, r[1] + 2, r[2] - 8, &it.text, if it.enabled { COLOR_DEFAULT } else { COLOR_DISABLED }, self.align);
            }
            self.sel.dirty = !t.complete;
        }
        self.sel.draw(ctx);
    }
    pub fn index(&self) -> i32 {
        self.sel.index
    }
    pub fn enabled(&self) -> bool {
        self.items.get(self.sel.index as usize).is_some_and(|e| e.enabled)
    }
}

/// One-line text window.
pub struct Help {
    pub win: Window,
    text: String,
    align: i32,
    dirty: bool,
}
impl Help {
    pub fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { win: Window::new(x, y, w, h), text: String::new(), align: 0, dirty: true }
    }
    pub fn set(&mut self, text: &str, align: i32) {
        if self.text != text || self.align != align {
            self.text = text.to_owned();
            self.align = align;
            self.dirty = true;
        }
    }
    pub fn draw(&mut self, ctx: &mut Ctx<'_>) {
        if self.dirty {
            self.win.contents.clear();
            let w = self.win.contents.width() as i32;
            let mut t = ctx.text();
            t.draw_aligned(&mut self.win.contents, 0, 2, w, &self.text, COLOR_DEFAULT, self.align);
            self.dirty = !t.complete;
        }
        ctx.draw_window(&mut self.win);
    }
}

/// Draws a face graphic (48x48 cell of a 192x192 FaceSet).
pub fn draw_face(dst: &mut Canvas, face: Option<&Image>, index: i32, x: i32, y: i32, flip: bool) {
    let Some(f) = face else { return };
    let (sx, sy) = (index % 4 * 48, index / 4 * 48);
    if flip {
        for col in 0..48 {
            dst.blit(&f.surface, [sx + 47 - col, sy, 1, 48], x + col, y, 255);
        }
    } else {
        dst.blit(&f.surface, [sx, sy, 48, 48], x, y, 255);
    }
}

/// Number right-aligned so its last digit ends at `x_right`.
pub fn draw_number(t: &mut Text<'_>, dst: &mut Canvas, x_right: i32, y: i32, v: i32, color: i32) {
    let s = v.to_string();
    t.draw(dst, x_right - crate::gfx::text_width(&s), y, &s, color);
}
