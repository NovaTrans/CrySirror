// SPDX-License-Identifier: MPL-2.0
//! System variables and strings (manual `06systemvalue`; reader
//! `Game.exe` 3.739 `0x9E9230`, defaults `0x95F0E0`).
//!
//! Numeric variables the engine computes are read here ([`read`]); writes
//! with side effects or to read-only variables go through [`write`]. Plain
//! settings (message position, speeds, padding, fog/panorama numbers…)
//! stay in the variable store and are read where they apply.
//!
//! System strings are synchronised once per frame ([`sync_strings`]):
//! the engine publishes the read-only ones (25 last message, 33/34 sound
//! files, 40–49 last choices, 52 data folder, 1–6 key names) and both
//! sides of the two-way ones (10–15 character graphics, 30/31 panorama /
//! fog files) follow whichever changed.

use crate::game::Game;

/// Variables the engine writes; scripts' writes are ignored.
const READ_ONLY: [usize; 30] = [12, 13, 20, 24, 30, 31, 32, 35, 39, 43, 44, 45, 46, 47, 77, 78, 79, 80, 81, 82, 84, 85, 111, 112, 114, 115, 116, 117, 118, 143];

/// Computed values; `None` reads the stored value.
pub fn read(g: &Game, i: usize) -> Option<i32> {
    use chrono::{Datelike, Timelike};
    Some(match i {
        12 => i32::from(g.message.is_some()),
        13 => i32::from(g.main.is_running()),
        20 => match &g.choice {
            Some(c) => c.cursor as i32,
            None if g.choice_ended_frame == g.frame => g.choice_last,
            None => -1,
        },
        28 => (g.frame as i64 + g.frame_offset).rem_euclid(10_000_000) as i32,
        29 => ((g.frame / 60) as i64 + g.play_offset) as i32,
        30 => ((g.frame % 60) * 1000 / 60) as i32,
        31 | 32 => 60,
        35 => i32::from(g.player.moving),
        39 => g.keyboard_result,
        71 => g.mouse[0],
        72 => g.mouse[1],
        77..=82 => {
            let now = chrono::Local::now();
            match i {
                77 => now.year(),
                78 => now.month() as i32,
                79 => now.day() as i32,
                80 => now.hour() as i32,
                81 => now.minute() as i32,
                _ => now.second() as i32,
            }
        }
        85 => 0,
        104 => g.camera[0] as i32,
        105 => g.camera[1] as i32,
        108 => g.commands_this_frame as i32,
        111 => 1,
        112 => 0,
        120 => g.reset_history,
        143 => 0,
        155 => i32::from(g.project.game.settings.get(2).copied().unwrap_or(4)),
        156 => i32::from(g.project.game.settings.get(8).copied().unwrap_or(1)),
        // Game.dat settings behind 155–159 (`0x9E9230`: 2, 8, 10, 11, 12).
        157 => i32::from(g.project.game.settings.get(10).copied().unwrap_or(0)),
        158 => i32::from(g.project.game.settings.get(11).copied().unwrap_or(0)),
        159 => i32::from(g.project.game.settings.get(12).copied().unwrap_or(0)),
        160 => 3,
        _ => return g.project.system_value(i),
    })
}

/// A script's write: `true` when handled here (nothing is stored).
pub fn write(g: &mut Game, i: usize, v: i32) -> bool {
    match i {
        28 => {
            g.frame_offset = v as i64 - g.frame as i64;
            true
        }
        29 => {
            g.play_offset = v as i64 - (g.frame / 60) as i64;
            true
        }
        104 | 105 => {
            let axis = i - 104;
            g.camera[axis] = v as f32;
            g.scroll_lock |= 1 << axis;
            true
        }
        110 => {
            g.rng = v as u32 as u64 | 1;
            false
        }
        120 => {
            g.reset_history = v.clamp(0, 2);
            true
        }
        i if READ_ONLY.contains(&i) => true,
        _ => false,
    }
}

