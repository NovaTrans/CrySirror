// SPDX-License-Identifier: MPL-2.0
//! The original `save.dat` (102 Processing runtime, static analysis).
//!
//! `save.dat` is a standalone `vf` archive (writer 0x19F770, shared
//! `crysirror_formats_arc::livemaker::{read_archive, write_archive}`),
//! rewritten whole through `save.dat.$$$`. Entries:
//!
//! * `STATUSSAVEDATA` (0x1965CC / reader in 0x195AEC): the 9 characters
//!   `Status%.3d` (version 103), the persistent variables (0x186FFC), the
//!   read marks (0x13AF44), the `@CGDither` byte (0x144FA4) and the
//!   persistent tables (0x110DD0 with flag 1);
//! * `GAMESAVEDATA<n>` (`"%s%d"`, 0x196824): slot version 202, caption,
//!   resume chart and label, then the engine state (see [`SlotHeader`]).
//!
//! Field layouts are those of the writer/reader pairs named on each item.
//! Strings are a 32-bit length and cp932 bytes; floats are x87 80-bit.
use crate::value::Value;
use anyhow::{Context, Result, bail, ensure};

pub const FILE: &str = "save.dat";
pub const STATUS_ENTRY: &str = "STATUSSAVEDATA";
pub const STATUS_VERSION: u32 = 103;
pub const SLOT_VERSION: u32 = 202;
/// 0x7C7E8 rejects longer strings ("Invalid string data").
const MAX_STRING: usize = 10 * 1024 * 1024;
const MAX_ITEMS: usize = 1 << 20;

pub fn slot_entry(slot: i32) -> String {
    format!("GAMESAVEDATA{slot}")
}

pub fn slot_of(entry: &str) -> Option<i32> {
    entry.get(..12).filter(|p| p.eq_ignore_ascii_case("GAMESAVEDATA"))?;
    entry[12..].parse().ok()
}

// ------------------------------------------------------------- primitives

pub(crate) struct In<'a> {
    data: &'a [u8],
    at: usize,
}
impl<'a> In<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Self { data, at: 0 }
    }
    pub fn rest(&self) -> usize {
        self.data.len() - self.at
    }
    pub fn bytes(&mut self, n: usize) -> Result<&'a [u8]> {
        ensure!(n <= self.rest(), "save data ends inside a field ({n} bytes at {})", self.at);
        let b = &self.data[self.at..self.at + n];
        self.at += n;
        Ok(b)
    }
    pub fn u8(&mut self) -> Result<u8> {
        Ok(self.bytes(1)?[0])
    }
    pub fn flag(&mut self) -> Result<bool> {
        Ok(self.u8()? != 0)
    }
    pub fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.bytes(4)?.try_into().unwrap()))
    }
    pub fn i32(&mut self) -> Result<i32> {
        Ok(self.u32()? as i32)
    }
    pub fn count(&mut self) -> Result<usize> {
        let n = self.u32()? as usize;
        ensure!(n <= MAX_ITEMS && n <= self.rest(), "save data count {n} exceeds the data");
        Ok(n)
    }
    pub fn ext(&mut self) -> Result<f64> {
        Ok(ext_to_f64(self.bytes(10)?.try_into().unwrap()))
    }
    pub fn string(&mut self) -> Result<String> {
        let n = self.u32()? as usize;
        ensure!(n <= MAX_STRING, "Invalid string data");
        let (s, _, bad) = encoding_rs::SHIFT_JIS.decode(self.bytes(n)?);
        ensure!(!bad, "save string is not cp932");
        Ok(s.into_owned())
    }
}

