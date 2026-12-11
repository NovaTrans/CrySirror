// SPDX-License-Identifier: MPL-2.0
//! Databases: user (`DataBase`), variable (`CDataBase`) and system
//! (`SysDatabase`, plus 2.x `SysDataBaseBasic`). The `.project` file holds
//! the types with field and data names, field kinds and editor settings;
//! the `.dat` file holds each field's value slot and every datum's values
//! (ints first, then strings). Version 0xc4 packs the `.dat` body with LZ4.
use super::{Encoding, Kind, Reader, open, unpack_lz4};
use anyhow::{Result, ensure};

/// Field value slots: ints from 1000, strings from 2000.
pub const INT_START: u32 = 1000;
pub const STRING_START: u32 = 2000;
const STRING_DESCRIPTION: u32 = 120_000;

#[derive(Clone, Debug, Default)]
pub struct Field {
    pub name: String,
    /// Value slot (`INT_START + i` or `STRING_START + i`; below 1000 unused).
    pub slot: u32,
    /// Editor kind and settings from the project.
    pub kind: u8,
    pub memo: String,
    pub option_labels: Vec<String>,
    pub option_values: Vec<u32>,
    pub default: u32,
}
impl Field {
    pub fn is_valid(&self) -> bool {
        self.slot >= INT_START
    }
    pub fn is_string(&self) -> bool {
        self.slot >= STRING_START
    }
}

#[derive(Clone, Debug, Default)]
pub struct Datum {
    pub name: String,
    pub ints: Vec<i32>,
    pub strings: Vec<String>,
}

#[derive(Clone, Debug, Default)]
pub struct Type {
    pub name: String,
    pub fields: Vec<Field>,
    pub data: Vec<Datum>,
    pub description: String,
    /// `.dat` type settings (an int; 120000 marks a following string).
    pub setting: u32,
    pub setting_string: Option<String>,
}

impl Type {
    /// The value of field `f` of datum `d`: an int or a string.
    pub fn value(&self, d: usize, f: usize) -> Option<Value<'_>> {
        let field = self.fields.get(f)?;
        let datum = self.data.get(d)?;
        if !field.is_valid() {
            return None;
        }
        // The slot numbers the value among the datum's ints or strings.
        if field.is_string() {
            datum.strings.get((field.slot - STRING_START) as usize).map(|s| Value::Str(s))
        } else {
            datum.ints.get((field.slot - INT_START) as usize).map(|v| Value::Int(*v))
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Value<'a> {
    Int(i32),
    Str(&'a str),
}

#[derive(Clone, Debug, Default)]
pub struct Database {
    pub version: u8,
    pub types: Vec<Type>,
}

impl Database {
    pub fn parse(project: &[u8], dat: &[u8]) -> Result<Self> {
        let o = open(dat, Kind::Database)?;
        let mut types = read_project(project, o.encoding)?;
        let mut r = Reader::new(&o.bytes, o.encoding);
        r.seek(o.body)?;
        let version = r.u8()?;
        let unpacked;
        let mut r = if version == 0xc4 {
            unpacked = unpack_lz4(&mut r)?;
            ensure!(r.eof(), "data after the packed database");
            Reader::new(&unpacked, o.encoding)
        } else {
            r
        };
        let n = r.count()? as usize;
        ensure!(n == types.len(), "database has {n} types, its project {}", types.len());
        for t in &mut types {
            r.expect(&[0xfe, 0xff, 0xff, 0xff], "database type separator")?;
            t.setting = r.u32()?;
            let fields = r.count()? as usize;
            ensure!(fields <= t.fields.len(), "type {} has {fields} field slots for {} fields", t.name, t.fields.len());
            if t.setting == STRING_DESCRIPTION {
                t.setting_string = Some(r.string()?);
            }
            for f in &mut t.fields[..fields] {
                f.slot = r.u32()?;
            }
            t.fields.truncate(fields);
            let data = r.count()? as usize;
            t.data.resize_with(data.max(t.data.len()), Datum::default);
            t.data.truncate(data);
            // Fields without a string slot (also unused ones) store ints.
            let strings = t.fields.iter().filter(|f| f.is_string()).count();
            let ints = t.fields.len() - strings;
            for d in &mut t.data {
                d.ints = (0..ints).map(|_| r.i32()).collect::<Result<_>>()?;
                d.strings = (0..strings).map(|_| r.string()).collect::<Result<_>>()?;
            }
        }
        r.expect_u8(version, "database terminator")?;
        ensure!(r.eof(), "{} bytes after the database", r.remaining());
        Ok(Self { version, types })
    }
}

fn read_project(project: &[u8], encoding: Encoding) -> Result<Vec<Type>> {
    let mut r = Reader::new(project, encoding);
    let n = r.count()?;
    let mut types = Vec::with_capacity(n as usize);
    for _ in 0..n {
        let name = r.string()?;
        let fields = r.count()?;
        let mut t = Type { name, ..Default::default() };
        t.fields = (0..fields).map(|_| Ok(Field { name: r.string()?, ..Default::default() })).collect::<Result<_>>()?;
        let data = r.count()?;
        t.data = (0..data).map(|_| Ok(Datum { name: r.string()?, ..Default::default() })).collect::<Result<_>>()?;
        t.description = r.string()?;
        // Field kinds: a list of at least the field count.
        let kinds = r.count()? as usize;
        let k = r.bytes(kinds)?;
        for (f, &b) in t.fields.iter_mut().zip(k) {
            f.kind = b;
        }
        let n = r.count()? as usize;
        for i in 0..n {
            let s = r.string()?;
            if let Some(f) = t.fields.get_mut(i) {
                f.memo = s;
            }
        }
        let n = r.count()? as usize;
        for i in 0..n {
            let s = r.strings()?;
            if let Some(f) = t.fields.get_mut(i) {
                f.option_labels = s;
            }
        }
        let n = r.count()? as usize;
        for i in 0..n {
            let v = r.u32s()?;
            if let Some(f) = t.fields.get_mut(i) {
                f.option_values = v;
            }
        }
        let n = r.count()? as usize;
        for i in 0..n {
            let v = r.u32()?;
            if let Some(f) = t.fields.get_mut(i) {
                f.default = v;
            }
        }
        types.push(t);
    }
    ensure!(r.eof(), "{} bytes after the database project", r.remaining());
    Ok(types)
}