/// Publishes and applies system strings (once per frame, outside
/// command execution).
pub fn sync_strings(g: &mut Game) {
    let set = |g: &mut Game, i: usize, s: String| {
        if g.vars.system_strings.len() <= i {
            g.vars.system_strings.resize(i + 1, String::new());
        }
        g.vars.system_strings[i] = s;
    };
    // Read-only strings.
    for (i, name) in ["Z", "X", "Shift", "Button1", "Button2", "Button3"].into_iter().enumerate() {
        set(g, i + 1, name.to_owned());
    }
    set(g, 25, g.last_message.clone());
    set(g, 33, g.bgm_file.clone());
    set(g, 34, g.bgs_file.clone());
    for k in 0..10 {
        let s = g.last_choices.get(k).cloned().unwrap_or_default();
        set(g, 40 + k, s);
    }
    set(g, 52, "Data/".to_owned());
    // Two-way: character graphics 10–15.
    for k in 0..6 {
        let i = 10 + k;
        let current = if k == 0 { g.player.graphic.clone() } else { g.party.get(k - 1).map(|c| c.graphic.clone()).unwrap_or_default() };
        let stored = g.vars.system_strings.get(i).cloned().unwrap_or_default();
        if stored != g.synced_strings[k] {
            // The script wrote the string.
            if k == 0 {
                g.player.graphic = stored.clone();
            } else if let Some(c) = g.party.get_mut(k - 1) {
                c.graphic = stored.clone();
            }
            g.synced_strings[k] = stored;
        } else if current != stored {
            set(g, i, current.clone());
            g.synced_strings[k] = current;
        }
    }
    // Two-way: panorama 30 and fog 31 files ("file\nX speed\nY speed\nlink").
    for (k, i) in [(6, 30), (7, 31)] {
        let stored = g.vars.system_strings.get(i).cloned().unwrap_or_default();
        if stored != g.synced_strings[k] {
            let mut lines = stored.lines();
            let file = lines.next().unwrap_or("").to_owned();
            let num = |s: Option<&str>| s.map(crate::vars::parse_int);
            let layer = if i == 30 { &mut g.panorama } else { &mut g.fog };
            layer.file = file;
            if let Some(v) = num(lines.next()) {
                layer.speed[0] = v;
            }
            if let Some(v) = num(lines.next()) {
                layer.speed[1] = v;
            }
            if let Some(v) = num(lines.next()) {
                layer.linked = v == 1;
            }
            // A file set this way marks the number −2 (manual).
            let n = if i == 30 { 66 } else { 61 };
            g.vars.set_sys(n, -2);
            g.synced_strings[k] = stored;
        } else {
            let file = if i == 30 { g.panorama.file.clone() } else { g.fog.file.clone() };
            if file != stored {
                set(g, i, file.clone());
                g.synced_strings[k] = file;
            }
        }
    }
}

/// A scrolling background (panorama below the map, fog above it).
#[derive(Clone, Debug, Default)]
pub struct Backdrop {
    pub file: String,
    /// Pixels per frame ×? (system DB type 13 X/Y speed).
    pub speed: [i32; 2],
    /// Moves with the map.
    pub linked: bool,
    /// Accumulated scroll in pixels.
    pub offset: [f32; 2],
    /// The number the file came from (−2 a file set directly).
    pub number: i32,
}

impl Backdrop {
    /// Loads number `n` from system database type 13 (−1 or less clears).
    pub fn load(&mut self, db: &crate::vars::Db, n: i32) {
        self.number = n;
        if n < 0 {
            if n != -2 {
                self.file.clear();
            }
            return;
        }
        let n = n as usize;
        self.file = db.string(13, n, 0);
        self.speed = [db.int(13, n, 1), db.int(13, n, 2)];
        self.linked = db.int(13, n, 3) == 1;
    }

    pub fn tick(&mut self) {
        // Speeds are in eighths of a pixel per frame (inference: the sample
        // values are small integers for slow drifts).
        self.offset[0] += self.speed[0] as f32 / 8.;
        self.offset[1] += self.speed[1] as f32 / 8.;
    }
}

/// Applies the plain fog/panorama variables (61–68) after commands ran:
/// a new number loads system database type 13 and publishes its speeds.
pub fn sync_backdrops(g: &mut Game) {
    let Game { vars, fog, panorama, .. } = g;
    for (layer, number, speed) in [(fog, 61, 62), (panorama, 66, 67)] {
        let n = vars.sys(number);
        if n != layer.number {
            layer.load(&vars.sysdb, n);
            if n >= 0 {
                vars.set_sys(speed, layer.speed[0]);
                vars.set_sys(speed + 1, layer.speed[1]);
            }
        }
        layer.speed = [vars.sys(speed), vars.sys(speed + 1)];
        layer.tick();
    }
}
