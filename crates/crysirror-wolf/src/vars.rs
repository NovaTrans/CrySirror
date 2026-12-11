// SPDX-License-Identifier: MPL-2.0
//! Variables and operand ("variable call value") resolution.
//!
//! Ranges (manual `06valueget`; `Game.exe` 3.739 `0x9E3D90` reads,
//! `0x9DE360` resolves addresses, `0xA0A810` rewrites relative forms):
//!
//! | Operand | Meaning |
//! | --- | --- |
//! | below 1000000 | constant |
//! | 1000000 + 10·Y + X | self variable X of map event Y |
//! | 1100000 + X | self variable X of this map event (→ 1000000 + 10·event + X) |
//! | 15000000 + 100·Y + X | self variable X of common event Y (5–9 strings) |
//! | 1600000 + X | self variable X of this common event |
//! | 2000000 + X, 2000000 + 100000·Y + X | normal variable X, spare group Y |
//! | 3000000 + X | string variable X |
//! | 8000000 + X | random 0…X |
//! | 9000000 + X | system variable X |
//! | 9100000 + 10·Y + X, 9180000 + 10·Y + X, 9190000 + X | position, height, shadow, direction, graphic of event Y, party member Y, this event |
//! | 9900000 + X | system string X |
//! | 10AABBBBCC, 11AABBBBCC, 13AABBBBCC | user, changeable, system database type A datum B field C |
//!
//! 1500000…1599999 is reported as an error and reads 0, as in `Game.exe`.
use crate::data::database::{Database, Value};

/// Self variables per common event (0–4 and 10–99 ints, 5–9 strings).
pub const COMMON_SELF: usize = 100;
/// Self variables per map event (0–9).
pub const MAP_SELF: usize = 10;

