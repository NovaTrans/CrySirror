// SPDX-License-Identifier: MPL-2.0
//! Database and XY-array commands beyond 250 (`Game.exe` 3.739):
//! 251 database CSV (`0xA2BAF0`), 252 database data operations
//! (`0xA2CAE0`), 255 XY-array cells (`0xA2DA40`), 256 XY-array CSV
//! (`0xA2EFF0`) and 257 XY-array data operations (`0xA2FB70`).
//!
//! Shared layout (from the handlers and the editor's display templates):
//! int 0 the type or array (bit 16 of the flags: string 1 names it), int 1
//! the datum or X column (bit 17: string 2 names the datum), int 2 the
//! field or Y row, int 3 the flags, int 4 the count, source or variable.
//! Flags bits 8–11 select the database (0 changeable, 1 system, 2 user),
//! 12–15 the operation, 4–7 an assignment operator, 20–23 the sort order.
//!
//! CSV files (writer `0x947950`, reader `0x948100`): a UTF-8 BOM, a header
//! row of quoted field names, then one row per datum; string cells are
//! quoted with doubled quotes, integers bare, every cell followed by `,`;
//! types that name their data manually end the row with
//! `<<!--DATANAME--!>>name` (commas in the name as `<<COMMA>>`).
//!
//! Only the changeable database accepts insertion and removal (`Game.exe`:
//! "CDB以外のデータベース操作はできません").

use crate::data::command::Command;
use crate::data::database::Datum;
use crate::host::Run;
use crate::interp::{apply, Flow};
use crate::vars::{DbKind, Scope, Vars, XyArray, XyKey};

const DATANAME: &str = "<<!--DATANAME--!>>";

fn kind_of(flags: i32) -> DbKind {
    match (flags >> 8) & 0xf {
        1 => DbKind::System,
        2 => DbKind::User,
        _ => DbKind::Changeable,
    }
}

