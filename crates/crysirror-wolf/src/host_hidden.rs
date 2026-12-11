// SPDX-License-Identifier: MPL-2.0
//! Hidden codes of 122 operation 0x40200 (`Game.exe` 3.739 `0xA351B0`;
//! manual `04ev_string_specialcode`). The source is `<<NAME…>>argument`;
//! the result is the text stored in the target.
//!
//! Windows speech (`MS_VOICE_*`) has no CrySirror service: playing returns
//! `1` as `Game.exe` always does but is silent, the voice list is empty and
//! "playing" is `0` (recorded gap). `LOAD_CHECK_WOLFX_FILE` reports whether
//! the file can be read, since `.wolfx` decryption is not supported.

use crate::game::Character;
use crate::host::Run;
use crate::host_string::{is_half, strip_codes, width_count};
use crate::vars::{DbKind, Scope, Vars, XyArray, XyKey};

const NOT_FOUND: &str = "<<NotFound>>";

/// `KEY=value` options after the code name, split on `/`.
struct Options<'a> {
    parts: Vec<&'a str>,
}

impl<'a> Options<'a> {
    fn new(head: &'a str) -> Self {
        Self { parts: head.split('/').collect() }
    }
    fn has(&self, key: &str) -> bool {
        self.parts.iter().any(|p| *p == key)
    }
    fn value(&self, key: &str) -> Option<&'a str> {
        self.parts.iter().find_map(|p| p.strip_prefix(key).and_then(|r| r.strip_prefix('=')))
    }
    fn int(&self, key: &str) -> Option<i32> {
        self.value(key).map(crate::vars::parse_int)
    }
}