#[derive(Default)]
pub(crate) struct Out(pub Vec<u8>);
impl Out {
    pub fn bytes(&mut self, b: &[u8]) {
        self.0.extend_from_slice(b);
    }
    pub fn u8(&mut self, v: u8) {
        self.0.push(v);
    }
    pub fn flag(&mut self, v: bool) {
        self.0.push(u8::from(v));
    }
    pub fn u32(&mut self, v: u32) {
        self.bytes(&v.to_le_bytes());
    }
    pub fn i32(&mut self, v: i32) {
        self.bytes(&v.to_le_bytes());
    }
    pub fn count(&mut self, n: usize) -> Result<()> {
        ensure!(n <= MAX_ITEMS, "save data count {n}");
        self.u32(n as u32);
        Ok(())
    }
    pub fn ext(&mut self, v: f64) {
        self.bytes(&f64_to_ext(v));
    }
    pub fn string(&mut self, s: &str) -> Result<()> {
        let (b, _, bad) = encoding_rs::SHIFT_JIS.encode(s);
        ensure!(!bad, "'{s}' has characters outside cp932");
        ensure!(b.len() <= MAX_STRING, "save string too long");
        self.u32(b.len() as u32);
        self.bytes(&b);
        Ok(())
    }
}

/// x87 80-bit extended to f64 (round to nearest).
pub fn ext_to_f64(b: [u8; 10]) -> f64 {
    let mant = u64::from_le_bytes(b[..8].try_into().unwrap());
    let se = u16::from_le_bytes([b[8], b[9]]);
    let sign = if se & 0x8000 != 0 { -1.0 } else { 1.0 };
    let exp = i32::from(se & 0x7FFF);
    if exp == 0x7FFF {
        return if mant << 1 == 0 { sign * f64::INFINITY } else { f64::NAN };
    }
    if mant == 0 {
        return sign * 0.0;
    }
    // value = mant · 2^(exp − 16383 − 63); scale in two exact steps.
    let mut e = (if exp == 0 { 1 } else { exp }) - 16383 - 63;
    let mut v = mant as f64;
    while e > 1000 {
        v *= 2f64.powi(1000);
        e -= 1000;
    }
    while e < -1000 {
        v *= 2f64.powi(-1000);
        e += 1000;
    }
    sign * v * 2f64.powi(e)
}

/// f64 to x87 80-bit extended (exact).
pub fn f64_to_ext(v: f64) -> [u8; 10] {
    let bits = v.to_bits();
    let sign = ((bits >> 63) as u16) << 15;
    let exp = ((bits >> 52) & 0x7FF) as i32;
    let frac = bits & ((1 << 52) - 1);
    let (e, mant) = if exp == 0x7FF {
        (0x7FFF, if frac == 0 { 1 << 63 } else { (1 << 63) | (1 << 62) })
    } else if exp == 0 && frac == 0 {
        (0, 0)
    } else if exp == 0 {
        // Subnormal: normalise.
        let shift = frac.leading_zeros() as i32;
        (1 - 1023 + 16383 - (shift - 11), frac << shift)
    } else {
        (exp - 1023 + 16383, (1 << 63) | (frac << 11))
    };
    let mut out = [0u8; 10];
    out[..8].copy_from_slice(&mant.to_le_bytes());
    out[8..].copy_from_slice(&(sign | e as u16).to_le_bytes());
    out
}

// --------------------------------------------------------------- variables

/// One variable record (0x186754 / 0x1867B0): type byte (1 Int, 2 Float,
/// 3 Flag, 4 Str), name, value (`TParam` 0x17CD0C: dimension list, then
/// count and elements), then +37 persistent, +36 (never set by the runtime
/// paths traced; preserved), +40 owning call level (−1 global), +44 private.
#[derive(Clone, Debug, PartialEq)]
pub struct NativeVar {
    pub ty: u8,
    pub name: String,
    pub dims: Vec<u32>,
    pub values: Vec<Value>,
    pub keep: bool,
    pub reserved: u8,
    pub level: i32,
    pub private: bool,
}