impl Run<'_> {
    fn db_type(&mut self, vars: &Vars, cmd: &Command, scope: Scope, kind: DbKind) -> Option<usize> {
        let flags = cmd.arg(3);
        if flags & 0x1_0000 != 0 {
            let name = cmd.strings.get(1).cloned().unwrap_or_default();
            let t = vars.db(kind).type_index(&name);
            if t.is_none() {
                log::warn!("WOLF: database type {name:?} does not exist");
            }
            t
        } else {
            usize::try_from(vars.get(self, cmd.arg(0), scope)).ok()
        }
    }

    fn db_datum(&mut self, vars: &Vars, cmd: &Command, scope: Scope, kind: DbKind, ty: usize) -> Option<usize> {
        if cmd.arg(3) & 0x2_0000 != 0 {
            let name = cmd.strings.get(2).cloned().unwrap_or_default();
            vars.db(kind).datum_index(ty, &name)
        } else {
            usize::try_from(vars.get(self, cmd.arg(1), scope)).ok()
        }
    }

    fn xy_key(&mut self, vars: &Vars, cmd: &Command, scope: Scope) -> Option<XyKey> {
        if cmd.arg(3) & 0x1_0000 != 0 {
            let name = crate::text::expand_plain(vars, self, cmd.strings.get(1).map_or("", |s| s.as_str()), scope);
            // Names ending in <S> are reserved (`Game.exe` refuses them).
            if name.ends_with("<S>") {
                log::warn!("WOLF: XY array names ending in <S> are reserved: {name:?}");
                return None;
            }
            Some(XyKey::Name(name))
        } else {
            Some(XyKey::Number(vars.get(self, cmd.arg(0), scope)))
        }
    }

    /// 251: bits 12–15 0 read the CSV file (string 0) into the database from
    /// datum int 1 for int 4 data (0 = every row), 1 write int 4 data from
    /// datum int 1 to the file.
    pub(crate) fn database_csv(&mut self, vars: &mut Vars, cmd: &Command, scope: Scope) -> Flow {
        let flags = cmd.arg(3);
        let kind = kind_of(flags);
        let Some(ty) = self.db_type(vars, cmd, scope, kind) else { return Flow::Next };
        let start = self.db_datum(vars, cmd, scope, kind, ty).unwrap_or(0);
        let count = vars.get(self, cmd.arg(4), scope).max(0) as usize;
        let file = crate::text::expand_plain(vars, self, cmd.string(0), scope);
        let Some(assets) = self.game.assets.clone() else { return Flow::Next };
        match (flags >> 12) & 0xf {
            0 => {
                let Some(bytes) = assets.read_file(&file) else {
                    log::warn!("WOLF: CSV file {file:?} not found");
                    return Flow::Next;
                };
                let text = crate::files::decode_text(&bytes, 2);
                let rows = parse_csv(&text);
                let db = vars.db_mut(kind);
                let fields = db.db.types.get(ty).map_or(0, |t| t.fields.len());
                for (k, row) in rows.iter().skip(1).enumerate() {
                    if count > 0 && k >= count {
                        break;
                    }
                    let d = start + k;
                    for f in 0..fields {
                        let cell = row.cells.get(f).map_or("", |s| s.as_str());
                        if db.is_string(ty, f) {
                            db.set_string(ty, d, f, cell.to_owned());
                        } else {
                            db.set_int(ty, d, f, crate::vars::parse_int(cell));
                        }
                    }
                    if let Some(name) = &row.name
                        && let Some(t) = db.db.types.get_mut(ty)
                        && let Some(datum) = t.data.get_mut(d)
                    {
                        datum.name = name.clone();
                    }
                }
            }
            1 => {
                let db = vars.db(kind);
                let Some(t) = db.db.types.get(ty) else { return Flow::Next };
                let end = if count == 0 { t.data.len() } else { (start + count).min(t.data.len()) };
                let mut out = String::new();
                for f in &t.fields {
                    out.push('"');
                    out.push_str(&f.name.replace('"', "\"\""));
                    out.push_str("\",");
                }
                out.push_str("\r\n");
                for d in start..end {
                    for (f, field) in t.fields.iter().enumerate() {
                        if field.is_string() {
                            out.push('"');
                            out.push_str(&db.string(ty, d, f).replace('"', "\"\""));
                            out.push_str("\",");
                        } else {
                            out.push_str(&db.int(ty, d, f).to_string());
                            out.push(',');
                        }
                    }
                    if t.setting == 0 {
                        out.push_str(DATANAME);
                        out.push_str(&t.data[d].name.replace(',', "<<COMMA>>"));
                        out.push(',');
                    }
                    out.push_str("\r\n");
                }
                let mut bytes = b"\xEF\xBB\xBF".to_vec();
                bytes.extend_from_slice(out.as_bytes());
                if let Err(e) = assets.write_file(&file, &bytes) {
                    log::warn!("WOLF: CSV output {file:?}: {e:#}");
                }
            }
            m => log::warn!("WOLF: database CSV mode {m}"),
        }
        Flow::Next
    }

    /// 252: bits 12–15 0 insert int 4 empty data before datum int 1, 1
    /// remove int 4 data from datum int 1, 2 copy datum int 4 over datum
    /// int 1, 3 sort int 4 data from datum int 1 by field int 2 (bits
    /// 20–23: 0 ascending, 1 descending).
    pub(crate) fn database_data(&mut self, vars: &mut Vars, cmd: &Command, scope: Scope) -> Flow {
        let flags = cmd.arg(3);
        let kind = kind_of(flags);
        let op = (flags >> 12) & 0xf;
        if matches!(op, 0 | 1) && kind != DbKind::Changeable {
            log::warn!("WOLF: data insertion/removal is only allowed in the changeable database");
            return Flow::Next;
        }
        let Some(ty) = self.db_type(vars, cmd, scope, kind) else { return Flow::Next };
        let Some(at) = self.db_datum(vars, cmd, scope, kind, ty) else {
            log::warn!("WOLF: data operation on a negative datum");
            return Flow::Next;
        };
        let field = vars.get(self, cmd.arg(2), scope);
        let n = vars.get(self, cmd.arg(4), scope);
        let db = vars.db_mut(kind);
        let Some(t) = db.db.types.get_mut(ty) else { return Flow::Next };
        let ints = t.fields.iter().filter(|f| f.is_valid() && !f.is_string()).count();
        let strings = t.fields.iter().filter(|f| f.is_string()).count();
        let empty = || Datum { name: String::new(), ints: vec![0; ints], strings: vec![String::new(); strings] };
        match op {
            0 => {
                let at = at.min(t.data.len());
                for _ in 0..n.max(0) {
                    t.data.insert(at, empty());
                }
            }
            1 => {
                let end = (at + n.max(0) as usize).min(t.data.len());
                if at < end {
                    t.data.drain(at..end);
                }
            }
            2 => {
                let Ok(src) = usize::try_from(n) else { return Flow::Next };
                if let Some(d) = t.data.get(src).cloned() {
                    while t.data.len() <= at {
                        t.data.push(empty());
                    }
                    let name = std::mem::take(&mut t.data[at].name);
                    t.data[at] = Datum { name, ..d };
                }
            }
            3 => {
                let end = (at + n.max(0) as usize).min(t.data.len());
                if at >= end || field < 0 {
                    return Flow::Next;
                }
                let descending = (flags >> 20) & 0xf == 1;
                let f = field as usize;
                let key: Vec<(Datum, SortKey)> = (at..end)
                    .map(|d| {
                        let k = match t.value(d, f) {
                            Some(crate::data::database::Value::Int(v)) => SortKey::Int(v),
                            Some(crate::data::database::Value::Str(s)) => SortKey::Str(s.to_owned()),
                            None => SortKey::Int(0),
                        };
                        (t.data[d].clone(), k)
                    })
                    .collect();
                let mut key = key;
                // Stable, as the editor's sort keeps equal data in order.
                key.sort_by(|a, b| if descending { b.1.cmp(&a.1) } else { a.1.cmp(&b.1) });
                for (k, (d, _)) in key.into_iter().enumerate() {
                    t.data[at + k] = d;
                }
            }
            m => log::warn!("WOLF: data operation {m}"),
        }
        Flow::Next
    }

    /// 255: XY-array cells. Bits 12–15 0 write (int 4 the value, a
    /// variable when bits 0–3 are 1; bits 4–7 the operator), 1 read into
    /// variable int 4. Reading X −1 gives the column count, Y −1 the rows
    /// of column X; writing X −2 deletes the array, Y −2 zeroes column X.
    pub(crate) fn xy_cell(&mut self, vars: &mut Vars, cmd: &Command, scope: Scope) -> Flow {
        let flags = cmd.arg(3);
        let Some(key) = self.xy_key(vars, cmd, scope) else { return Flow::Next };
        let x = vars.get(self, cmd.arg(1), scope);
        let y = vars.get(self, cmd.arg(2), scope);
        let assign = (flags >> 4) & 0xf;
        match (flags >> 12) & 0xf {
            0 => {
                if x == -2 {
                    vars.xy.remove(&key);
                    return Flow::Next;
                }
                if y == -2 {
                    if let Some(a) = vars.xy.get_mut(&key) {
                        a.reset_column(x.max(0) as usize);
                    }
                    return Flow::Next;
                }
                let value = if flags & 0xf == 1 { vars.get(self, cmd.arg(4), scope) } else { cmd.arg(4) };
                if x < 0 || y < 0 {
                    log::warn!("WOLF: XY array cell {x}/{y} out of range");
                    return Flow::Next;
                }
                let a = vars.xy.entry(key).or_default();
                let cur = a.get(x as usize, y as usize);
                if !a.set(x as usize, y as usize, apply(assign, cur, value)) {
                    log::warn!("WOLF: XY array index {x}/{y} is 10000 or more");
                }
            }
            1 => {
                let a = vars.xy.get(&key);
                let value = match (x, y) {
                    (-1, _) => a.map_or(0, |a| a.width() as i32),
                    (x, -1) if x >= 0 => a.map_or(0, |a| a.height(x as usize) as i32),
                    (x, y) if x >= 0 && y >= 0 => a.map_or(0, |a| a.get(x as usize, y as usize)),
                    _ => 0,
                };
                let target = cmd.arg(4);
                let cur = vars.get(self, target, scope);
                vars.set(self, target, scope, apply(assign, cur, value));
            }
            m => log::warn!("WOLF: XY array mode {m}"),
        }
        Flow::Next
    }

    /// 256: bits 12–15 0 read the CSV file (string 0) into the array from
    /// column int 1 (int 4 rows, 0 = all), 1 write columns as CSV rows.
    /// Rows are X columns, cells Y values (the array's X axis plays the
    /// datum role, as in the editor's "X列(データ番号)").
    pub(crate) fn xy_csv(&mut self, vars: &mut Vars, cmd: &Command, scope: Scope) -> Flow {
        let flags = cmd.arg(3);
        let Some(key) = self.xy_key(vars, cmd, scope) else { return Flow::Next };
        let start = vars.get(self, cmd.arg(1), scope).max(0) as usize;
        let count = vars.get(self, cmd.arg(4), scope).max(0) as usize;
        let file = crate::text::expand_plain(vars, self, cmd.string(0), scope);
        let Some(assets) = self.game.assets.clone() else { return Flow::Next };
        match (flags >> 12) & 0xf {
            0 => {
                let Some(bytes) = assets.read_file(&file) else {
                    log::warn!("WOLF: CSV file {file:?} not found");
                    return Flow::Next;
                };
                let rows = parse_csv(&crate::files::decode_text(&bytes, 2));
                let a = vars.xy.entry(key).or_default();
                for (k, row) in rows.iter().enumerate() {
                    if count > 0 && k >= count {
                        break;
                    }
                    for (y, cell) in row.cells.iter().enumerate() {
                        a.set(start + k, y, crate::vars::parse_int(cell));
                    }
                }
            }
            1 => {
                let empty = XyArray::default();
                let a = vars.xy.get(&key).unwrap_or(&empty);
                let end = if count == 0 { a.width() } else { (start + count).min(a.width()) };
                let mut out = String::from("\u{feff}");
                for x in start..end {
                    for y in 0..a.height(x) {
                        out.push_str(&a.get(x, y).to_string());
                        out.push(',');
                    }
                    out.push_str("\r\n");
                }
                if let Err(e) = assets.write_file(&file, out.as_bytes()) {
                    log::warn!("WOLF: CSV output {file:?}: {e:#}");
                }
            }
            m => log::warn!("WOLF: XY CSV mode {m}"),
        }
        Flow::Next
    }

    /// 257: the 252 operations on an XY array's X columns (insert, remove,
    /// copy column int 4 over column int 1, sort columns by row int 2).
    pub(crate) fn xy_data(&mut self, vars: &mut Vars, cmd: &Command, scope: Scope) -> Flow {
        let flags = cmd.arg(3);
        let Some(key) = self.xy_key(vars, cmd, scope) else { return Flow::Next };
        let Ok(at) = usize::try_from(vars.get(self, cmd.arg(1), scope)) else { return Flow::Next };
        let row = vars.get(self, cmd.arg(2), scope);
        let n = vars.get(self, cmd.arg(4), scope);
        let a = vars.xy.entry(key).or_default();
        match (flags >> 12) & 0xf {
            0 => {
                if a.columns.len() < at {
                    a.columns.resize_with(at, Vec::new);
                }
                for _ in 0..n.max(0) {
                    a.columns.insert(at, Vec::new());
                }
                a.columns.truncate(crate::vars::XY_LIMIT);
            }
            1 => {
                let end = (at + n.max(0) as usize).min(a.columns.len());
                if at < end {
                    a.columns.drain(at..end);
                }
            }
            2 => {
                if let Some(src) = usize::try_from(n).ok().and_then(|s| a.columns.get(s).cloned()) {
                    if a.columns.len() <= at {
                        a.columns.resize_with(at + 1, Vec::new);
                    }
                    a.columns[at] = src;
                }
            }
            3 => {
                let end = (at + n.max(0) as usize).min(a.columns.len());
                if at < end && row >= 0 {
                    let descending = (flags >> 20) & 0xf == 1;
                    let r = row as usize;
                    a.columns[at..end].sort_by(|p, q| {
                        let (u, v) = (p.get(r).copied().unwrap_or(0), q.get(r).copied().unwrap_or(0));
                        if descending { v.cmp(&u) } else { u.cmp(&v) }
                    });
                }
            }
            m => log::warn!("WOLF: XY data operation {m}"),
        }
        Flow::Next
    }
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum SortKey {
    Int(i32),
    Str(String),
}

