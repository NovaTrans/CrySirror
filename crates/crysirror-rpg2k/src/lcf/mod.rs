// SPDX-License-Identifier: MPL-2.0
//! LCF records of RPG Maker 2000/2003: the database (`RPG_RT.ldb`), map tree
//! (`RPG_RT.lmt`), maps (`MapXXXX.lmu`) and saves (`SaveXX.lsd`).
//!
//! The structures in `generated.rs` come from liblcf's schema tables. This
//! module holds the encoding: BER integers, chunk lists terminated by zero, and
//! the records that are not chunked (event and move commands, parameter curves,
//! equipment, rectangles and the map tree). Strings stay in the project's code
//! page as raw bytes so original saves round-trip unchanged.
mod generated;
pub use generated::*;

use anyhow::{Result, bail, ensure};

/// Every count and length is checked against the remaining input before
/// allocation. Files larger than this are refused.
pub const MAX_FILE: usize = 64 << 20;

#[derive(Clone, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Bytes(pub Vec<u8>);
impl std::fmt::Debug for Bytes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:?}", String::from_utf8_lossy(&self.0))
    }
}
impl Bytes {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}
impl From<&str> for Bytes {
    fn from(s: &str) -> Self {
        Bytes(s.as_bytes().to_vec())
    }
}