impl NativeVar {
    pub(crate) fn read(r: &mut In, ty: u8) -> Result<Self> {
        let name = r.string()?;
        let n = r.count()?;
        let dims = (0..n).map(|_| r.u32()).collect::<Result<Vec<_>>>()?;
        let n = r.count()?;
        let values = (0..n)
            .map(|_| {
                Ok(match ty {
                    1 => Value::Int(r.i32()?),
                    2 => Value::Float(r.ext()?),
                    3 => Value::Flag(r.flag()?),
                    4 => Value::Str(r.string()?),
                    other => bail!("save variable '{name}' has type {other}"),
                })
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(Self { ty, name, dims, values, keep: r.flag()?, reserved: r.u8()?, level: r.i32()?, private: r.flag()? })
    }
    pub(crate) fn write(&self, w: &mut Out) -> Result<()> {
        w.string(&self.name)?;
        w.count(self.dims.len())?;
        self.dims.iter().for_each(|d| w.u32(*d));
        w.count(self.values.len())?;
        for v in &self.values {
            match (self.ty, v) {
                (1, v) => w.i32(v.as_int()),
                (2, v) => w.ext(v.as_float()),
                (3, v) => w.flag(v.truthy()),
                (4, v) => w.string(&v.as_str())?,
                (other, _) => bail!("save variable '{}' has type {other}", self.name),
            }
        }
        w.flag(self.keep);
        w.u8(self.reserved);
        w.i32(self.level);
        w.flag(self.private);
        Ok(())
    }
}

/// The variable list (0x186FFC / 0x187184): count, then type byte and
/// record per variable.
fn read_vars(r: &mut In) -> Result<Vec<NativeVar>> {
    let n = r.count()?;
    (0..n).map(|_| { let ty = r.u8()?; NativeVar::read(r, ty) }).collect()
}
fn write_vars(w: &mut Out, vars: &[NativeVar]) -> Result<()> {
    w.count(vars.len())?;
    for v in vars {
        w.u8(v.ty);
        v.write(w)?;
    }
    Ok(())
}

// -------------------------------------------------------------- read marks

/// Read marks (TLiveReadList 0x13AF44 / 0x13AFD0): per chart its name and
/// two equal-length arrays (command index, message page; appended by
/// 0x13AC4C), then the pending mark committed by 0x13AEB8: chart, command,
/// page and message box name.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ReadMarks {
    pub charts: Vec<(String, Vec<(u32, u32)>)>,
    pub pending_chart: String,
    pub pending_command: i32,
    pub pending_page: i32,
    pub pending_box: String,
}
impl ReadMarks {
    fn read(r: &mut In) -> Result<Self> {
        let n = r.count()?;
        let mut charts = Vec::with_capacity(n);
        for _ in 0..n {
            let name = r.string()?;
            let k = r.count()?;
            let commands = (0..k).map(|_| r.u32()).collect::<Result<Vec<_>>>()?;
            let pages = (0..k).map(|_| r.u32()).collect::<Result<Vec<_>>>()?;
            charts.push((name, commands.into_iter().zip(pages).collect()));
        }
        Ok(Self { charts, pending_chart: r.string()?, pending_command: r.i32()?, pending_page: r.i32()?, pending_box: r.string()? })
    }
    fn write(&self, w: &mut Out) -> Result<()> {
        w.count(self.charts.len())?;
        for (name, marks) in &self.charts {
            w.string(name)?;
            w.count(marks.len())?;
            marks.iter().for_each(|m| w.u32(m.0));
            marks.iter().for_each(|m| w.u32(m.1));
        }
        w.string(&self.pending_chart)?;
        w.i32(self.pending_command);
        w.i32(self.pending_page);
        w.string(&self.pending_box)
    }
}

// ------------------------------------------------------------------ tables

/// One `TDBTable` (0x110198 / 0x11020C): name, persistent flag, fields
/// (0x10EA6C: count, then size, name and type each; strings store size+1
/// bytes, 0x10E93C), records as fixed-size rows, current record.
#[derive(Clone, Debug, PartialEq)]
pub struct NativeTable {
    pub name: String,
    pub keep: bool,
    /// (name, type 1..4, stored size).
    pub fields: Vec<(String, u8, u32)>,
    pub records: Vec<Vec<u8>>,
    pub rec: i32,
}
impl NativeTable {
    fn read(r: &mut In) -> Result<Self> {
        let name = r.string()?;
        let keep = r.flag()?;
        let n = r.count()?;
        let mut fields = Vec::with_capacity(n);
        for _ in 0..n {
            let size = r.u32()?;
            let field = r.string()?;
            fields.push((field, r.u8()?, size));
        }
        let width: usize = fields.iter().map(|f| f.2 as usize).sum();
        let n = r.u32()? as usize;
        ensure!(n <= MAX_ITEMS && n.saturating_mul(width) <= r.rest(), "table '{name}' records exceed the data");
        let records = (0..n).map(|_| Ok(r.bytes(width)?.to_vec())).collect::<Result<Vec<_>>>()?;
        Ok(Self { name, keep, fields, records, rec: r.i32()? })
    }
    fn write(&self, w: &mut Out) -> Result<()> {
        w.string(&self.name)?;
        w.flag(self.keep);
        w.count(self.fields.len())?;
        for (name, ty, size) in &self.fields {
            w.u32(*size);
            w.string(name)?;
            w.u8(*ty);
        }
        w.count(self.records.len())?;
        self.records.iter().for_each(|r| w.bytes(r));
        w.i32(self.rec);
        Ok(())
    }