/// What an operand names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    Constant(i32),
    MapSelf { event: usize, index: usize },
    CommonSelf { event: usize, index: usize },
    Normal { group: usize, index: usize },
    String(usize),
    Random(i32),
    System(usize),
    SystemString(usize),
    /// Event (`None` = player/party, see `party`), field 0–9.
    EventInfo { event: EventRef, field: u32 },
    Db { db: DbKind, ty: usize, datum: usize, field: usize },
    Invalid,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EventRef {
    Map(usize),
    Party(usize),
    This,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DbKind {
    User,
    Changeable,
    System,
}

/// The running event's identity for relative operands.
#[derive(Clone, Copy, Debug, Default)]
pub struct Scope {
    /// The map event running (or that called the common event).
    pub map_event: Option<usize>,
    /// The common event running.
    pub common_event: Option<usize>,
}

/// Rewrites the relative operands as `Game.exe` does before executing.
pub fn absolute(v: i32, scope: Scope) -> i32 {
    if (1_100_000..1_200_000).contains(&v) {
        if let Some(e) = scope.map_event {
            return v - 100_000 + 10 * e as i32;
        }
    }
    if (1_600_000..1_700_000).contains(&v) {
        if let Some(c) = scope.common_event {
            return 15_000_000 + 100 * c as i32 + (v - 1_600_000);
        }
    }
    v
}

/// Classifies an operand (already absolute).
pub fn slot(v: i32, scope: Scope) -> Slot {
    let v = absolute(v, scope);
    // Everything below 1000000 is a constant (`Game.exe` reads it as is;
    // the manual documents −999999…999999).
    if v < 1_000_000 {
        return Slot::Constant(v);
    }
    if v >= 1_000_000_000 {
        let u = v as u32;
        let (db, base) = match u {
            1_000_000_000..=1_099_999_999 => (DbKind::User, 1_000_000_000),
            1_100_000_000..=1_199_999_999 => (DbKind::Changeable, 1_100_000_000),
            1_300_000_000..=1_399_999_999 => (DbKind::System, 1_300_000_000),
            _ => return Slot::Invalid,
        };
        let r = u - base;
        return Slot::Db { db, ty: (r / 1_000_000) as usize, datum: (r % 1_000_000 / 100) as usize, field: (r % 100) as usize };
    }
    match v {
        1_000_000..=1_099_999 => {
            let r = (v - 1_000_000) as usize;
            Slot::MapSelf { event: r / 10, index: r % 10 }
        }
        1_100_000..=1_199_999 | 1_600_000..=1_699_999 => Slot::Invalid,
        2_000_000..=2_999_999 => {
            let r = (v - 2_000_000) as usize;
            Slot::Normal { group: r / 100_000, index: r % 100_000 }
        }
        3_000_000..=3_999_999 => Slot::String((v - 3_000_000) as usize),
        8_000_000..=8_999_999 => Slot::Random(v - 8_000_000),
        9_000_000..=9_099_999 => Slot::System((v - 9_000_000) as usize),
        9_100_000..=9_179_999 => {
            let r = (v - 9_100_000) as usize;
            Slot::EventInfo { event: EventRef::Map(r / 10), field: (r % 10) as u32 }
        }
        9_180_000..=9_189_999 => {
            let r = (v - 9_180_000) as usize;
            Slot::EventInfo { event: EventRef::Party(r / 10), field: (r % 10) as u32 }
        }
        9_190_000..=9_190_009 => Slot::EventInfo { event: EventRef::This, field: (v - 9_190_000) as u32 },
        9_900_000..=9_999_999 => Slot::SystemString((v - 9_900_000) as usize),
        15_000_000..=15_999_999 => {
            let r = (v - 15_000_000) as usize;
            Slot::CommonSelf { event: r / 100, index: r % 100 }
        }
        _ => Slot::Invalid,
    }
}

/// Whether common self variable `index` holds a string.
pub fn common_self_is_string(index: usize) -> bool {
    (5..10).contains(&index)
}

/// A mutable database: the types of the file with values as written.
#[derive(Clone, Debug, Default)]
pub struct Db {
    pub db: Database,
}

impl Db {
    pub fn int(&self, ty: usize, datum: usize, field: usize) -> i32 {
        match self.db.types.get(ty).and_then(|t| t.value(datum, field)) {
            Some(Value::Int(v)) => v,
            _ => 0,
        }
    }
    pub fn string(&self, ty: usize, datum: usize, field: usize) -> String {
        match self.db.types.get(ty).and_then(|t| t.value(datum, field)) {
            Some(Value::Str(s)) => s.to_owned(),
            Some(Value::Int(v)) => v.to_string(),
            None => String::new(),
        }
    }
    pub fn is_string(&self, ty: usize, field: usize) -> bool {
        self.db.types.get(ty).and_then(|t| t.fields.get(field)).is_some_and(|f| f.is_string())
    }
    /// Grows a type's data to hold `datum` (writes past the end extend it,
    /// as the changeable database does).
    fn datum_mut(&mut self, ty: usize, datum: usize) -> Option<&mut crate::data::database::Datum> {
        let t = self.db.types.get_mut(ty)?;
        if datum >= t.data.len() {
            if datum >= 100_000 {
                return None;
            }
            let ints = t.fields.len() - t.fields.iter().filter(|f| f.is_string()).count();
            let strings = t.fields.iter().filter(|f| f.is_string()).count();
            t.data.resize_with(datum + 1, || crate::data::database::Datum { name: String::new(), ints: vec![0; ints], strings: vec![String::new(); strings] });
        }
        t.data.get_mut(datum)
    }
    pub fn set_int(&mut self, ty: usize, datum: usize, field: usize, v: i32) {
        let Some(f) = self.db.types.get(ty).and_then(|t| t.fields.get(field)).cloned() else { return };
        if !f.is_valid() || f.is_string() {
            return;
        }
        if let Some(d) = self.datum_mut(ty, datum) {
            let i = (f.slot - crate::data::database::INT_START) as usize;
            if i >= d.ints.len() {
                d.ints.resize(i + 1, 0);
            }
            d.ints[i] = v;
        }
    }
    pub fn set_string(&mut self, ty: usize, datum: usize, field: usize, v: String) {
        let Some(f) = self.db.types.get(ty).and_then(|t| t.fields.get(field)).cloned() else { return };
        if !f.is_string() {
            return;
        }
        if let Some(d) = self.datum_mut(ty, datum) {
            let i = (f.slot - crate::data::database::STRING_START) as usize;
            if i >= d.strings.len() {
                d.strings.resize(i + 1, String::new());
            }
            d.strings[i] = v;
        }
    }
    /// Resets a datum to the type's field initial values (the 250 "reset"
    /// operations; strings become empty).
    pub fn reset_datum(&mut self, ty: usize, datum: usize) {
        let Some(fields) = self.db.types.get(ty).map(|t| t.fields.clone()) else { return };
        for (i, f) in fields.iter().enumerate() {
            if !f.is_valid() {
                continue;
            }
            if f.is_string() {
                self.set_string(ty, datum, i, String::new());
            } else {
                self.set_int(ty, datum, i, f.default as i32);
            }
        }
    }
    pub fn data_count(&self, ty: usize) -> usize {
        self.db.types.get(ty).map_or(0, |t| t.data.len())
    }
    pub fn field_count(&self, ty: usize) -> usize {
        self.db.types.get(ty).map_or(0, |t| t.fields.iter().filter(|f| f.is_valid()).count())
    }
    pub fn type_name(&self, ty: usize) -> String {
        self.db.types.get(ty).map(|t| t.name.clone()).unwrap_or_default()
    }
    pub fn datum_name(&self, ty: usize, datum: usize) -> String {
        self.db.types.get(ty).and_then(|t| t.data.get(datum)).map(|d| d.name.clone()).unwrap_or_default()
    }
    pub fn field_name(&self, ty: usize, field: usize) -> String {
        self.db.types.get(ty).and_then(|t| t.fields.get(field)).map(|f| f.name.clone()).unwrap_or_default()
    }
    /// Type, datum and field lookup by name (the "by name" operands).
    pub fn type_index(&self, name: &str) -> Option<usize> {
        self.db.types.iter().position(|t| t.name == name)
    }
    pub fn datum_index(&self, ty: usize, name: &str) -> Option<usize> {
        self.db.types.get(ty)?.data.iter().position(|d| d.name == name)
    }
    pub fn field_index(&self, ty: usize, name: &str) -> Option<usize> {
        self.db.types.get(ty)?.fields.iter().position(|f| f.name == name)
    }
}

/// Common event self variables.
#[derive(Clone, Debug)]
pub struct CommonSelf {
    pub ints: [i32; COMMON_SELF],
    pub strings: [String; 5],
}
impl Default for CommonSelf {
    fn default() -> Self {
        Self { ints: [0; COMMON_SELF], strings: Default::default() }
    }
}

/// A string read as a number (`Game.exe` converts the leading integer;
/// text without one is 0).
pub fn parse_int(s: &str) -> i32 {
    let t = s.trim_start();
    let end = t.char_indices().take_while(|&(i, c)| c.is_ascii_digit() || (i == 0 && (c == '-' || c == '+'))).last().map_or(0, |(i, c)| i + c.len_utf8());
    t[..end].parse::<i64>().map_or(0, |v| v.clamp(i32::MIN as i64, i32::MAX as i64) as i32)
}

/// One XY array (manual `04ev_db`): integer cells addressed by X column
/// and Y row, both 0–9999; unset cells read 0.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct XyArray {
    pub columns: Vec<Vec<i32>>,
}

