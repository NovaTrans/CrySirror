//! History formats snapshot a message box's layout independently of its lifetime.
//! LiveMaker 1.02: 0x19d490, 0x11844c, 0x11888c and 0x19d200.
use crate::{
    props::p,
    vm::{Item, Object, Platform},
};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

#[derive(Clone, Default, Debug, Serialize, Deserialize)]
pub(crate) struct Layout {
    width: i32,
    height: i32,
    font: i32,
    margin: [i32; 2],
    spacing: i32,
}

impl Layout {
    pub fn capture(o: &Object) -> Self {
        Self {
            width: o.width(),
            height: o.height(),
            font: o.int(p::FONTHEIGHT, 16).clamp(4, 512),
            margin: [o.int(p::MARGINX, 0), o.int(p::MARGINY, 0)],
            spacing: o.int(p::LINESPACE, 0),
        }
    }

    fn pitch(&self) -> i32 {
        self.font.saturating_add(self.spacing).max(1)
    }

    fn wrap(&self, text: &str, host: &mut dyn Platform) -> Vec<String> {
        let available = self
            .width
            .saturating_sub(self.margin[0].saturating_mul(2))
            .max(1);
        let mut lines = vec![String::new()];
        let mut width = 0i32;
        for ch in text.chars().filter(|c| *c != '\r') {
            if ch == '\n' {
                lines.push(String::new());
                width = 0;
                continue;
            }
            let advance = host
                .text_width(self.font, ch.encode_utf8(&mut [0; 4]))
                .max(0);
            if width.saturating_add(advance) > available && !lines.last().unwrap().is_empty() {
                lines.push(String::new());
                width = 0;
            }
            lines.last_mut().unwrap().push(ch);
            width = width.saturating_add(advance);
        }
        lines
    }
}

pub(crate) fn text(items: &[Item]) -> String {
    let mut s = String::new();
    for item in items {
        match item {
            Item::Char(ch) => s.push(*ch),
            Item::Break => s.push_str("\r\n"),
            Item::Image(_) => s.push('*'),
            Item::Event(_) | Item::Style(_) | Item::Speed(_) | Item::Align(_) | Item::Indent(_) => {}
        }
    }
    s
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct Log {
    pub layout: Layout,
    pub max_pages: i32,
    raw: VecDeque<String>,
    // The formatted history limit counts box-height pages, not source messages.
    formatted: VecDeque<Vec<String>>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct View {
    pub lines: Vec<(i32, String)>,
    pub height: i32,
    pub font: i32,
    pub x: i32,
}

impl Log {
    pub fn clear(&mut self) {
        self.formatted.clear();
        self.raw.clear();
    }

    pub fn append(&mut self, text: &str, host: &mut dyn Platform) {
        if self.layout.width <= 0 {
            self.raw.push_back(text.into());
            if self.max_pages > 0 {
                while self.raw.len() > self.max_pages as usize {
                    self.raw.pop_front();
                }
            }
        } else {
            let pitch = self.layout.pitch();
            for line in self.layout.wrap(text, host) {
                if self.formatted.back().is_none_or(|page| {
                    i64::try_from(page.len() + 1)
                        .unwrap_or(i64::MAX)
                        .saturating_mul(i64::from(pitch))
                        > i64::from(self.layout.height)
                }) {
                    self.formatted.push_back(Vec::new());
                }
                self.formatted.back_mut().unwrap().push(line);
            }
            if self.max_pages > 0 {
                while self.formatted.len() > self.max_pages as usize {
                    self.formatted.pop_front();
                }
            }
        }
    }

    pub fn count(&self) -> i32 {
        if self.layout.width <= 0 {
            return i32::try_from(self.raw.len()).unwrap_or(i32::MAX);
        }
        self.formatted.iter().fold(0i32, |n, page| {
            n.saturating_add(
                i32::try_from(page.len())
                    .unwrap_or(i32::MAX)
                    .saturating_mul(self.layout.pitch()),
            )
        })
    }

    pub fn view(
        &self,
        index: i32,
        count: i32,
        cut: bool,
        dest: &Layout,
        host: &mut dyn Platform,
    ) -> Option<View> {
        let index = index.max(0);
        let count = count.min(self.count().saturating_sub(index));
        if count <= 0 {
            return None;
        }
        let formatted = self.layout.width > 0;
        let layout = if formatted { &self.layout } else { dest };
        let mut view = View {
            lines: Vec::new(),
            height: if formatted {
                count.min(dest.height)
            } else {
                dest.height
            },
            font: layout.font,
            x: layout.margin[0],
        };
        let pitch = layout.pitch();
        if formatted {
            let mut y = -(index % pitch);
            for line in self
                .formatted
                .iter()
                .flatten()
                .skip((index / pitch) as usize)
            {
                if y >= view.height {
                    break;
                }
                view.lines.push((y, line.clone()));
                y = y.saturating_add(pitch);
            }
        } else {
            let mut y = dest.margin[1];
            for text in self.raw.iter().skip(index as usize).take(count as usize) {
                for line in dest.wrap(text, host) {
                    if y >= view.height {
                        return Some(view);
                    }
                    view.lines.push((y, line));
                    y = y.saturating_add(pitch);
                }
                if !cut {
                    y = y.saturating_add(pitch);
                }
            }
        }
        Some(view)
    }

    pub fn migrate(&mut self, raw: Vec<String>, limit: i32) {
        self.raw = raw.into();
        self.max_pages = limit;
    }
}