    pub fn from_table(t: &crate::db::Table) -> Result<Self> {
        let fields: Vec<(String, u8, u32)> = t
            .fields
            .iter()
            .enumerate()
            .map(|(i, f)| {
                let (ty, size) = match t.field_type(i) {
                    crate::value::VarType::Int => (1, 4),
                    crate::value::VarType::Float => (2, 10),
                    crate::value::VarType::Flag => (3, 1),
                    crate::value::VarType::Str => (4, t.field_size(i) + 1),
                };
                (f.clone(), ty, size)
            })
            .collect();
        let mut records = Vec::with_capacity(t.rows.len());
        for row in &t.rows {
            let mut rec = Vec::new();
            for (i, (name, ty, size)) in fields.iter().enumerate() {
                let cell = row.get(i).cloned().unwrap_or_default();
                match ty {
                    1 => rec.extend_from_slice(&Value::Str(cell).coerce(crate::value::VarType::Int).as_int().to_le_bytes()),
                    2 => rec.extend_from_slice(&f64_to_ext(Value::Str(cell).coerce(crate::value::VarType::Float).as_float())),
                    3 => rec.push(u8::from(Value::Str(cell).coerce(crate::value::VarType::Flag).truthy())),
                    _ => {
                        let (b, _, bad) = encoding_rs::SHIFT_JIS.encode(&cell);
                        ensure!(!bad, "table '{}' field '{name}' has characters outside cp932", t.name);
                        // Truncated to the declared size, NUL-padded.
                        let keep = b.len().min(*size as usize - 1);
                        rec.extend_from_slice(&b[..keep]);
                        rec.resize(rec.len() + *size as usize - keep, 0);
                    }
                }
            }
            records.push(rec);
        }
        Ok(Self { name: t.name.clone(), keep: t.keep, fields, records, rec: t.rec })
    }

