//! Pluto value serialization, reimplemented from the stub's wire format.
//!
//! `pluto` is not a pack member and cannot be loaded as a C module: it is a C
//! library compiled into `launcher.exe` and registered from the static module
//! table at VA `0x89411c` (`"pluto"` string VA `0x802094`, module reference VA
//! `0x5bc3fc`). The two entries are `persist` (VA `0x641110`) and `unpersist`
//! (VA `0x642ac0`); `system/adv/fileio.lua:250-272` calls them as
//! `pluto.persist({}, tbl)` and `pluto.unpersist({}, p)`, i.e. the library is a
//! value-to-bytes serializer. The shared VM is pure Rust, so this module
//! carries a reimplementation of the recovered *format* only. No C source is
//! vendored and no source-level Pluto implementation is translated; every rule
//! below comes from the disassembly and from the shipped save files.
//!
//! # Wire format (little endian, byte packed)
//!
//! `persist` writes one value per `0x640820` call; a table's body is written by
//! `0x63ff60` and read back by `0x641310`, a string by the type-4 case of
//! `0x6423d0` (read) and `0x640b87` (write), a number by `0x642581`/`0x640b1c`
//! and an integer by the nil/primitive path of `0x6429ca`/`0x640dd0`.
//!
//! ```text
//! value  := u32 0, u32 n                     -- n = 0: nil, else a 32-bit integer
//!         | u32 1, u32 index, u32 kind, kind body
//! kind 1 := u32 0 | 1                        -- boolean
//! kind 2 := u32                              -- integer carried as an object
//! kind 3 := f64                             -- number
//! kind 4 := u32 len, len bytes              -- string
//! kind 5 := u32 0, meta:value, (key:value, value:value)*, nil
//! ```
//!
//! `index` is a per-stream counter in serialization order, starting at 1 and
//! allotted to every object (boolean, number, string, table) when it is first
//! written; `0x640950-0x640981` bumps and writes it, `0x641250` records the
//! reverse mapping when reading. The first table word is the body marker that
//! `0x63fc10` writes: `0` means "definition follows", a non-zero marker is the
//! duplicate/reference form. A table's metatable is persisted as a value before
//! its pairs (`0x63ffad-0x64001a`), and the pair list ends with a nil value,
//! which is what the reader loop `0x641490-0x6414c3` stops on.
//!
//! Not recovered, and therefore a named failure instead of a guessed encoding:
//! the reference/duplicate form (a non-zero table marker, an out-of-order or
//! repeated object index), functions (the native `Attempt to persist a C
//! function` / `__persist` paths at `0x63fc10`), userdata and threads (`Can't
//! persist currently running thread`, string VA `0x80206c`). None of these
//! occur in the shipped `savedata/` samples; see `SATD-artemis-pluto`.
//!
//! Integer 0 is written the way the native writer writes it, `u32 0, u32 0`,
//! which the reader also takes as nil: the format cannot carry integer zero.

use anyhow::{Result, bail, ensure};
use crysirror_lua::{Lua, TableRef, Value};
use std::collections::BTreeSet;

/// Host-function id of `pluto.persist`.
///
/// The ids sit above the `CLua` method id space (`0..names.len()`) so the
/// registered method surface reported by [`crate::bindings::Bindings`] does not
/// change.
pub const HOST_PERSIST: u32 = u32::MAX - 1;
/// Host-function id of `pluto.unpersist`.
pub const HOST_UNPERSIST: u32 = u32::MAX - 2;

/// Nesting guard shared by the reader and the writer.
const MAX_DEPTH: usize = 64;

/// The table body marker of a definition: `0x63fc10` writes zero before the
/// metatable and returns `0`.
const TABLE_DEFINITION: u32 = 0;

/// Tag values as the reader dispatches them (`0x642a28`, `0x642a58`).
const KIND_BOOLEAN: u32 = 1;
const KIND_INTEGER: u32 = 2;
const KIND_NUMBER: u32 = 3;
const KIND_STRING: u32 = 4;
const KIND_TABLE: u32 = 5;

const NEW_OBJECT: u32 = 1;

/// One persisted value, order preserving.
///
/// Unlike a Lua table this keeps the serialized pair order, so a decode/encode
/// round trip reproduces the input byte for byte.
#[derive(Clone, Debug, PartialEq)]
pub enum WireValue {
    Nil,
    Int(i64),
    Bool(bool),
    Num(f64),
    Str(Vec<u8>),
    Table {
        /// The metatable, persisted before the pairs; `Nil` in every sample.
        meta: Box<WireValue>,
        pairs: Vec<(WireValue, WireValue)>,
    },
}