impl Run<'_> {
    pub(crate) fn hidden_code(&mut self, vars: &mut Vars, source: &str, _scope: Scope) -> String {
        let Some(body) = source.strip_prefix("<<") else {
            log::warn!("WOLF: hidden codes must start with <<");
            return String::new();
        };
        let Some(end) = body.find(">>") else {
            log::warn!("WOLF: hidden code without >>: {source:?}");
            return String::new();
        };
        let (head, arg) = (&body[..end], &body[end + 2..]);
        let opts = Options::new(head);
        let name = opts.parts[0];
        let assets = self.game.assets.clone();
        match name {
            // Files.
            "GET_FILE_EXIST" => flag(assets.as_ref().is_some_and(|a| a.file_exists(arg))),
            "GET_DIRECTORY_EXIST" => flag(assets.as_ref().is_some_and(|a| a.dir_exists(arg))),
            "LOAD_CHECK_WOLFX_FILE" => flag(assets.as_ref().is_some_and(|a| a.read_file(arg).is_some())),
            // Strings.
            "GET_STRING_WIDTH_COUNT" => width_count(arg).to_string(),
            "GET_STRING_BYTE_COUNT" => arg.len().to_string(),
            "AUTO_RETURN_STRING_WIDTH_COUNT" => wrap_width(arg, opts.int("AUTO_RETURN_STRING_WIDTH_COUNT").unwrap_or(0).max(1) as usize),
            n if n.starts_with("CUT_STRING_WIDTH_COUNT") => {
                let limit = opts.int("CUT_STRING_WIDTH_COUNT").unwrap_or(0).max(0) as usize;
                cut_width(arg, limit)
            }
            n if n.starts_with("CUT_LINE_STRING_") => {
                let (a, b) = two_numbers(&n["CUT_LINE_STRING_".len()..]);
                let lines: Vec<&str> = arg.split('\n').collect();
                let (a, b) = (a.max(0) as usize, b.max(0) as usize);
                if a >= lines.len() { String::new() } else { lines[a..=b.min(lines.len() - 1)].join("\n") }
            }
            n if n.starts_with("CUT_STRING_") => {
                let (a, b) = two_numbers(&n["CUT_STRING_".len()..]);
                cut_bytes(arg, a.max(0) as usize, b.max(0) as usize)
            }
            // Events.
            "GET_MAPEVENT_ID_FROM_NAME" => {
                self.game.events.iter().filter(|e| e.name == arg).map(|e| e.id as i32).max().unwrap_or(-1).to_string()
            }
            "GET_MAPEVENT_NAME_FROM_ID" => {
                let id = crate::vars::parse_int(arg);
                self.game.events.iter().find(|e| e.id as i32 == id).map_or(NOT_FOUND.to_owned(), |e| e.name.clone())
            }
            "GET_COMMONEVENT_ID_FROM_NAME" => {
                self.game.project.commons.iter().rposition(|c| c.name == arg).map_or(-1, |i| i as i32).to_string()
            }
            "GET_COMMONEVENT_NAME_FROM_ID" => {
                let id = crate::vars::parse_int(arg);
                usize::try_from(id).ok().and_then(|i| self.game.project.commons.get(i)).map_or(NOT_FOUND.to_owned(), |c| c.name.clone())
            }
            "GET_MAPEV_FILENAME" => {
                let id = crate::vars::parse_int(arg);
                match self.game.events.iter().find(|e| e.id as i32 == id) {
                    Some(e) => match e.tile {
                        Some(t) if e.graphic.is_empty() => format!("<TILE>{t}"),
                        _ => e.graphic.clone(),
                    },
                    None => NOT_FOUND.to_owned(),
                }
            }
            n if n.starts_with("MAKE_EVENT_X") => self.make_event(vars, &opts, arg),
            "DELETE_EVENT_ID" => {
                let id = crate::vars::parse_int(arg);
                match self.game.events.iter().position(|e| e.id as i32 == id) {
                    Some(i) if self.game.events[i].made => {
                        self.game.events.remove(i);
                        "1 <<OK>>".to_owned()
                    }
                    Some(_) => "<<CanNotDelete>> Not <<MAKE_EVENT..>> Event".to_owned(),
                    None => NOT_FOUND.to_owned(),
                }
            }
            n if n.starts_with("SET_EVENT_NAME_ID") => {
                let id = opts.int("SET_EVENT_NAME_ID").unwrap_or(-1);
                match self.game.events.iter_mut().find(|e| e.id as i32 == id) {
                    Some(e) => {
                        e.name = arg.to_owned();
                        "1 <<OK>>".to_owned()
                    }
                    None => NOT_FOUND.to_owned(),
                }
            }
            // Images.
            "GET_TILE_FILENAME" => {
                let n = crate::vars::parse_int(arg);
                let set = self.game.map.as_ref().and_then(|m| self.game.project.tilesets.sets.get(m.tileset as usize));
                match (set, n) {
                    (Some(s), 0) => s.base.clone(),
                    (Some(s), n) if n > 0 => s.autotiles.get(n as usize - 1).filter(|f| !f.is_empty()).cloned().unwrap_or_else(|| NOT_FOUND.to_owned()),
                    _ => NOT_FOUND.to_owned(),
                }
            }
            "GET_FILENAME_FROM_PICTURE" => {
                let n = crate::vars::parse_int(arg);
                match self.game.pictures.get(&n) {
                    Some(p) if p.kind == 2 => p.text.clone(),
                    Some(p) => p.file.clone(),
                    None => NOT_FOUND.to_owned(),
                }
            }
            "GET_IMAGE_SIZE" => match assets.as_ref().and_then(|a| a.image(arg)) {
                Some(i) => format!("{}\n{}", i.width(), i.height()),
                None => NOT_FOUND.to_owned(),
            },
            n if n.starts_with("GET_IMAGE_ARGB_X") => {
                let (x, y) = (opts.int("GET_IMAGE_ARGB_X").unwrap_or(0), opts.int("Y").unwrap_or(0));
                match assets.as_ref().and_then(|a| a.image(arg)) {
                    Some(i) => {
                        let (w, h) = (i.width() as i32, i.height() as i32);
                        if x < 0 || y < 0 || x >= w || y >= h {
                            format!("<<X_Y_Over>> maxX={} maxY={}", w - 1, h - 1)
                        } else {
                            let o = ((y * w + x) * 4) as usize;
                            let p = &i.surface.rgba[o..o + 4];
                            format!("{}\n{}\n{}\n{}", p[3], p[0], p[1], p[2])
                        }
                    }
                    None => NOT_FOUND.to_owned(),
                }
            }
            n if n == "LOAD_IMAGE_TO_XY" || n == "LOAD_IMAGE_TO_XYN" => {
                let named = n.ends_with('N');
                match assets.as_ref().and_then(|a| a.image(arg)) {
                    Some(i) => {
                        let (w, h) = (i.width() as usize, i.height() as usize);
                        for (key, channel) in [("A", 3), ("R", 0), ("G", 1), ("B", 2)] {
                            let Some(k) = xy_key(&opts, key, named) else { continue };
                            let mut a = XyArray::default();
                            for y in 0..h.min(crate::vars::XY_LIMIT) {
                                for x in 0..w.min(crate::vars::XY_LIMIT) {
                                    a.set(x, y, i32::from(i.surface.rgba[(y * w + x) * 4 + channel]));
                                }
                            }
                            vars.xy.insert(k, a);
                        }
                        "1".to_owned()
                    }
                    None => NOT_FOUND.to_owned(),
                }
            }
            n if n == "SAVE_PNG_FROM_XY" || n == "SAVE_PNG_FROM_XYN" => {
                let named = n.ends_with('N');
                let (w, h) = (opts.int("XSIZE").unwrap_or(0).max(1) as u32, opts.int("YSIZE").unwrap_or(0).max(1) as u32);
                let channel = |key: &str| xy_key(&opts, key, named).and_then(|k| vars.xy.get(&k));
                let mut rgba = vec![0u8; (w * h * 4) as usize];
                for y in 0..h as usize {
                    for x in 0..w as usize {
                        let o = (y * w as usize + x) * 4;
                        for (key, c, default) in [("R", 0, 0), ("G", 1, 0), ("B", 2, 0), ("A", 3, 255)] {
                            rgba[o + c] = channel(key).map_or(default, |a| a.get(x, y)).clamp(0, 255) as u8;
                        }
                    }
                }
                let png = crysirror_image::ImageSurface::filled(w, h, [0; 4]).and_then(|mut s| {
                    s.rgba.copy_from_slice(&rgba);
                    crysirror_image::encode_png(&s)
                });
                // `../Save/x.png` targets the save folder: the overlay root.
                let target = arg.strip_prefix("../").map_or_else(|| format!("Data/{arg}"), str::to_owned);
                match (png, assets) {
                    (Ok(bytes), Some(a)) => match a.write_file(&target, &bytes) {
                        Ok(()) => "1".to_owned(),
                        Err(e) => {
                            log::warn!("WOLF: PNG output {target:?}: {e:#}");
                            NOT_FOUND.to_owned()
                        }
                    },
                    _ => NOT_FOUND.to_owned(),
                }
            }
            // Sound.
            "GET_SOUNDTIME" => match assets.as_ref().and_then(|a| a.read_file(arg)) {
                Some(bytes) => {
                    let ext = arg.rsplit('.').next().map(str::to_ascii_lowercase);
                    match crysirror_audio::decoder::open_memory(bytes.into(), ext.as_deref()) {
                        Ok(src) => match src.frame_count() {
                            Some(f) => (f * 1000 / u64::from(src.sample_rate().max(1))).to_string(),
                            None => "-1".to_owned(),
                        },
                        Err(_) => "-1".to_owned(),
                    }
                }
                None => "-1".to_owned(),
            },
            // Speech: no CrySirror service.
            "MS_VOICE_PLAY" => {
                log::warn!("WOLF: Windows speech is not available; {arg:?} not spoken");
                "1".to_owned()
            }
            "GET_MS_VOICE_LIST" => String::new(),
            "GET_MS_VOICE_PLAYING" => "0".to_owned(),
            // Path search.
            n if n.starts_with("FIND_PATH_DIR") => self.find_path(vars, &opts),
            // System.
            "GET_TITLE" => self.game.project.game.title.clone(),
            "GET_TITLE_PLUS" => self.game.project.game.title_plus.clone(),
            n if n.starts_with("GET_ISNUMBER_") => {
                let kind = db_of(&n["GET_ISNUMBER_".len()..]);
                let (t, f) = (opts.int("TYPE").unwrap_or(-1), opts.int("ITEM").unwrap_or(-1));
                let db = vars.db(kind);
                let types = db.db.types.len();
                match usize::try_from(t).ok().and_then(|t| db.db.types.get(t)) {
                    None => format!("-1 <<Error>> Type Overflow: max={}", types as i32 - 1),
                    Some(ty) => match usize::try_from(f).ok().and_then(|f| ty.fields.get(f)) {
                        None => format!("-1 <<Error>> Item Overflow: max={}", ty.fields.len() as i32 - 1),
                        Some(field) => flag(!field.is_string()),
                    },
                }
            }
            n if n.starts_with("GET_TYPENUM_") => vars.db(db_of(&n["GET_TYPENUM_".len()..])).db.types.len().to_string(),
            "GET_XY_LIST" => vars.xy.keys().filter_map(|k| if let XyKey::Number(n) = k { Some(n.to_string()) } else { None }).collect::<Vec<_>>().join("\n"),
            "GET_XYN_LIST" => vars.xy.keys().filter_map(|k| if let XyKey::Name(n) = k { Some(n.clone()) } else { None }).collect::<Vec<_>>().join("\n"),
            // Saves are not cached in memory here; nothing to release.
            "DELETE_SAVE_CACHE" => String::new(),
            other => {
                log::error!("WOLF: unknown hidden code <<{other}>>");
                String::new()
            }
        }
    }

    /// `<<MAKE_EVENT_X=x/Y=y[/TR=t/HALF/COPY=id/EXTEND=a,b/SHADE=n/ID=n/1X1SIZE]>>graphic`.
    fn make_event(&mut self, vars: &mut Vars, opts: &Options<'_>, graphic: &str) -> String {
        const LIMIT: usize = 10_000;
        if self.game.events.len() >= LIMIT {
            return "<<Error>> Events Limit 10000".to_owned();
        }
        let (mut x, mut y) = (opts.int("MAKE_EVENT_X").unwrap_or(0), opts.int("Y").unwrap_or(0));
        if !opts.has("HALF") {
            x *= 2;
            y *= 2;
        }
        let shade = opts.int("SHADE").unwrap_or(0);
        if !(0..=255).contains(&shade) {
            return "<<Error>> SHADE Limit 0-255".to_owned();
        }
        let id = match opts.int("ID") {
            Some(id) if self.game.events.iter().any(|e| e.id as i32 == id) || id < 0 => return "<<Error>> Invalid ID".to_owned(),
            Some(id) => id as usize,
            None => (0..).find(|i| !self.game.events.iter().any(|e| e.id == *i)).unwrap_or(0),
        };
        let mut ev = match opts.int("COPY").and_then(|c| self.game.events.iter().find(|e| e.id as i32 == c)) {
            Some(src) => Character { made: false, ..src.clone() },
            None => Character { opacity: 255, dir: 2, frame: 1, trigger: 0, page: Some(0), made: true, ..Default::default() },
        };
        if let Some(t) = graphic.strip_prefix("<TILE>") {
            let t = crate::vars::parse_int(t);
            if t < 32 {
                return "<<Error>> <TILE> must be >= 32".to_owned();
            }
            ev.tile = Some(t as u32);
            ev.graphic.clear();
        } else if !graphic.is_empty() {
            ev.graphic = graphic.to_owned();
        }
        ev.id = id;
        ev.x = x;
        ev.y = y;
        ev.shadow = shade as u8;
        // /TR: 1 action key, 2 player touch, 3 event touch (page triggers 0, 3, 4).
        ev.trigger = match opts.int("TR") {
            Some(2) => 3,
            Some(3) => 4,
            _ => 0,
        };
        if let Some(ext) = opts.value("EXTEND") {
            let (a, b) = ext.split_once(',').unwrap_or((ext, "0"));
            ev.collision = [crate::vars::parse_int(a).clamp(0, 255) as u8, crate::vars::parse_int(b).clamp(0, 255) as u8];
        }
        if id >= vars.map_self.len() && id < LIMIT {
            vars.map_self.resize(id + 1, [0; crate::vars::MAP_SELF]);
        }
        self.game.events.push(ev);
        id.to_string()
    }

    /// `<<FIND_PATH_DIR4|8_SX=/SY=/EX=/EY=[/POS/TIME/STEP/LEN=/EXE=/MOVE_EV=/LOOP_X/LOOP_Y/LOOP_XY/NO_LOOP/XY=/XYN=]>>`:
    /// a best-first search over whole tiles (map passability; events too
    /// with MOVE_EV). Not guaranteed shortest, as the manual says.
    fn find_path(&mut self, vars: &mut Vars, opts: &Options<'_>) -> String {
        let head = opts.parts[0];
        let eight = head.starts_with("FIND_PATH_DIR8");
        let sx = head.split("_SX=").nth(1).map(crate::vars::parse_int).unwrap_or(0);
        let (sy, ex, ey) = (opts.int("SY").unwrap_or(0), opts.int("EX").unwrap_or(0), opts.int("EY").unwrap_or(0));
        let budget = opts.int("EXE").unwrap_or(5000).clamp(1, 20_000) as usize;
        let Some(map) = self.game.map.clone() else { return "<<NoPath>>".to_owned() };
        let (w, h) = (map.width as i32, map.height as i32);
        let map_loop = vars.sysdb.int(0, self.game.map_id.max(0) as usize, 3);
        let (mut lx, mut ly) = (map_loop & 1 != 0, map_loop & 2 != 0);
        if opts.has("LOOP_X") {
            (lx, ly) = (true, ly);
        }
        if opts.has("LOOP_Y") {
            ly = true;
        }
        if opts.has("LOOP_XY") {
            (lx, ly) = (true, true);
        }
        if opts.has("NO_LOOP") {
            (lx, ly) = (false, false);
        }
        let mover = opts.int("MOVE_EV");
        let game = &*self.game;
        let blocked_by_event = |x: i32, y: i32| -> bool {
            let Some(m) = mover else { return false };
            let me = match m {
                -2 => None,
                -1 => self.this_event,
                id => Some(id as usize),
            };
            game.events.iter().any(|e| {
                Some(e.id) != me && !e.erased && e.page.is_some() && e.flags & crate::game::PAGE_COLLISION != 0 && !e.through() && (e.x - 2 * x).abs() < 2 && (e.y - 2 * y).abs() < 2
            }) || (me.is_some() && (game.player.x - 2 * x).abs() < 2 && (game.player.y - 2 * y).abs() < 2)
        };
        let wrap = |x: i32, y: i32| -> Option<(i32, i32)> {
            let x = if lx { x.rem_euclid(w) } else { x };
            let y = if ly { y.rem_euclid(h) } else { y };
            (x >= 0 && y >= 0 && x < w && y < h).then_some((x, y))
        };
        let passable = |x: i32, y: i32| (0..2).all(|i| (0..2).all(|j| game.tile_passable(2 * x + i, 2 * y + j))) && !blocked_by_event(x, y);
        if !passable(ex, ey) {
            return "<<NoPath>>".to_owned();
        }
        let dirs: &[u8] = if eight { &[2, 4, 6, 8, 1, 3, 7, 9] } else { &[2, 4, 6, 8] };
        let heuristic = |x: i32, y: i32| {
            let dx = (x - ex).abs();
            let dy = (y - ey).abs();
            let dx = if lx { dx.min(w - dx) } else { dx };
            let dy = if ly { dy.min(h - dy) } else { dy };
            if eight { dx.max(dy) } else { dx + dy }
        };
        let mut open = std::collections::BinaryHeap::new();
        let mut came: std::collections::HashMap<(i32, i32), ((i32, i32), u8)> = Default::default();
        let mut cost: std::collections::HashMap<(i32, i32), i32> = Default::default();
        open.push(std::cmp::Reverse((heuristic(sx, sy), 0, sx, sy)));
        cost.insert((sx, sy), 0);
        let mut found = false;
        let mut steps = 0;
        while let Some(std::cmp::Reverse((_, g, x, y))) = open.pop() {
            steps += 1;
            if (x, y) == (ex, ey) {
                found = true;
                break;
            }
            if steps > budget {
                break;
            }
            for &d in dirs {
                let (dx, dy) = crate::game::dir_delta(d);
                let Some((nx, ny)) = wrap(x + dx, y + dy) else { continue };
                if !passable(nx, ny) {
                    continue;
                }
                // Diagonals need both side tiles free.
                if dx != 0 && dy != 0 && !(wrap(x + dx, y).is_some_and(|(a, b)| passable(a, b)) && wrap(x, y + dy).is_some_and(|(a, b)| passable(a, b))) {
                    continue;
                }
                let ng = g + 1;
                if cost.get(&(nx, ny)).is_none_or(|&c| ng < c) {
                    cost.insert((nx, ny), ng);
                    came.insert((nx, ny), ((x, y), d));
                    open.push(std::cmp::Reverse((ng + heuristic(nx, ny), ng, nx, ny)));
                }
            }
        }
        if !found {
            return "<<NoPath/TooFar>>".to_owned();
        }
        let mut path = Vec::new();
        let mut at = (ex, ey);
        while at != (sx, sy) {
            let Some(&(prev, d)) = came.get(&at) else { break };
            path.push((d, at));
            at = prev;
        }
        path.reverse();
        let total = path.len();
        if let Some(len) = opts.int("LEN") {
            path.truncate(len.max(0) as usize);
        }
        let pos = opts.has("POS");
        if let Some(key) = opts.int("XY").map(XyKey::Number).or_else(|| opts.value("XYN").map(|n| XyKey::Name(n.to_owned()))) {
            let mut a = XyArray::default();
            for (k, &(d, (x, y))) in path.iter().enumerate() {
                let (dx, dy) = crate::game::dir_delta(d);
                let (vx, vy) = if pos { (x, y) } else { (dx, dy) };
                a.set(k, 0, vx);
                a.set(k, 1, vy);
            }
            vars.xy.insert(key, a);
        }
        let mut out = String::new();
        if opts.has("STEP") {
            out.push_str(&total.to_string());
            out.push('\n');
        }
        if pos {
            for (_, (x, y)) in &path {
                out.push_str(&format!("{x},{y}/"));
            }
            out.push_str("END");
        } else {
            for (d, _) in &path {
                out.push(char::from(b'0' + d));
            }
            out.push_str("/END");
        }
        if opts.has("TIME") {
            out.push_str(&format!("\nTIME=0/EXE={steps}"));
        }
        out
    }
}