pub struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
}
impl<'a> Reader<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }
    pub fn eof(&self) -> bool {
        self.pos >= self.data.len()
    }
    pub fn remaining(&self) -> usize {
        self.data.len() - self.pos
    }
    pub fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        ensure!(n <= self.remaining(), "LCF record truncated at {:#x}", self.pos);
        let s = &self.data[self.pos..self.pos + n];
        self.pos += n;
        Ok(s)
    }
    fn sub(&mut self, n: usize) -> Result<Reader<'a>> {
        Ok(Reader::new(self.take(n)?))
    }
    pub fn byte(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }
    fn peek(&self) -> Option<u8> {
        self.data.get(self.pos).copied()
    }
    /// Big-endian base-128 integer with continuation bits. Values wrap as the
    /// original 32-bit reader does, so negative numbers use five bytes.
    pub fn ber(&mut self) -> Result<i32> {
        let mut value: u32 = 0;
        for _ in 0..5 {
            let b = self.byte()?;
            value = (value << 7) | u32::from(b & 0x7f);
            if b & 0x80 == 0 {
                return Ok(value as i32);
            }
        }
        bail!("LCF integer longer than five bytes at {:#x}", self.pos)
    }
    fn count(&mut self, unit: usize) -> Result<usize> {
        let n = self.ber()?;
        ensure!(n >= 0, "negative LCF count");
        let n = n as usize;
        ensure!(n.saturating_mul(unit.max(1)) <= self.remaining(), "LCF count {n} exceeds input");
        Ok(n)
    }
    pub fn ber_value(&mut self) -> Result<i32> {
        if self.eof() { Ok(0) } else { self.ber() }
    }
    pub fn bool_value(&mut self) -> Result<bool> {
        Ok(self.ber_value()? > 0)
    }
    pub fn i8_value(&mut self) -> Result<i8> {
        Ok(if self.eof() { 0 } else { self.byte()? as i8 })
    }
    pub fn u8_value(&mut self) -> Result<u8> {
        Ok(if self.eof() { 0 } else { self.byte()? })
    }
    pub fn u32_value(&mut self) -> Result<u32> {
        if self.remaining() < 4 {
            return Ok(0);
        }
        Ok(u32::from_le_bytes(self.take(4)?.try_into()?))
    }
    pub fn int16_value(&mut self) -> Result<i16> {
        Ok(i16::from_le_bytes(self.take(2)?.try_into()?))
    }
    pub fn f64_value(&mut self) -> Result<f64> {
        if self.remaining() < 8 {
            return Ok(0.);
        }
        Ok(f64::from_le_bytes(self.take(8)?.try_into()?))
    }
    pub fn bytes_value(&mut self) -> Result<Bytes> {
        Ok(Bytes(self.take(self.remaining())?.to_vec()))
    }
    pub fn vu8_value(&mut self) -> Result<Vec<u8>> {
        Ok(self.take(self.remaining())?.to_vec())
    }
    pub fn vbool_value(&mut self) -> Result<Vec<bool>> {
        Ok(self.take(self.remaining())?.iter().map(|&b| b != 0).collect())
    }
    pub fn vi16_value(&mut self) -> Result<Vec<i16>> {
        let b = self.take(self.remaining())?;
        let mut v: Vec<i16> = b.chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]])).collect();
        if b.len() % 2 != 0 {
            v.push(0);
        }
        Ok(v)
    }
    pub fn vi32_value(&mut self) -> Result<Vec<i32>> {
        let b = self.take(self.remaining())?;
        let mut v: Vec<i32> = b.chunks_exact(4).map(|c| i32::from_le_bytes(c.try_into().unwrap())).collect();
        if b.len() % 4 != 0 {
            v.push(0);
        }
        Ok(v)
    }
    pub fn vu32_value(&mut self) -> Result<Vec<u32>> {
        Ok(self.vi32_value()?.into_iter().map(|v| v as u32).collect())
    }
    pub fn empty_value(&mut self) -> Result<()> {
        self.pos = self.data.len();
        Ok(())
    }
    pub fn flags(&mut self, count: usize) -> Result<u32> {
        let mut out = 0;
        let bytes = self.take(self.remaining())?;
        for i in 0..count.min(32) {
            if let Some(b) = bytes.get(i / 8)
                && (b >> (i % 8)) & 1 != 0
            {
                out |= 1 << i;
            }
        }
        Ok(out)
    }
    /// Event command lists carry no count; four zero bytes end them.
    pub fn commands_value(&mut self) -> Result<Vec<EventCommand>> {
        let mut out = Vec::new();
        while let Some(b) = self.peek() {
            if b == 0 {
                self.pos = (self.pos + 4).min(self.data.len());
                break;
            }
            out.push(EventCommand::read(self)?);
        }
        Ok(out)
    }
    pub fn moves_value(&mut self) -> Result<Vec<MoveCommand>> {
        let mut out = Vec::new();
        while !self.eof() {
            out.push(MoveCommand::read(self)?);
        }
        Ok(out)
    }
    /// Maniac Patch string variables: a length, or a gap encoded above 2^32.
    pub fn strings_value(&mut self) -> Result<Vec<Bytes>> {
        let mut out = Vec::new();
        while !self.eof() {
            let mut value: u64 = 0;
            loop {
                let b = self.byte()?;
                value = (value << 7) | u64::from(b & 0x7f);
                ensure!(value < 1 << 40, "Maniac string size");
                if b & 0x80 == 0 {
                    break;
                }
            }
            if value > u64::from(u32::MAX) {
                let gap = (0x8_0000_0000u64.wrapping_sub(value) & 0xffff_ffff) as usize;
                ensure!(out.len() + gap <= 1 << 20, "Maniac string gap");
                out.resize(out.len() + gap, Bytes::default());
            } else {
                out.push(Bytes(self.take(value as usize)?.to_vec()));
            }
        }
        Ok(out)
    }
}

