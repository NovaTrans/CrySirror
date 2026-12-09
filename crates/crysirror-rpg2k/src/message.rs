// SPDX-License-Identifier: MPL-2.0
//! Message box: page layout, typewriter timing, control codes (\C \S \V \N
//! \$ \! \^ \> \< \. \| \_ \\), face graphics, choices and number input.
use crate::game::{Game, Message, SystemSe};
use crate::gfx::{Window, char_width, text_width};
use crate::input::Key;
use crate::ui::{COLOR_DEFAULT, COLOR_DISABLED, Ctx, Help};

const OPEN_FRAMES: i32 = 8;

pub struct MessageBox {
    pub win: Window,
    gold: Help,
    show_gold: bool,
    msg: Option<Message>,
    text: Vec<char>,
    pos: usize,
    x: i32,
    y: i32,
    line: usize,
    color: i32,
    speed: i32,
    wait: i32,
    instant: bool,
    kill_page: bool,
    pause: bool,
    line_chars: i32,
    prev_printable: bool,
    prev_waited: bool,
    choice_index: i32,
    choosing: bool,
    number: Option<(i32, Vec<i32>, i32)>,
    face_drawn: bool,
    pending_draw: Vec<(i32, i32, char, i32)>,
}

impl Default for MessageBox {
    fn default() -> Self {
        let mut win = Window::new(0, 160, 320, 80);
        win.visible = false;
        win.z = crate::render::z(crate::render::Z_WINDOW, 10);
        let mut gold = Help::new(232, 0, 88, 32);
        gold.win.visible = false;
        gold.win.z = crate::render::z(crate::render::Z_WINDOW, 11);
        Self {
            win,
            gold,
            show_gold: false,
            msg: None,
            text: Vec::new(),
            pos: 0,
            x: 0,
            y: 0,
            line: 0,
            color: 0,
            speed: 1,
            wait: 0,
            instant: false,
            kill_page: false,
            pause: false,
            line_chars: 0,
            prev_printable: false,
            prev_waited: true,
            choice_index: 0,
            choosing: false,
            number: None,
            face_drawn: false,
            pending_draw: Vec::new(),
        }
    }
}

/// Expands \V[n], \N[n] and nested variable references before display.
pub fn expand(g: &Game, s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '\\' && i + 1 < chars.len() {
            let k = chars[i + 1].to_ascii_lowercase();
            if (k == 'v' || k == 'n') && chars.get(i + 2) == Some(&'[') {
                let (n, next) = parse_number(g, &chars, i + 3);
                if k == 'v' {
                    out.push_str(&g.var(n).to_string());
                } else {
                    let id = if n == 0 { g.party().first().copied().unwrap_or(0) } else { n };
                    out.push_str(&g.actor_name(id));
                }
                i = next;
                continue;
            }
            out.push(c);
            out.push(chars[i + 1]);
            i += 2;
            continue;
        }
        out.push(c);
        i += 1;
    }
    out
}
/// Number inside brackets starting at `i`; supports \V[..] nesting. Returns
/// the value and the index after ']'.
fn parse_number(g: &Game, chars: &[char], mut i: usize) -> (i32, usize) {
    let mut v: i64 = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == ']' {
            return (v.clamp(i32::MIN.into(), i32::MAX.into()) as i32, i + 1);
        }
        if c == '\\' && chars.get(i + 1).is_some_and(|c| c.eq_ignore_ascii_case(&'v')) && chars.get(i + 2) == Some(&'[') {
            let (n, next) = parse_number(g, chars, i + 3);
            v = i64::from(g.var(n));
            i = next;
            continue;
        }
        if let Some(d) = c.to_digit(10) {
            v = v * 10 + i64::from(d);
        }
        i += 1;
    }
    (v as i32, i)
}