fn flag(b: bool) -> String {
    if b { "1" } else { "0" }.to_owned()
}

fn db_of(s: &str) -> DbKind {
    if s.starts_with('U') {
        DbKind::User
    } else if s.starts_with('S') {
        DbKind::System
    } else {
        DbKind::Changeable
    }
}

fn xy_key(opts: &Options<'_>, key: &str, named: bool) -> Option<XyKey> {
    let v = opts.value(key).filter(|v| !v.is_empty())?;
    Some(if named { XyKey::Name(v.to_owned()) } else { XyKey::Number(crate::vars::parse_int(v)) })
}

/// `A_B` numbers of the cut codes.
fn two_numbers(s: &str) -> (i32, i32) {
    let (a, b) = s.split_once('_').unwrap_or((s, "0"));
    (crate::vars::parse_int(a), crate::vars::parse_int(b))
}

/// Bytes `a..b` of UTF-8 text, extended to the end of a split character.
fn cut_bytes(s: &str, a: usize, b: usize) -> String {
    let end = (a.max(b)).min(s.len());
    let mut start = a.min(s.len());
    while !s.is_char_boundary(start) {
        start += 1;
    }
    let mut end = end.max(start);
    while !s.is_char_boundary(end) {
        end += 1;
    }
    s[start..end].to_owned()
}