impl WireValue {
    /// The Lua type name, used in failure messages.
    pub fn type_name(&self) -> &'static str {
        match self {
            WireValue::Nil => "nil",
            WireValue::Int(_) => "number",
            WireValue::Bool(_) => "boolean",
            WireValue::Num(_) => "number",
            WireValue::Str(_) => "string",
            WireValue::Table { .. } => "table",
        }
    }
}

// ---- reader ----------------------------------------------------------------

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
    /// Objects seen so far; the next object must carry `objects + 1`.
    objects: u32,
}

impl<'a> Reader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self {
            bytes,
            at: 0,
            objects: 0,
        }
    }

    fn u32(&mut self) -> Result<u32> {
        let end = self
            .at
            .checked_add(4)
            .filter(|end| *end <= self.bytes.len());
        let Some(end) = end else {
            bail!(
                "pluto: the stream ends at byte {} inside a 4-byte field",
                self.at
            );
        };
        let word = u32::from_le_bytes(self.bytes[self.at..end].try_into().expect("4 bytes"));
        self.at = end;
        Ok(word)
    }

    fn f64(&mut self) -> Result<f64> {
        let end = self
            .at
            .checked_add(8)
            .filter(|end| *end <= self.bytes.len());
        let Some(end) = end else {
            bail!(
                "pluto: the stream ends at byte {} inside an 8-byte number",
                self.at
            );
        };
        let number = f64::from_le_bytes(self.bytes[self.at..end].try_into().expect("8 bytes"));
        self.at = end;
        Ok(number)
    }

    fn value(&mut self, depth: usize) -> Result<WireValue> {
        ensure!(
            depth <= MAX_DEPTH,
            "pluto: nesting exceeds {MAX_DEPTH} levels at byte {}",
            self.at
        );
        let start = self.at;
        let head = self.u32()?;
        if head == 0 {
            let payload = self.u32()?;
            return Ok(if payload == 0 {
                WireValue::Nil
            } else {
                WireValue::Int(i64::from(payload as i32))
            });
        }
        ensure!(
            head == NEW_OBJECT,
            "pluto: value tag {head} at byte {start} is neither 0 (nil/integer) nor 1 \
             (new object); the duplicate/reference encoding is not recovered, so this \
             value fails instead of being guessed"
        );
        let index = self.u32()?;
        self.objects += 1;
        ensure!(
            index == self.objects,
            "pluto: object #{index} at byte {start} is out of order (expected #{}); a \
             repeated or back-referenced object is the duplicate/reference form, which \
             is not recovered",
            self.objects
        );
        let kind = self.u32()?;
        match kind {
            KIND_BOOLEAN => Ok(WireValue::Bool(self.u32()? != 0)),
            KIND_INTEGER => Ok(WireValue::Int(i64::from(self.u32()? as i32))),
            KIND_NUMBER => Ok(WireValue::Num(self.f64()?)),
            KIND_STRING => {
                let len = usize::try_from(self.u32()?)
                    .map_err(|_| anyhow::anyhow!("pluto: string length exceeds usize"))?;
                let end = self
                    .at
                    .checked_add(len)
                    .filter(|end| *end <= self.bytes.len());
                let Some(end) = end else {
                    bail!(
                        "pluto: a string of {len} bytes at byte {} runs past the {} byte stream",
                        self.at,
                        self.bytes.len()
                    );
                };
                let bytes = self.bytes[self.at..end].to_vec();
                self.at = end;
                Ok(WireValue::Str(bytes))
            }
            KIND_TABLE => {
                let marker = self.u32()?;
                ensure!(
                    marker == TABLE_DEFINITION,
                    "pluto: table #{index} has body marker {marker}; a non-zero marker is \
                     the duplicate/reference table form, which is not recovered"
                );
                let meta = Box::new(self.value(depth + 1)?);
                let mut pairs = Vec::new();
                loop {
                    let key = self.value(depth + 1)?;
                    if matches!(key, WireValue::Nil) {
                        break;
                    }
                    let value = self.value(depth + 1)?;
                    pairs.push((key, value));
                }
                Ok(WireValue::Table { meta, pairs })
            }
            other => bail!(
                "pluto: object #{index} at byte {start} has type {other}; the recovered \
                 kinds are 1 (boolean), 2 (integer), 3 (number), 4 (string) and 5 (table), \
                 so this type fails instead of being guessed"
            ),
        }
    }
}

/// Decodes one persisted value. Trailing bytes are an error: the caller holds a
/// whole payload, and a partial decode would hide a second value.
pub fn decode(bytes: &[u8]) -> Result<WireValue> {
    let mut reader = Reader::new(bytes);
    let value = reader.value(0)?;
    ensure!(
        reader.at == bytes.len(),
        "pluto: {} trailing bytes after the value (decoded {} of {})",
        bytes.len() - reader.at,
        reader.at,
        bytes.len()
    );
    Ok(value)
}