impl MessageBox {
    pub fn visible(&self) -> bool {
        self.win.visible
    }
    pub fn busy(&self) -> bool {
        self.msg.is_some() || self.win.closing
    }
    /// Starts a pending message from the game when idle.
    fn start(&mut self, g: &mut Game) {
        let Some(m) = g.pending_message.take() else { return };
        let mut text = String::new();
        let mut lines_on_page = 0;
        let mut m = m;
        // Choices print as the last lines of the box.
        m.choice_start = m.lines.len();
        let mut all: Vec<String> = m.lines.clone();
        all.extend(m.choices.iter().cloned());
        let all_lines = all.len();
        for (i, l) in all.iter().enumerate() {
            text.push_str(&expand(g, l));
            text.push('\n');
            lines_on_page += 1;
            if lines_on_page == 4 && i + 1 < all_lines {
                text.push('\x0c');
                lines_on_page = 0;
            }
        }
        text.push('\x0c');
        self.text = text.chars().collect();
        self.pos = 0;
        let was_visible = self.win.visible && !self.win.closing;
        self.msg = Some(m);
        if !was_visible {
            self.win.open(if g.battle.is_some() { 0 } else { OPEN_FRAMES });
        }
        self.win.visible = true;
        self.new_page(g);
        g.message_active = true;
    }
    fn new_page(&mut self, g: &Game) {
        self.win.contents.clear();
        self.choosing = false;
        self.choice_index = 0;
        self.win.cursor = [0; 4];
        self.pause = false;
        self.kill_page = false;
        self.line = 0;
        self.color = COLOR_DEFAULT;
        self.speed = 1;
        self.instant = false;
        self.prev_printable = false;
        self.prev_waited = true;
        self.face_drawn = false;
        self.pending_draw.clear();
        self.number = None;
        let pos = self.position(g);
        self.win.y = [0, 80, 160][pos as usize];
        self.win.resize_contents(304, 64);
        self.win.opacity = 255;
        self.win.back_opacity = if g.s.system.message_transparent != 0 { 0 } else { 255 };
        self.win.contents_opacity = 255;
        self.x = if self.face_enabled(g) && !g.s.system.face_right { 64 } else { 0 };
        if let Some(m) = &self.msg
            && m.choice_start == 0
            && !m.choices.is_empty()
        {
            self.x += 12;
        }
        self.y = 2;
        self.line_chars = 0;
        if self.msg.as_ref().is_some_and(|m| m.number_start == Some(0) && m.lines.is_empty()) {
            self.start_number(0);
        }
        if self.text.get(self.pos) == Some(&'\\') && self.text.get(self.pos + 1) == Some(&'$') {
            self.show_gold = true;
        }
    }
    fn position(&self, g: &Game) -> i32 {
        let pos = g.s.system.message_position.clamp(0, 2);
        if g.s.system.message_prevent_overlap == 0 || !g.has_map() || g.battle.is_some() {
            return pos;
        }
        // Avoid covering the player.
        let py = g.screen_y(crate::map::Ch::Player, true);
        let covers = |p: i32| {
            let top = [0, 80, 160][p as usize];
            py - 32 < top + 80 && py > top
        };
        if !covers(pos) {
            return pos;
        }
        if pos == 0 { 2 } else if pos == 2 { 0 } else if py > 120 { 0 } else { 2 }
    }
    fn face_enabled(&self, g: &Game) -> bool {
        !g.s.system.face_name.is_empty()
    }
    fn start_number(&mut self, _line: usize) {
        let Some(m) = &self.msg else { return };
        let digits = m.number_digits.clamp(1, 7);
        self.number = Some((0, vec![0; digits as usize], m.number_var));
    }
    fn set_wait(&mut self, frames: i32) {
        self.wait = frames;
    }
    fn wait_for_char(&mut self, width_units: i32) {
        let mut frames = 0;
        if !self.instant && width_units > 0 {
            let rest = self.text.len() - self.pos;
            let last = rest <= 1 || (self.text.get(self.pos) == Some(&'\n') && self.text.get(self.pos + 1) == Some(&'\x0c'));
            frames = if last {
                2
            } else if self.speed > 1 {
                self.speed * width_units / 2 + 1
            } else {
                let mut f = width_units / 2;
                if width_units & 1 != 0 {
                    let line_end = self.text.get(self.pos) == Some(&'\n');
                    f += i32::from((self.line_chars & 1) != 0 || line_end);
                }
                f
            };
        }
        self.prev_waited = self.instant || frames > 0;
        self.prev_printable = true;
        self.set_wait(frames);
        self.line_chars += width_units;
    }
    fn wait_nonprintable(&mut self, mut frames: i32) {
        if !self.instant {
            if self.speed <= 1 {
                frames += self.line_chars & 1;
            }
            self.set_wait(frames);
        }
        self.prev_waited = self.instant || frames > 0;
        self.prev_printable = false;
        if self.line_chars > 0 {
            self.line_chars += 1;
        }
    }
    fn parse_bracket(&mut self, g: &Game) -> i32 {
        if self.text.get(self.pos) != Some(&'[') {
            return 0;
        }
        let (v, next) = parse_number(g, &self.text, self.pos + 1);
        self.pos = next;
        v
    }
    /// Advances typing. Characters to draw are queued for the draw pass.
    fn type_text(&mut self, g: &mut Game) {
        let fast = g.input.pressed(Key::Shift) && false;
        if fast {
            self.instant = true;
        }
        loop {
            if self.wait > 0 {
                self.wait -= 1;
                break;
            }
            if self.pause || self.choosing || self.number.is_some() {
                break;
            }
            if self.pos >= self.text.len() {
                self.finish(g);
                break;
            }
            let c = self.text[self.pos];
            self.pos += 1;
            match c {
                '\x0c' => {
                    if self.pos < self.text.len() {
                        self.new_page(g);
                        self.set_wait(1);
                    }
                    continue;
                }
                '\n' => {
                    let end_page = self.text.get(self.pos) == Some(&'\x0c');
                    let mut wait = 0;
                    if !self.instant {
                        if !self.prev_printable {
                            wait += 1 + i32::from(end_page);
                        }
                    } else if end_page {
                        wait += 2;
                    }
                    self.newline(g);
                    if end_page {
                        self.finish_page(g);
                    }
                    self.set_wait(wait);
                    continue;
                }
                '\\' => {
                    let Some(&k) = self.text.get(self.pos) else { continue };
                    self.pos += 1;
                    match k.to_ascii_lowercase() {
                        'c' => {
                            let v = self.parse_bracket(g);
                            self.color = if v > 19 { 0 } else { v };
                            self.wait_nonprintable(0);
                        }
                        's' => {
                            let v = self.parse_bracket(g);
                            self.wait_nonprintable(0);
                            self.speed = v.clamp(1, 20);
                        }
                        '_' => {
                            self.x += 3;
                            self.wait_for_char(1);
                        }
                        '$' => {
                            self.show_gold = true;
                            self.wait_nonprintable(self.speed);
                        }
                        '!' => {
                            self.wait_nonprintable(0);
                            self.pause = true;
                        }
                        '^' => {
                            self.kill_page = true;
                            self.wait_nonprintable(self.speed);
                        }
                        '>' => {
                            self.wait_nonprintable(0);
                            self.instant = true;
                        }
                        '<' => {
                            self.instant = false;
                            self.wait_nonprintable(self.speed);
                        }
                        '.' => self.wait_nonprintable(16 + (self.speed - 16).clamp(0, 4)),
                        '|' => self.wait_nonprintable(61),
                        '\\' => self.put_char('\\'),
                        _ => self.wait_nonprintable(self.speed),
                    }
                    continue;
                }
                c if c.is_control() => continue,
                c => {
                    let w = char_width(c);
                    let units = (w - 1) / 6 + 1;
                    if self.prev_printable && !self.prev_waited && units >= 2 {
                        self.prev_waited = true;
                        self.line_chars += 1;
                        self.pos -= 1;
                        self.set_wait(1);
                        continue;
                    }
                    self.put_char(c);
                    self.wait_for_char(units);
                }
            }
        }
    }
    fn put_char(&mut self, c: char) {
        self.pending_draw.push((self.x, self.y, c, self.color));
        self.x += char_width(c);
    }
    fn newline(&mut self, g: &Game) {
        self.x = if self.face_enabled(g) && !g.s.system.face_right { 64 } else { 0 };
        self.y += 16;
        self.line += 1;
        if let Some(m) = &self.msg
            && !m.choices.is_empty()
            && self.line >= m.choice_start
        {
            let ci = self.line - m.choice_start;
            if m.choice_disabled.get(ci).copied().unwrap_or(false) {
                self.color = COLOR_DISABLED;
            }
            self.x += 12;
        }
        self.line_chars = 0;
        self.prev_printable = false;
        self.prev_waited = true;
    }
    fn finish_page(&mut self, g: &Game) {
        let has_choices = self.msg.as_ref().is_some_and(|m| !m.choices.is_empty());
        let has_number = self.msg.as_ref().is_some_and(|m| m.number_start.is_some());
        let last_page = !self.text[self.pos..].iter().any(|&c| c == '\x0c') || self.text[self.pos..].iter().all(|&c| c == '\x0c');
        if has_choices && last_page {
            self.choosing = true;
            self.choice_index = 0;
        } else if has_number && last_page {
            self.start_number(self.line);
        } else if !self.kill_page {
            self.pause = true;
        }
        let _ = g;
        self.kill_page = false;
        self.line_chars = 0;
    }
    fn finish(&mut self, g: &mut Game) {
        self.msg = None;
        self.text.clear();
        self.pos = 0;
        self.pause = false;
        self.choosing = false;
        self.number = None;
        self.win.cursor = [0; 4];
        self.win.close(if g.battle.is_some() { 0 } else { OPEN_FRAMES });
        if self.show_gold {
            self.gold.win.visible = false;
            self.show_gold = false;
        }
        g.message_active = false;
    }