pub struct Writer {
    pub out: Vec<u8>,
    pub is2k3: bool,
}
impl Writer {
    pub fn new(is2k3: bool) -> Self {
        Self { out: Vec::new(), is2k3 }
    }
    pub fn ber(&mut self, v: i32) {
        let v = v as u32;
        let mut n = 1;
        while n < 5 && v >> (7 * n) != 0 {
            n += 1;
        }
        for i in (0..n).rev() {
            let b = ((v >> (7 * i)) & 0x7f) as u8;
            self.out.push(if i > 0 { b | 0x80 } else { b });
        }
    }
    pub fn measure(&mut self, f: impl FnOnce(&mut Writer)) -> i32 {
        let mut w = Writer::new(self.is2k3);
        f(&mut w);
        w.out.len() as i32
    }
    pub fn chunk(&mut self, id: u32, f: impl FnOnce(&mut Writer)) {
        let mut w = Writer::new(self.is2k3);
        f(&mut w);
        self.ber(id as i32);
        self.ber(w.out.len() as i32);
        self.out.extend(w.out);
    }
    pub fn ber_value(&mut self, v: &i32) {
        self.ber(*v)
    }
    pub fn bool_value(&mut self, v: &bool) {
        self.out.push(u8::from(*v))
    }
    pub fn i8_value(&mut self, v: &i8) {
        self.out.push(*v as u8)
    }
    pub fn u8_value(&mut self, v: &u8) {
        self.out.push(*v)
    }
    pub fn u32_value(&mut self, v: &u32) {
        self.out.extend(v.to_le_bytes())
    }
    pub fn f64_value(&mut self, v: &f64) {
        self.out.extend(v.to_le_bytes())
    }
    pub fn bytes_value(&mut self, v: &Bytes) {
        self.out.extend(&v.0)
    }
    pub fn vu8_value(&mut self, v: &[u8]) {
        self.out.extend(v)
    }
    pub fn vbool_value(&mut self, v: &[bool]) {
        self.out.extend(v.iter().map(|&b| u8::from(b)))
    }
    pub fn vi16_value(&mut self, v: &[i16]) {
        for x in v {
            self.out.extend(x.to_le_bytes())
        }
    }
    pub fn vi32_value(&mut self, v: &[i32]) {
        for x in v {
            self.out.extend(x.to_le_bytes())
        }
    }
    pub fn vu32_value(&mut self, v: &[u32]) {
        for x in v {
            self.out.extend(x.to_le_bytes())
        }
    }
    pub fn empty_value(&mut self, _: &()) {}
    pub fn flags(&mut self, v: u32, is2k3: &[bool]) {
        let (mut byte, mut bit) = (0u8, 0);
        for (i, &only2k3) in is2k3.iter().enumerate() {
            if only2k3 && !self.is2k3 {
                continue;
            }
            byte |= (((v >> i) & 1) as u8) << bit;
            bit += 1;
            if bit == 8 {
                self.out.push(byte);
                (byte, bit) = (0, 0);
            }
        }
        if bit != 0 {
            self.out.push(byte);
        }
    }
    pub fn commands_value(&mut self, v: &[EventCommand]) {
        for c in v {
            c.write(self);
        }
        self.out.extend([0; 4]);
    }
    pub fn moves_value(&mut self, v: &[MoveCommand]) {
        for c in v {
            c.write(self);
        }
    }
    pub fn strings_value(&mut self, v: &[Bytes]) {
        for s in v {
            self.ber(s.0.len() as i32);
            self.out.extend(&s.0);
        }
    }
}