pub const XY_LIMIT: usize = 10_000;

impl XyArray {
    pub fn get(&self, x: usize, y: usize) -> i32 {
        self.columns.get(x).and_then(|c| c.get(y)).copied().unwrap_or(0)
    }
    /// Stores a cell; out-of-range indices are refused (`Game.exe` reports
    /// them as errors).
    pub fn set(&mut self, x: usize, y: usize, v: i32) -> bool {
        if x >= XY_LIMIT || y >= XY_LIMIT {
            return false;
        }
        if self.columns.len() <= x {
            self.columns.resize_with(x + 1, Vec::new);
        }
        let c = &mut self.columns[x];
        if c.len() <= y {
            c.resize(y + 1, 0);
        }
        c[y] = v;
        true
    }
    /// The X column count (the "X列の数" query).
    pub fn width(&self) -> usize {
        self.columns.len()
    }
    /// The Y row count of column `x`.
    pub fn height(&self, x: usize) -> usize {
        self.columns.get(x).map_or(0, Vec::len)
    }
    pub fn reset_column(&mut self, x: usize) {
        if let Some(c) = self.columns.get_mut(x) {
            c.iter_mut().for_each(|v| *v = 0);
        }
    }
}

/// An XY array name: number-called and name-called arrays are separate.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum XyKey {
    Number(i32),
    Name(String),
}

/// All variables of a play (everything a save keeps besides positions).
#[derive(Clone, Debug, Default)]
pub struct Vars {
    pub xy: std::collections::BTreeMap<XyKey, XyArray>,
    /// Normal variables (group 0) and spare groups 1–9.
    pub normal: Vec<Vec<i32>>,
    pub strings: Vec<String>,
    pub system: Vec<i32>,
    pub system_strings: Vec<String>,
    /// Self variables of the current map's events.
    pub map_self: Vec<[i32; MAP_SELF]>,
    pub common_self: Vec<CommonSelf>,
    pub user: Db,
    pub changeable: Db,
    pub sysdb: Db,
}