    pub fn update(&mut self, g: &mut Game) {
        self.win.update();
        if self.msg.is_none() {
            if g.pending_message.is_some() && !self.win.closing {
                self.start(g);
            } else {
                g.message_active = self.win.visible && self.win.closing;
                if !self.win.visible {
                    g.message_active = false;
                }
                return;
            }
        }
        if self.win.animating() {
            return;
        }
        self.win.active = true;
        if self.pause {
            self.win.pause = true;
            if g.input.triggered(Key::Decision) || g.input.triggered(Key::Cancel) {
                self.win.pause = false;
                self.pause = false;
                if self.pos >= self.text.len() || self.text[self.pos..].iter().all(|&c| c == '\x0c') {
                    self.finish(g);
                    return;
                }
            }
            return;
        }
        if self.choosing {
            let n = self.msg.as_ref().map_or(0, |m| m.choices.len()) as i32;
            if g.input.repeated(Key::Down) {
                self.choice_index = (self.choice_index + 1) % n.max(1);
                g.system_se(SystemSe::Cursor);
            }
            if g.input.repeated(Key::Up) {
                self.choice_index = (self.choice_index + n - 1) % n.max(1);
                g.system_se(SystemSe::Cursor);
            }
            let m = self.msg.as_ref().unwrap();
            let row = m.choice_start as i32 + self.choice_index;
            self.win.cursor = [0 + if self.face_enabled(g) && !g.s.system.face_right { 64 } else { 0 }, row * 16, 304 - if self.face_enabled(g) { 64 } else { 0 }, 16];
            if g.input.triggered(Key::Cancel) {
                let cancel = m.choice_cancel;
                if cancel == 0 {
                    g.system_se(SystemSe::Buzzer);
                } else {
                    g.system_se(SystemSe::Cancel);
                    g.choice_result = Some(cancel - 1);
                    self.finish(g);
                }
                return;
            }
            if g.input.triggered(Key::Decision) {
                if m.choice_disabled.get(self.choice_index as usize).copied().unwrap_or(false) {
                    g.system_se(SystemSe::Buzzer);
                    return;
                }
                g.system_se(SystemSe::Decision);
                g.choice_result = Some(self.choice_index);
                self.finish(g);
            }
            return;
        }
        if let Some((cursor, digits, var)) = &mut self.number {
            let n = digits.len() as i32;
            if g.input.repeated(Key::Right) && n > 1 {
                *cursor = (*cursor + 1) % n;
                g.system_se(SystemSe::Cursor);
            }
            if g.input.repeated(Key::Left) && n > 1 {
                *cursor = (*cursor + n - 1) % n;
                g.system_se(SystemSe::Cursor);
            }
            let c = *cursor as usize;
            if g.input.repeated(Key::Up) {
                digits[c] = (digits[c] + 1) % 10;
                g.system_se(SystemSe::Cursor);
            }
            if g.input.repeated(Key::Down) {
                digits[c] = (digits[c] + 9) % 10;
                g.system_se(SystemSe::Cursor);
            }
            if g.input.triggered(Key::Decision) {
                let v = digits.iter().fold(0, |a, &d| a * 10 + d);
                let var = *var;
                g.system_se(SystemSe::Decision);
                g.set_var(var, v);
                self.finish(g);
            }
            return;
        }
        self.type_text(g);
    }