// ---- writer ----------------------------------------------------------------

struct Writer {
    out: Vec<u8>,
    next: u32,
}

impl Writer {
    fn u32(&mut self, word: u32) {
        self.out.extend_from_slice(&word.to_le_bytes());
    }

    fn new_object(&mut self, kind: u32) -> Result<()> {
        let index = self.next.checked_add(1).ok_or_else(|| {
            anyhow::anyhow!("pluto: more than {} objects in one stream", u32::MAX)
        })?;
        self.u32(NEW_OBJECT);
        self.u32(index);
        self.u32(kind);
        self.next = index;
        Ok(())
    }

    fn value(&mut self, value: &WireValue, depth: usize) -> Result<()> {
        ensure!(
            depth <= MAX_DEPTH,
            "pluto: nesting exceeds {MAX_DEPTH} levels while writing"
        );
        match value {
            WireValue::Nil => {
                self.u32(0);
                self.u32(0);
            }
            WireValue::Int(number) => {
                ensure!(
                    *number >= i64::from(i32::MIN) && *number <= i64::from(u32::MAX),
                    "pluto: integer {number} does not fit the 32-bit wire field"
                );
                self.u32(0);
                self.u32(*number as u32);
            }
            WireValue::Bool(flag) => {
                self.new_object(KIND_BOOLEAN)?;
                self.u32(u32::from(*flag));
            }
            WireValue::Num(number) => {
                self.new_object(KIND_NUMBER)?;
                self.out.extend_from_slice(&number.to_le_bytes());
            }
            WireValue::Str(bytes) => {
                self.new_object(KIND_STRING)?;
                let len = u32::try_from(bytes.len()).map_err(|_| {
                    anyhow::anyhow!("pluto: string of {} bytes exceeds u32", bytes.len())
                })?;
                self.u32(len);
                self.out.extend_from_slice(bytes);
            }
            WireValue::Table { meta, pairs } => {
                self.new_object(KIND_TABLE)?;
                self.u32(TABLE_DEFINITION);
                self.value(meta, depth + 1)?;
                for (key, item) in pairs {
                    self.value(key, depth + 1)?;
                    self.value(item, depth + 1)?;
                }
                self.u32(0);
                self.u32(0);
            }
        }
        Ok(())
    }
}

/// Encodes one value. Object indices are allotted in write order, which is the
/// order the native writer uses, so an encode of a decoded stream reproduces it.
pub fn encode(value: &WireValue) -> Result<Vec<u8>> {
    let mut writer = Writer {
        out: Vec::new(),
        next: 0,
    };
    writer.value(value, 0)?;
    Ok(writer.out)
}

// ---- Lua bridge -------------------------------------------------------------

/// Copies a Lua value into the wire model.
///
/// A table that is reached twice is the duplicate/reference form and fails by
/// name; functions, userdata and threads fail with the native diagnostics they
/// hit (`Attempt to persist a C function`, `Type not literally persistable by
/// default`, `Can't persist currently running thread`).
pub fn to_wire(lua: &Lua, value: &Value) -> Result<WireValue> {
    let mut seen = BTreeSet::new();
    WireValue::copy(lua, value, &mut seen, 0)
}

impl WireValue {
    fn copy(
        lua: &Lua,
        value: &Value,
        seen: &mut BTreeSet<TableRef>,
        depth: usize,
    ) -> Result<WireValue> {
        ensure!(
            depth <= MAX_DEPTH,
            "pluto cannot persist a value nested deeper than {MAX_DEPTH} levels"
        );
        Ok(match value {
            Value::Nil => WireValue::Nil,
            Value::Bool(flag) => WireValue::Bool(*flag),
            Value::Int(number) => WireValue::Int(*number),
            Value::Num(number) => WireValue::Num(*number),
            Value::Str(bytes) => WireValue::Str(bytes.to_vec()),
            Value::Table(table) => {
                ensure!(
                    seen.insert(*table),
                    "pluto cannot persist table #{}: it is reached twice, which is the \
                     duplicate/reference form; that encoding is not recovered, so the save \
                     fails instead of writing a value the original reader cannot rebuild \
                     (SATD-artemis-pluto)",
                    table.0
                );
                let (meta, pairs) = {
                    let table = lua.table(*table)?;
                    let meta = table.meta;
                    let pairs: Vec<(Value, Value)> = table
                        .values()
                        .map(|(key, value)| (key, value.clone()))
                        .collect();
                    (meta, pairs)
                };
                let meta = match meta {
                    Some(meta) => {
                        Box::new(WireValue::copy(lua, &Value::Table(meta), seen, depth + 1)?)
                    }
                    None => Box::new(WireValue::Nil),
                };
                let mut copied = Vec::with_capacity(pairs.len());
                for (key, item) in pairs {
                    let key = WireValue::copy(lua, &key, seen, depth + 1)?;
                    let item = WireValue::copy(lua, &item, seen, depth + 1)?;
                    copied.push((key, item));
                }
                WireValue::Table {
                    meta,
                    pairs: copied,
                }
            }
            Value::Function(_) => bail!(
                "pluto cannot persist a function: the native `__persist`/bytecode encoding \
                 (0x63fc10, `Attempt to persist a C function`) is not recovered \
                 (SATD-artemis-pluto)"
            ),
            Value::UserData(_) => bail!(
                "pluto cannot persist a userdata: the native userdata encoding \
                 (`Type not literally persistable by default`) is not recovered \
                 (SATD-artemis-pluto)"
            ),
            Value::Thread(_) => bail!(
                "pluto cannot persist a thread: `Can't persist currently running thread` \
                 (0x80206c); thread serialization is not recovered (SATD-artemis-pluto)"
            ),
        })
    }
}