impl Vars {
    /// Variable counts are the data counts of the system database's name
    /// types (4 strings, 5 system strings, 6 system variables, 14 normal,
    /// 15–23 spare groups); writes past them grow the arrays.
    pub fn new(user: Database, changeable: Database, sysdb: Database, common_events: usize) -> Self {
        let count = |t: usize, min: usize| sysdb.types.get(t).map_or(0, |t| t.data.len()).max(min);
        let normal = (0..10).map(|g| vec![0; count(14 + g, if g == 0 { 1000 } else { 0 })]).collect();
        let strings = vec![String::new(); count(4, 100)];
        let system = vec![0; count(6, 200)];
        let system_strings = vec![String::new(); count(5, 100)];
        let mut v = Vars { user: Db { db: user }, changeable: Db { db: changeable }, sysdb: Db { db: sysdb }, ..Default::default() };
        v.normal = normal;
        v.strings = strings;
        v.system = system;
        v.system_strings = system_strings;
        v.common_self = vec![CommonSelf::default(); common_events];
        v
    }

    pub fn db(&self, k: DbKind) -> &Db {
        match k {
            DbKind::User => &self.user,
            DbKind::Changeable => &self.changeable,
            DbKind::System => &self.sysdb,
        }
    }
    pub fn db_mut(&mut self, k: DbKind) -> &mut Db {
        match k {
            DbKind::User => &mut self.user,
            DbKind::Changeable => &mut self.changeable,
            DbKind::System => &mut self.sysdb,
        }
    }

    pub fn sys(&self, i: usize) -> i32 {
        self.system.get(i).copied().unwrap_or(0)
    }
    pub fn set_sys(&mut self, i: usize, v: i32) {
        if let Some(s) = self.system.get_mut(i) {
            *s = v;
        }
    }
    pub fn normal_var(&self, i: usize) -> i32 {
        self.normal[0].get(i).copied().unwrap_or(0)
    }
}

/// Event information the world supplies to operands (fields of 9100000+).
pub trait World {
    fn event_info(&self, e: EventRef, field: u32) -> i32;
    fn set_event_info(&mut self, e: EventRef, field: u32, v: i32);
    fn event_graphic(&self, e: EventRef) -> String;
    fn random(&mut self, below_or_eq: i32) -> i32;
    /// System variables computed by the engine (frame counts, FPS, …);
    /// `None` reads the stored value.
    fn system_value(&self, _index: usize) -> Option<i32> {
        None
    }
    fn set_system_value(&mut self, _index: usize, _v: i32) -> bool {
        false
    }
}

impl Vars {
    /// Reads an operand as an integer.
    pub fn get(&self, w: &mut dyn World, v: i32, scope: Scope) -> i32 {
        match slot(v, scope) {
            Slot::Constant(c) => c,
            Slot::MapSelf { event, index } => self.map_self.get(event).map_or(0, |s| s[index]),
            Slot::CommonSelf { event, index } => {
                if common_self_is_string(index) {
                    0
                } else {
                    self.common_self.get(event).map_or(0, |s| s.ints[index])
                }
            }
            Slot::Normal { group, index } => self.normal.get(group).and_then(|g| g.get(index)).copied().unwrap_or(0),
            // A string variable in an integer context reads −1 (logged).
            Slot::String(i) => {
                log::warn!("WOLF: string variable {i} read as a number");
                -1
            }
            Slot::Random(n) => w.random(n),
            Slot::System(i) => w.system_value(i).unwrap_or_else(|| self.sys(i)),
            Slot::SystemString(_) => 0,
            Slot::EventInfo { event, field } => w.event_info(event, field),
            Slot::Db { db, ty, datum, field } => self.db(db).int(ty, datum, field),
            Slot::Invalid => {
                log::warn!("WOLF: invalid variable call value {v}");
                0
            }
        }
    }