    pub fn to_table(&self) -> Result<crate::db::Table> {
        use crate::value::VarType;
        let mut t = crate::db::Table { name: self.name.clone(), keep: self.keep, rec: self.rec, ..Default::default() };
        for (name, ty, size) in &self.fields {
            t.fields.push(name.clone());
            t.field_types.push(VarType::from_param(*ty)?);
            t.field_sizes.push(if *ty == 4 { size.saturating_sub(1) } else { 80 });
        }
        for rec in &self.records {
            let mut at = 0;
            let mut row = Vec::with_capacity(self.fields.len());
            for (_, ty, size) in &self.fields {
                let b = &rec[at..at + *size as usize];
                at += *size as usize;
                row.push(match ty {
                    1 => i32::from_le_bytes(b[..4].try_into().context("int field size")?).to_string(),
                    2 => Value::Float(ext_to_f64(b[..10].try_into().context("float field size")?)).as_str(),
                    3 => Value::Flag(b.first().is_some_and(|v| *v != 0)).as_str(),
                    _ => encoding_rs::SHIFT_JIS.decode(&b[..b.iter().position(|c| *c == 0).unwrap_or(b.len())]).0.into_owned(),
                });
            }
            t.rows.push(row);
        }
        Ok(t)
    }
}

/// Table list (0x110DD0 / 0x110ED0): version 100, the tables whose
/// persistent flag equals the section's (status 1, slot 0), each preceded by
/// its class byte (0 = TDBTable); slots end with the active table name.
fn read_tables(r: &mut In, slot: bool) -> Result<(Vec<NativeTable>, Option<String>)> {
    let version = r.u32()?;
    ensure!(version == 100, "table list version {version}");
    let n = r.count()?;
    let mut tables = Vec::with_capacity(n);
    for _ in 0..n {
        let class = r.u8()?;
        ensure!(class == 0, "table class {class}");
        tables.push(NativeTable::read(r)?);
    }
    let active = if slot { Some(r.string()?) } else { None };
    Ok((tables, active))
}
fn write_tables(w: &mut Out, tables: &[NativeTable], active: Option<&str>) -> Result<()> {
    w.u32(100);
    w.count(tables.len())?;
    for t in tables {
        w.u8(0);
        t.write(w)?;
    }
    if let Some(a) = active {
        w.string(a)?;
    }
    Ok(())
}

// ------------------------------------------------------------------ status

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status {
    pub vars: Vec<NativeVar>,
    pub marks: ReadMarks,
    pub cg_dither: bool,
    pub tables: Vec<NativeTable>,
}

/// Status reader (0x195AEC): a missing `Status` prefix is version 0 and the
/// stream restarts; read marks from 100, the dither byte above 100, tables
/// from 103.
pub fn read_status(data: &[u8]) -> Result<Status> {
    let mut r = In::new(data);
    let version = match data.get(..9) {
        Some(h) if h.starts_with(b"Status") => {
            r.bytes(9)?;
            std::str::from_utf8(&h[6..]).ok().and_then(|v| v.parse::<u32>().ok()).context("status version")?
        }
        _ => 0,
    };
    let vars = read_vars(&mut r)?;
    let marks = if version >= 100 { ReadMarks::read(&mut r)? } else { ReadMarks::default() };
    let cg_dither = if version > 100 { r.flag()? } else { false };
    let tables = if version >= 103 { read_tables(&mut r, false)?.0 } else { Vec::new() };
    ensure!(r.rest() == 0, "status data has {} trailing bytes", r.rest());
    Ok(Status { vars, marks, cg_dither, tables })
}

pub fn write_status(s: &Status) -> Result<Vec<u8>> {
    let mut w = Out::default();
    w.bytes(format!("Status{STATUS_VERSION:03}").as_bytes());
    write_vars(&mut w, &s.vars)?;
    s.marks.write(&mut w)?;
    w.flag(s.cg_dither);
    write_tables(&mut w, &s.tables, None)?;
    Ok(w.0)
}

// -------------------------------------------------------------- save file

/// Decode `save.dat` into its named entries.
pub fn read_file(data: &[u8]) -> Result<Vec<(String, Vec<u8>)>> {
    crysirror_formats_arc::livemaker::read_archive(data, 100_000, 64 << 20).context("save.dat")
}

/// Replace or add one entry, keeping the others (0x19E94C loads the
/// existing file before 0x19F6C0/0x19F694 replace an entry).
pub fn put_entry(file: Option<&[u8]>, name: &str, bytes: &[u8]) -> Result<Vec<u8>> {
    let mut entries = match file {
        Some(d) => read_file(d)?,
        None => Vec::new(),
    };
    entries.retain(|(n, _)| !n.eq_ignore_ascii_case(name));
    entries.push((name.to_owned(), bytes.to_vec()));
    let refs: Vec<(&str, &[u8])> = entries.iter().map(|(n, b)| (n.as_str(), b.as_slice())).collect();
    crysirror_formats_arc::livemaker::write_archive(&refs)
}

pub fn entry<'a>(entries: &'a [(String, Vec<u8>)], name: &str) -> Option<&'a [u8]> {
    entries.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, b)| b.as_slice())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extended_floats_round_trip() {
        for v in [0.0, -0.0, 1.0, -2.5, 0.1, 1e300, 5e-324, f64::MAX, f64::INFINITY] {
            let e = f64_to_ext(v);
            assert_eq!(ext_to_f64(e).to_bits(), v.to_bits(), "{v}");
        }
        // 1.0 = mantissa 0x8000…, exponent 0x3FFF.
        assert_eq!(f64_to_ext(1.0), [0, 0, 0, 0, 0, 0, 0, 0x80, 0xFF, 0x3F]);
    }

    #[test]
    fn status_round_trips() -> Result<()> {
        let s = Status {
            vars: vec![
                NativeVar { ty: 1, name: "StatusTextSpeed".into(), dims: vec![], values: vec![Value::Int(128)], keep: true, reserved: 0, level: -1, private: false },
                NativeVar { ty: 4, name: "名前".into(), dims: vec![2], values: vec![Value::Str("a".into()), Value::Str(String::new())], keep: true, reserved: 0, level: -1, private: false },
                NativeVar { ty: 2, name: "f".into(), dims: vec![], values: vec![Value::Float(0.5)], keep: true, reserved: 0, level: -1, private: false },
            ],
            marks: ReadMarks { charts: vec![("00000001.lsb".into(), vec![(8, 0), (8, 1)])], pending_command: 8, pending_page: 1, ..Default::default() },
            cg_dither: true,
            tables: vec![NativeTable { name: "t".into(), keep: true, fields: vec![("n".into(), 1, 4), ("s".into(), 4, 3)], records: vec![vec![1, 0, 0, 0, b'a', b'b', 0]], rec: 0 }],
        };
        let bytes = write_status(&s)?;
        assert!(bytes.starts_with(b"Status103"));
        assert_eq!(read_status(&bytes)?, s);
        let t = s.tables[0].to_table()?;
        assert_eq!(t.rows, vec![vec!["1".to_string(), "ab".to_string()]]);
        assert_eq!(NativeTable::from_table(&t)?, s.tables[0]);
        Ok(())
    }

    /// pylivemaker's test fixture, a `save.dat` written by a LiveMaker 2
    /// runtime (status version 103, one entry); present only in a local
    /// reference checkout (not distributed).
    #[test]
    fn reference_status_file_decodes_and_re_encodes_identically() -> Result<()> {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../local/reference/pylivemaker/tests/data/save.dat");
        let Ok(file) = std::fs::read(&path) else {
            eprintln!("skipped: {} is not present", path.display());
            return Ok(());
        };
        let entries = read_file(&file)?;
        assert_eq!(entries.len(), 1);
        let raw = entry(&entries, STATUS_ENTRY).context("status entry")?;
        let status = read_status(raw)?;
        assert_eq!(status.vars.len(), 17);
        assert!(status.vars.iter().all(|v| v.keep && v.level == -1));
        assert_eq!(status.vars[12].name, "StatusTextSpeed");
        assert_eq!(status.vars[12].values, vec![Value::Int(128)]);
        assert_eq!(status.marks.charts[0].0, "00000001.lsb");
        assert_eq!(status.marks.charts[0].1, (0..6).map(|p| (8, p)).collect::<Vec<_>>());
        assert_eq!(write_status(&status)?, raw);
        Ok(())
    }

    #[test]
    fn slot_names() {
        assert_eq!(slot_entry(12), "GAMESAVEDATA12");
        assert_eq!(slot_of("GAMESAVEDATA12"), Some(12));
        assert_eq!(slot_of("STATUSSAVEDATA"), None);
    }
}