pub struct CsvRow {
    pub cells: Vec<String>,
    pub name: Option<String>,
}

/// Parses WOLF CSV text: quoted cells with doubled quotes, bare cells,
/// a trailing `,` per cell, and the data-name marker cell.
pub fn parse_csv(text: &str) -> Vec<CsvRow> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut rows = Vec::new();
    let mut cells = Vec::new();
    let mut cell = String::new();
    let mut quoted = false;
    let mut chars = text.chars().peekable();
    let finish_row = |cells: &mut Vec<String>, rows: &mut Vec<CsvRow>| {
        let mut name = None;
        if let Some(pos) = cells.iter().position(|c: &String| c.starts_with(DATANAME)) {
            name = Some(cells[pos][DATANAME.len()..].replace("<<COMMA>>", ","));
            cells.truncate(pos);
        }
        rows.push(CsvRow { cells: std::mem::take(cells), name });
    };
    let mut row_open = false;
    while let Some(c) = chars.next() {
        row_open = true;
        match c {
            '"' if quoted => {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    cell.push('"');
                } else {
                    quoted = false;
                }
            }
            '"' if cell.is_empty() => quoted = true,
            ',' if !quoted => cells.push(std::mem::take(&mut cell)),
            '\r' if !quoted => {}
            '\n' if !quoted => {
                if !cell.is_empty() {
                    cells.push(std::mem::take(&mut cell));
                }
                finish_row(&mut cells, &mut rows);
                row_open = false;
            }
            c => cell.push(c),
        }
    }
    if row_open {
        if !cell.is_empty() {
            cells.push(cell);
        }
        finish_row(&mut cells, &mut rows);
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_round_trips_the_wolf_layout() {
        let rows = parse_csv("\u{feff}\"a\",\"b\",\r\n\"x\"\"y\",12,<<!--DATANAME--!>>n<<COMMA>>m,\r\n");
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].cells, ["a", "b"]);
        assert_eq!(rows[1].cells, ["x\"y", "12"]);
        assert_eq!(rows[1].name.as_deref(), Some("n,m"));
    }
}