    /// Writes an integer to an operand's variable (constants are ignored).
    pub fn set(&mut self, w: &mut dyn World, v: i32, scope: Scope, value: i32) {
        match slot(v, scope) {
            Slot::MapSelf { event, index } => {
                if event >= self.map_self.len() && event < 100_000 {
                    self.map_self.resize(event + 1, [0; MAP_SELF]);
                }
                if let Some(s) = self.map_self.get_mut(event) {
                    s[index] = value;
                }
            }
            Slot::CommonSelf { event, index } => {
                if !common_self_is_string(index) {
                    if let Some(s) = self.common_self.get_mut(event) {
                        s.ints[index] = value;
                    }
                }
            }
            Slot::Normal { group, index } => {
                if let Some(g) = self.normal.get_mut(group) {
                    if index >= g.len() && index < 100_000 {
                        g.resize(index + 1, 0);
                    }
                    if let Some(x) = g.get_mut(index) {
                        *x = value;
                    }
                }
            }
            Slot::System(i) => {
                if !w.set_system_value(i, value) {
                    self.set_sys(i, value);
                }
            }
            Slot::EventInfo { event, field } => w.set_event_info(event, field, value),
            Slot::Db { db, ty, datum, field } => self.db_mut(db).set_int(ty, datum, field, value),
            Slot::String(_) | Slot::SystemString(_) | Slot::Constant(_) | Slot::Random(_) | Slot::Invalid => {}
        }
    }

    /// Whether an operand names a string.
    pub fn is_string(&self, v: i32, scope: Scope) -> bool {
        match slot(v, scope) {
            Slot::String(_) | Slot::SystemString(_) => true,
            Slot::CommonSelf { index, .. } => common_self_is_string(index),
            Slot::Db { db, ty, field, .. } => self.db(db).is_string(ty, field),
            Slot::EventInfo { field: 9, .. } => true,
            _ => false,
        }
    }

    /// Reads an operand as a string (numbers format in decimal).
    pub fn get_string(&self, w: &mut dyn World, v: i32, scope: Scope) -> String {
        match slot(v, scope) {
            Slot::String(i) => self.strings.get(i).cloned().unwrap_or_default(),
            Slot::SystemString(i) => self.system_strings.get(i).cloned().unwrap_or_default(),
            Slot::CommonSelf { event, index } if common_self_is_string(index) => self.common_self.get(event).map(|s| s.strings[index - 5].clone()).unwrap_or_default(),
            Slot::Db { db, ty, datum, field } => self.db(db).string(ty, datum, field),
            Slot::EventInfo { event, field: 9 } => w.event_graphic(event),
            _ => self.get(w, v, scope).to_string(),
        }
    }

    pub fn set_string(&mut self, v: i32, scope: Scope, value: String) {
        match slot(v, scope) {
            Slot::String(i) => {
                if i >= self.strings.len() && i < 100_000 {
                    self.strings.resize(i + 1, String::new());
                }
                if let Some(s) = self.strings.get_mut(i) {
                    *s = value;
                }
            }
            Slot::SystemString(i) => {
                if let Some(s) = self.system_strings.get_mut(i) {
                    *s = value;
                }
            }
            Slot::CommonSelf { event, index } if common_self_is_string(index) => {
                if let Some(s) = self.common_self.get_mut(event) {
                    s.strings[index - 5] = value;
                }
            }
            Slot::Db { db, ty, datum, field } => self.db_mut(db).set_string(ty, datum, field, value),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn operand_ranges_follow_the_manual() {
        let s = Scope { map_event: Some(7), common_event: Some(3) };
        assert_eq!(slot(999_999, s), Slot::Constant(999_999));
        assert_eq!(slot(-999_999, s), Slot::Constant(-999_999));
        assert_eq!(slot(1_000_123, s), Slot::MapSelf { event: 12, index: 3 });
        assert_eq!(slot(1_100_004, s), Slot::MapSelf { event: 7, index: 4 });
        assert_eq!(slot(1_600_006, s), Slot::CommonSelf { event: 3, index: 6 });
        assert_eq!(slot(15_000_512, s), Slot::CommonSelf { event: 5, index: 12 });
        assert_eq!(slot(2_100_003, s), Slot::Normal { group: 1, index: 3 });
        assert_eq!(slot(3_000_010, s), Slot::String(10));
        assert_eq!(slot(9_100_052, s), Slot::EventInfo { event: EventRef::Map(5), field: 2 });
        assert_eq!(slot(9_180_011, s), Slot::EventInfo { event: EventRef::Party(1), field: 1 });
        assert_eq!(slot(9_190_009, s), Slot::EventInfo { event: EventRef::This, field: 9 });
        assert_eq!(slot(1_102_000_305, s), Slot::Db { db: DbKind::Changeable, ty: 2, datum: 3, field: 5 });
        assert_eq!(slot(1_312_345_607, s), Slot::Db { db: DbKind::System, ty: 12, datum: 3456, field: 7 });
        assert_eq!(slot(1_200_000_000, s), Slot::Invalid);
        // Without a running map event the relative form stays unresolved.
        assert_eq!(slot(1_100_004, Scope::default()), Slot::Invalid);
    }
}