/// Builds the Lua value a decoded stream describes.
pub fn from_wire(lua: &mut Lua, value: &WireValue) -> Result<Value> {
    WireValue::build(lua, value, 0)
}

impl WireValue {
    fn build(lua: &mut Lua, value: &WireValue, depth: usize) -> Result<Value> {
        ensure!(
            depth <= MAX_DEPTH,
            "pluto cannot rebuild a value nested deeper than {MAX_DEPTH} levels"
        );
        Ok(match value {
            WireValue::Nil => Value::Nil,
            WireValue::Int(number) => Value::Int(*number),
            WireValue::Bool(flag) => Value::Bool(*flag),
            WireValue::Num(number) => Value::Num(*number),
            WireValue::Str(bytes) => Value::bytes(bytes),
            WireValue::Table { meta, pairs } => {
                let table = lua.new_table();
                if !matches!(**meta, WireValue::Nil) {
                    let meta = WireValue::build(lua, meta, depth + 1)?;
                    let Value::Table(meta) = meta else {
                        bail!(
                            "pluto: a table metatable decoded as {}, not a table",
                            meta.type_name()
                        );
                    };
                    lua.table_mut(table)?.meta = Some(meta);
                }
                for (key, item) in pairs {
                    let key = WireValue::build(lua, key, depth + 1)?;
                    let item = WireValue::build(lua, item, depth + 1)?;
                    lua.table_mut(table)?.set(&key, item)?;
                }
                Value::Table(table)
            }
        })
    }
}

// ---- `pluto.*` host functions ----------------------------------------------

/// Installs the `pluto` global: a table with the `persist` and `unpersist`
/// host functions, matching the static registration at VA `0x89411c`.
pub fn install(lua: &mut Lua) -> Result<()> {
    let module = lua.new_table();
    let persist = lua.host_function(HOST_PERSIST);
    let unpersist = lua.host_function(HOST_UNPERSIST);
    lua.set_field(module, "persist", persist)?;
    lua.set_field(module, "unpersist", unpersist)?;
    lua.set_global("pluto", Value::Table(module))?;
    Ok(())
}

/// `pluto.persist(root, value) -> string`.
///
/// The native function checks a table as its first argument and serializes the
/// second (`0x641159-0x6411b3`); the game always passes `{}` as the root.
pub fn persist(lua: &mut Lua, args: &[Value]) -> Result<Vec<Value>> {
    let (Some(root), Some(value)) = (args.first(), args.get(1)) else {
        bail!("pluto.persist expects (root table, value)");
    };
    ensure!(
        matches!(root, Value::Table(_)),
        "pluto.persist: the first argument is the persistence root and must be a table, not {}",
        root.type_name()
    );
    let wire = to_wire(lua, value)?;
    Ok(vec![Value::bytes(&encode(&wire)?)])
}

/// `pluto.unpersist(root, string) -> value`.
pub fn unpersist(lua: &mut Lua, args: &[Value]) -> Result<Vec<Value>> {
    let (Some(root), Some(payload)) = (args.first(), args.get(1)) else {
        bail!("pluto.unpersist expects (root table, string)");
    };
    ensure!(
        matches!(root, Value::Table(_)),
        "pluto.unpersist: the first argument is the persistence root and must be a table, \
         not {}",
        root.type_name()
    );
    let Some(bytes) = payload.as_bytes() else {
        bail!(
            "pluto.unpersist: the payload must be a string, not {}",
            payload.type_name()
        );
    };
    let wire = decode(bytes)?;
    Ok(vec![from_wire(lua, &wire)?])
}