pub trait Value: Sized {
    fn read(r: &mut Reader<'_>) -> Result<Self>;
    fn write(&self, w: &mut Writer);
}
pub trait Chunks: Default {
    const TERMINATED: bool;
    const INDEXED: bool;
    fn id(&self) -> i32;
    fn set_id(&mut self, id: i32);
    fn read_chunk(&mut self, id: u32, r: &mut Reader<'_>) -> Result<bool>;
    fn write_chunks(&self, w: &mut Writer, base: &Self);
}
pub fn read_struct<T: Chunks>(r: &mut Reader<'_>) -> Result<T> {
    let mut v = T::default();
    while !r.eof() {
        let id = r.ber()?;
        if id == 0 {
            break;
        }
        let len = r.ber()?;
        ensure!(len >= 0, "negative LCF chunk length");
        let mut sub = r.sub(len as usize)?;
        // Unknown chunks are kept out of the typed record; liblcf skips them too.
        v.read_chunk(id as u32, &mut sub)?;
    }
    Ok(v)
}
pub fn write_struct<T: Chunks>(v: &T, w: &mut Writer) {
    v.write_chunks(w, &T::default());
    if T::TERMINATED {
        w.ber(0);
    }
}
pub fn read_value<T: Value>(r: &mut Reader<'_>) -> Result<T> {
    T::read(r)
}
pub fn write_value<T: Value>(w: &mut Writer, v: &T) {
    v.write(w)
}
pub fn read_array<T: Chunks>(r: &mut Reader<'_>) -> Result<Vec<T>> {
    let n = r.count(2)?;
    let mut out = Vec::with_capacity(n);
    for _ in 0..n {
        let id = if T::INDEXED { r.ber()? } else { 0 };
        let mut v: T = read_struct(r)?;
        v.set_id(id);
        out.push(v);
    }
    Ok(out)
}
pub fn write_array<T: Chunks>(w: &mut Writer, v: &[T]) {
    w.ber(v.len() as i32);
    for x in v {
        if T::INDEXED {
            w.ber(x.id());
        }
        write_struct(x, w);
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct EventCommand {
    pub code: i32,
    pub indent: i32,
    pub string: Bytes,
    pub parameters: Vec<i32>,
}
impl Value for EventCommand {
    fn read(r: &mut Reader<'_>) -> Result<Self> {
        let code = r.ber()?;
        if code == 0 {
            return Ok(Self::default());
        }
        let indent = r.ber()?;
        let n = r.count(1)?;
        let string = Bytes(r.take(n)?.to_vec());
        let n = r.count(1)?;
        let mut parameters = Vec::with_capacity(n);
        for _ in 0..n {
            parameters.push(r.ber()?);
        }
        Ok(Self { code, indent, string, parameters })
    }
    fn write(&self, w: &mut Writer) {
        w.ber(self.code);
        w.ber(self.indent);
        w.ber(self.string.0.len() as i32);
        w.out.extend(&self.string.0);
        w.ber(self.parameters.len() as i32);
        for &p in &self.parameters {
            w.ber(p);
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct MoveCommand {
    pub command_id: i32,
    pub parameter_string: Bytes,
    pub parameter_a: i32,
    pub parameter_b: i32,
    pub parameter_c: i32,
}
impl Value for MoveCommand {
    fn read(r: &mut Reader<'_>) -> Result<Self> {
        use enums::move_command_code as c;
        let mut m = Self { command_id: r.ber()?, ..Default::default() };
        match m.command_id {
            c::SWITCH_ON | c::SWITCH_OFF => m.parameter_a = r.ber()?,
            c::CHANGE_GRAPHIC => {
                let n = r.count(1)?;
                m.parameter_string = Bytes(r.take(n)?.to_vec());
                m.parameter_a = r.ber()?;
            }
            c::PLAY_SOUND_EFFECT => {
                let n = r.count(1)?;
                m.parameter_string = Bytes(r.take(n)?.to_vec());
                m.parameter_a = r.ber()?;
                m.parameter_b = r.ber()?;
                m.parameter_c = r.ber()?;
            }
            _ => {}
        }
        Ok(m)
    }
    fn write(&self, w: &mut Writer) {
        use enums::move_command_code as c;
        w.ber(self.command_id);
        match self.command_id {
            c::SWITCH_ON | c::SWITCH_OFF => w.ber(self.parameter_a),
            c::CHANGE_GRAPHIC => {
                w.ber(self.parameter_string.0.len() as i32);
                w.out.extend(&self.parameter_string.0);
                w.ber(self.parameter_a);
            }
            c::PLAY_SOUND_EFFECT => {
                w.ber(self.parameter_string.0.len() as i32);
                w.out.extend(&self.parameter_string.0);
                w.ber(self.parameter_a);
                w.ber(self.parameter_b);
                w.ber(self.parameter_c);
            }
            _ => {}
        }
    }
}

/// Six curves of 16-bit values, one entry per level.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Parameters {
    pub maxhp: Vec<i16>,
    pub maxsp: Vec<i16>,
    pub attack: Vec<i16>,
    pub defense: Vec<i16>,
    pub spirit: Vec<i16>,
    pub agility: Vec<i16>,
}
impl Parameters {
    pub fn setup(&mut self, final_level: i32) {
        let n = final_level.max(0) as usize;
        for (v, fill) in [(&mut self.maxhp, 1), (&mut self.maxsp, 0), (&mut self.attack, 1), (&mut self.defense, 1), (&mut self.spirit, 1), (&mut self.agility, 1)] {
            if v.len() < n {
                v.resize(n, fill);
            }
        }
    }
}
impl Value for Parameters {
    fn read(r: &mut Reader<'_>) -> Result<Self> {
        let n = r.remaining() / 12;
        let mut curve = || -> Result<Vec<i16>> {
            Ok(r.take(n * 2)?.chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]])).collect())
        };
        Ok(Self { maxhp: curve()?, maxsp: curve()?, attack: curve()?, defense: curve()?, spirit: curve()?, agility: curve()? })
    }
    fn write(&self, w: &mut Writer) {
        for v in [&self.maxhp, &self.maxsp, &self.attack, &self.defense, &self.spirit, &self.agility] {
            w.vi16_value(v);
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Equipment {
    pub weapon_id: i16,
    pub shield_id: i16,
    pub armor_id: i16,
    pub helmet_id: i16,
    pub accessory_id: i16,
}
impl Equipment {
    pub fn slots(&self) -> [i16; 5] {
        [self.weapon_id, self.shield_id, self.armor_id, self.helmet_id, self.accessory_id]
    }
}
impl Value for Equipment {
    fn read(r: &mut Reader<'_>) -> Result<Self> {
        Ok(Self { weapon_id: r.int16_value()?, shield_id: r.int16_value()?, armor_id: r.int16_value()?, helmet_id: r.int16_value()?, accessory_id: r.int16_value()? })
    }
    fn write(&self, w: &mut Writer) {
        w.vi16_value(&self.slots());
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rect {
    pub l: u32,
    pub t: u32,
    pub r: u32,
    pub b: u32,
}
impl Value for Rect {
    fn read(r: &mut Reader<'_>) -> Result<Self> {
        Ok(Self { l: r.u32_value()?, t: r.u32_value()?, r: r.u32_value()?, b: r.u32_value()? })
    }
    fn write(&self, w: &mut Writer) {
        w.vu32_value(&[self.l, self.t, self.r, self.b]);
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct TreeMap {
    pub maps: Vec<MapInfo>,
    pub tree_order: Vec<i32>,
    pub active_node: i32,
    pub start: Start,
}
impl Value for TreeMap {
    fn read(r: &mut Reader<'_>) -> Result<Self> {
        let maps = read_array(r)?;
        let n = r.count(1)?;
        let mut tree_order = Vec::with_capacity(n);
        for _ in 0..n {
            tree_order.push(r.ber()?);
        }
        let active_node = r.ber()?;
        let start = read_struct(r)?;
        Ok(Self { maps, tree_order, active_node, start })
    }
    fn write(&self, w: &mut Writer) {
        write_array(w, &self.maps);
        w.ber(self.tree_order.len() as i32);
        for &m in &self.tree_order {
            w.ber(m);
        }
        w.ber(self.active_node);
        write_struct(&self.start, w);
    }
}

fn header<'a>(data: &'a [u8], expected: &str) -> Result<Reader<'a>> {
    ensure!(data.len() <= MAX_FILE, "LCF file exceeds {MAX_FILE} bytes");
    let mut r = Reader::new(data);
    let n = r.count(1)?;
    let h = r.take(n)?;
    ensure!(h.len() == expected.len(), "not an RPG Maker 2000/2003 {expected} file");
    if h != expected.as_bytes() {
        log::warn!("LCF header {:?} where {expected} was expected", String::from_utf8_lossy(h));
    }
    Ok(r)
}
fn with_header(name: &str, is2k3: bool, f: impl FnOnce(&mut Writer)) -> Vec<u8> {
    let mut w = Writer::new(is2k3);
    w.ber(name.len() as i32);
    w.out.extend(name.as_bytes());
    f(&mut w);
    w.out
}

impl Database {
    pub fn load(data: &[u8]) -> Result<Self> {
        let mut db: Database = read_struct(&mut header(data, "LcfDataBase")?)?;
        let is2k3 = db.is2k3();
        for actor in &mut db.actors {
            actor.setup(is2k3);
        }
        Ok(db)
    }
    pub fn is2k3(&self) -> bool {
        self.system.ldb_id == 2003
    }
    pub fn save(&self) -> Vec<u8> {
        with_header("LcfDataBase", self.is2k3(), |w| write_struct(self, w))
    }
}
impl Actor {
    pub fn setup(&mut self, is2k3: bool) {
        let max = if is2k3 { 99 } else { 50 };
        let base = if is2k3 { 300 } else { 30 };
        if self.final_level == -1 {
            self.final_level = max;
        }
        if self.exp_base == -1 {
            self.exp_base = base;
        }
        if self.exp_inflation == -1 {
            self.exp_inflation = base;
        }
        self.parameters.setup(max);
    }
}
impl Map {
    pub fn load(data: &[u8]) -> Result<Self> {
        read_struct(&mut header(data, "LcfMapUnit")?)
    }
    pub fn save(&self, is2k3: bool) -> Vec<u8> {
        with_header("LcfMapUnit", is2k3, |w| write_struct(self, w))
    }
}
impl TreeMap {
    pub fn load(data: &[u8]) -> Result<Self> {
        TreeMap::read(&mut header(data, "LcfMapTree")?)
    }
    pub fn save(&self, is2k3: bool) -> Vec<u8> {
        with_header("LcfMapTree", is2k3, |w| self.write(w))
    }
}
impl Save {
    pub fn load(data: &[u8]) -> Result<Self> {
        read_struct(&mut header(data, "LcfSaveData")?)
    }
    pub fn save(&self, is2k3: bool) -> Vec<u8> {
        with_header("LcfSaveData", is2k3, |w| write_struct(self, w))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ber_round_trips_signed_values() {
        for v in [0, 1, 127, 128, 16383, 16384, 0x7fff_ffff, -1, -128, i32::MIN] {
            let mut w = Writer::new(false);
            w.ber(v);
            assert_eq!(Reader::new(&w.out).ber().unwrap(), v);
        }
        let mut w = Writer::new(false);
        w.ber(128);
        assert_eq!(w.out, [0x81, 0x00]);
    }
    #[test]
    fn database_map_tree_and_save_round_trip() {
        let mut db = Database::default();
        db.system.ldb_id = 2003;
        let mut actor = Actor { id: 1, name: "Alex".into(), final_level: 99, exp_base: 300, exp_inflation: 300, ..Default::default() };
        actor.parameters.setup(99);
        db.actors.push(actor);
        db.commonevents.push(CommonEvent {
            id: 1,
            name: "boot".into(),
            event_commands: vec![EventCommand { code: 10110, indent: 0, string: "hello".into(), parameters: vec![] }],
            ..Default::default()
        });
        let bytes = db.save();
        let back = Database::load(&bytes).unwrap();
        assert_eq!(back, db);
        assert_eq!(back.save(), bytes);

        let mut tree = TreeMap::default();
        tree.maps.push(MapInfo { id: 1, name: "Field".into(), parent_map: 0, ..Default::default() });
        tree.tree_order = vec![0, 1];
        tree.start.party_map_id = 1;
        let b = tree.save(false);
        assert_eq!(TreeMap::load(&b).unwrap(), tree);

        let mut map = Map { width: 2, height: 2, lower_layer: vec![0; 4], upper_layer: vec![10000; 4], ..Default::default() };
        map.events.push(Event { id: 1, x: 1, y: 1, pages: vec![EventPage { id: 1, move_route: MoveRoute { move_commands: vec![MoveCommand { command_id: enums::move_command_code::CHANGE_GRAPHIC, parameter_string: "Hero".into(), parameter_a: 2, ..Default::default() }], ..Default::default() }, ..Default::default() }], ..Default::default() });
        let b = map.save(false);
        assert_eq!(Map::load(&b).unwrap(), map);

        let mut save = Save::default();
        save.system.switches = vec![true, false, true];
        save.system.variables = vec![1, -5, 70000];
        save.pictures.push(SavePicture { id: 1, name: "pic".into(), flags: 0x5, ..Default::default() });
        let b = save.save(true);
        assert_eq!(Save::load(&b).unwrap(), save);
    }
}