    pub fn draw(&mut self, ctx: &mut Ctx<'_>, g: &Game) {
        if !self.win.visible {
            return;
        }
        if !self.face_drawn && self.msg.is_some() && self.face_enabled(g) {
            let face = ctx.assets.try_image("FaceSet", &g.text(&g.s.system.face_name));
            let x = if g.s.system.face_right { 248 } else { 0 };
            crate::ui::draw_face(&mut self.win.contents, face.as_deref(), g.s.system.face_id, x, 0, g.s.system.face_flip);
            self.face_drawn = true;
        }
        if !self.pending_draw.is_empty() {
            let mut t = ctx.text();
            let mut redo = Vec::new();
            for &(x, y, c, color) in &self.pending_draw {
                t.complete = true;
                t.draw_char(&mut self.win.contents, x, y, c, color);
                if !t.complete {
                    redo.push((x, y, c, color));
                }
            }
            self.pending_draw = redo;
        }
        if let Some((cursor, digits, _)) = &self.number {
            let line = self.msg.as_ref().and_then(|m| m.number_start).unwrap_or(0) as i32;
            let base_x = if self.face_enabled(g) && !g.s.system.face_right { 64 } else { 0 };
            let y = line * 16;
            self.win.contents.fill([base_x, y, 12 * digits.len() as i32 + 8, 16], [0, 0, 0, 0]);
            let mut t = ctx.text();
            for (i, d) in digits.iter().enumerate() {
                t.draw(&mut self.win.contents, base_x + 4 + i as i32 * 12 + 3, y + 2, &d.to_string(), COLOR_DEFAULT);
            }
            self.win.cursor = [base_x + *cursor * 12, y, 12 + 8, 16];
        }
        if self.show_gold {
            let gold = format!("{}{}", g.gold(), g.term(|t| &t.gold, "G"));
            self.gold.win.visible = true;
            self.gold.win.y = if self.win.y == 0 { 208 } else { 0 };
            self.gold.set(&gold, 2);
            self.gold.draw(ctx);
        }
        let _ = text_width("");
        ctx.draw_window(&mut self.win);
    }
}