/// Text up to a width (half 1, full 2); codes and line breaks are free.
fn cut_width(s: &str, limit: usize) -> String {
    let mut out = String::new();
    let mut width = 0;
    let mut rest = s;
    while !rest.is_empty() {
        let (unit, tail) = crate::host_string::split_first_unit(rest);
        let w = if unit.starts_with('\\') && unit != "\\\\" || unit == "\n" { 0 } else { width_count(unit) };
        if width + w > limit {
            break;
        }
        width += w;
        out.push_str(unit);
        rest = tail;
    }
    out
}

/// Inserts line breaks so no line is wider than `limit`.
fn wrap_width(s: &str, limit: usize) -> String {
    let mut out = String::new();
    let mut width = 0;
    for c in strip_codes(s).chars() {
        if c == '\n' {
            out.push(c);
            width = 0;
            continue;
        }
        let w = if is_half(c) { 1 } else { 2 };
        if width + w > limit && width > 0 {
            out.push('\n');
            width = 0;
        }
        out.push(c);
        width += w;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn string_codes_follow_the_manual() {
        assert_eq!(cut_bytes("ABCDEGGHIJK", 5, 8), "GGH");
        assert_eq!(cut_bytes("ABCDEGGHIJK", 0, 2), "AB");
        assert_eq!(cut_width("あああAいAAA", 8), "あああA");
        assert_eq!(wrap_width("あいうえおかきくけこ", 8), "あいうえ\nおかきく\nけこ");
    }
}
