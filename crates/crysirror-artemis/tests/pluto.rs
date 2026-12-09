//! `pluto` value serialization: the recovered wire tags, byte-exact round trips
//! and the shipped save files as the oracle.
//!
//! The format rules live in `src/pluto.rs` (persist VA 0x641110, unpersist VA
//! 0x642ac0, module table VA 0x89411c). Real game data never enters the
//! repository: [`artemis_pluto_reads_real_savedata`] copies the two shipped
//! files into a temporary directory, proves the game directory unchanged and
//! round-trips the Pluto payloads it finds.

use anyhow::{Context, Result, bail, ensure};
use crysirror_artemis::bindings::{Bindings, ScriptSource};
use crysirror_artemis::pluto::{self, WireValue};
use crysirror_lua::{Dialect, Lua, Value};
use std::io::Read;
use std::sync::Arc;

// ---- Lua harness ------------------------------------------------------------

/// A pack stand-in for the bindings: the tests never read a pack entry.
struct Empty;

impl ScriptSource for Empty {
    fn read_script(&self, name: &str) -> Result<Vec<u8>> {
        bail!("the pluto fixtures read no pack entry (`{name}`)")
    }
    fn script_names(&self) -> Vec<String> {
        Vec::new()
    }
}

fn fresh_lua() -> (Lua, Bindings) {
    let mut lua = Lua::with_dialect(Dialect::Lua51);
    let mut bindings = Bindings::with_surface(Arc::new(Empty), Vec::new());
    pluto::install(&mut lua).expect("the pluto module installs");
    bindings.advance(Default::default(), 0, 0);
    (lua, bindings)
}

/// Runs one chunk with the pluto module installed and returns its results.
fn run(lua: &mut Lua, bindings: &mut Bindings, source: &str) -> Result<Vec<Value>> {
    let function = lua.compile(source.as_bytes(), "pluto-test")?;
    lua.call(&function, Vec::new(), bindings)
}

// ---- wire fixtures ----------------------------------------------------------

fn word(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn new_object(out: &mut Vec<u8>, index: u32, kind: u32) {
    word(out, 1);
    word(out, index);
    word(out, kind);
}

fn pluto_nil(out: &mut Vec<u8>) {
    word(out, 0);
    word(out, 0);
}

fn pluto_int(out: &mut Vec<u8>, value: u32) {
    word(out, 0);
    word(out, value);
}

fn pluto_string(out: &mut Vec<u8>, index: u32, bytes: &[u8]) {
    new_object(out, index, 4);
    word(out, bytes.len() as u32);
    out.extend_from_slice(bytes);
}

fn pluto_table_head(out: &mut Vec<u8>, index: u32) {
    new_object(out, index, 5);
    word(out, 0); // the body marker 0x63fc10 writes: a definition follows
}

/// `{a = 1, b = true, c = 2.5, d = "xy", e = {}}` in the recovered grammar.
///
/// Indices are allotted in serialization order: the root is #1, every later
/// object takes the next number as it is reached (key before value, metatable
/// before pairs). This literal is the shape the disassembly writes.
fn fixture_a() -> Vec<u8> {
    let mut out = Vec::new();
    pluto_table_head(&mut out, 1);
    pluto_nil(&mut out); // metatable

    pluto_string(&mut out, 2, b"a");
    pluto_int(&mut out, 1);

    pluto_string(&mut out, 3, b"b");
    new_object(&mut out, 4, 1);
    word(&mut out, 1);

    pluto_string(&mut out, 5, b"c");
    new_object(&mut out, 6, 3);
    out.extend_from_slice(&2.5f64.to_le_bytes());

    pluto_string(&mut out, 7, b"d");
    pluto_string(&mut out, 8, b"xy");

    pluto_string(&mut out, 9, b"e");
    pluto_table_head(&mut out, 10);
    pluto_nil(&mut out); // metatable of the empty table
    pluto_nil(&mut out); // its pair terminator

    pluto_nil(&mut out); // the root's pair terminator
    out
}

fn fixture_a_value() -> WireValue {
    let string = |text: &[u8]| WireValue::Str(text.to_vec());
    WireValue::Table {
        meta: Box::new(WireValue::Nil),
        pairs: vec![
            (string(b"a"), WireValue::Int(1)),
            (string(b"b"), WireValue::Bool(true)),
            (string(b"c"), WireValue::Num(2.5)),
            (string(b"d"), string(b"xy")),
            (
                string(b"e"),
                WireValue::Table {
                    meta: Box::new(WireValue::Nil),
                    pairs: Vec::new(),
                },
            ),
        ],
    }
}

// ---- tests ------------------------------------------------------------------

/// Every recovered tag round-trips byte for byte, and the unrecovered ones fail
/// by name instead of being guessed.
#[test]
fn artemis_pluto_roundtrip_covers_recovered_tags() {
    // The hand-assembled stream decodes to the value, and re-encoding it
    // reproduces the bytes exactly.
    let bytes = fixture_a();
    let value = pluto::decode(&bytes).expect("the fixture decodes");
    assert_eq!(value, fixture_a_value(), "decoded value shape");
    assert_eq!(
        pluto::encode(&value).unwrap(),
        bytes,
        "encode(decode(bytes))"
    );

    // The Lua bridge runs the same stream through `pluto.unpersist` and
    // `pluto.persist` on the shared VM: the decoded table answers the fields
    // and re-persists to the identical bytes. (A Lua literal is checked in the
    // other direction below; Lua 5.1 literals are numbers, so the wire tags a
    // literal fixture produces are the VM's, not the hand fixture's.)
    let (mut lua, mut bindings) = fresh_lua();
    let escape: String = bytes.iter().map(|byte| format!("\\{byte:03}")).collect();
    let source = format!(
        "local v = pluto.unpersist({{}}, \"{escape}\")\n\
         assert(v.a == 1 and v.b == true and v.c == 2.5 and v.d == \"xy\", \"rebuilt values\")\n\
         assert(type(v.e) == \"table\" and next(v.e) == nil, \"rebuilt empty table\")\n\
         return pluto.persist({{}}, v)"
    );
    let results = run(&mut lua, &mut bindings, &source).expect("unpersist/re-persist runs");
    let Some(Value::Str(again)) = results.first().cloned() else {
        panic!("re-persist returns a string");
    };
    assert_eq!(&again[..], bytes.as_slice(), "Lua round trip bytes");

    // The other direction: a literal table persists and reads back.
    let source = "local s = pluto.persist({}, {a = 1, b = true, c = 2.5, d = \"xy\", e = {}})\n\
                  local v = pluto.unpersist({}, s)\n\
                  assert(v.a == 1 and v.b == true and v.c == 2.5 and v.d == \"xy\", \"literal round trip\")\n\
                  assert(type(v.e) == \"table\" and next(v.e) == nil, \"literal empty table\")\n\
                  return s";
    let results = run(&mut lua, &mut bindings, source).expect("the literal round trip runs");
    let Some(Value::Str(stream)) = results.first().cloned() else {
        panic!("the literal round trip returns a string");
    };
    let decoded = pluto::decode(&stream).expect("the literal stream decodes");
    assert_eq!(decoded.type_name(), "table");

    // Metatable: persisted before the pairs (0x63ffad-0x64001a reads a value
    // and 0x64145b-0x6414c3 installs it as the metatable).
    let mut with_meta = Vec::new();
    pluto_table_head(&mut with_meta, 1);
    pluto_table_head(&mut with_meta, 2); // the metatable is object #2
    pluto_nil(&mut with_meta);
    pluto_string(&mut with_meta, 3, b"mark");
    new_object(&mut with_meta, 4, 1);
    word(&mut with_meta, 1);
    pluto_nil(&mut with_meta); // metatable's pair terminator
    pluto_string(&mut with_meta, 5, b"x");
    pluto_int(&mut with_meta, 6);
    pluto_nil(&mut with_meta); // root pair terminator
    let value = pluto::decode(&with_meta).expect("a metatable decodes");
    assert_eq!(pluto::encode(&value).unwrap(), with_meta, "metatable bytes");

    // Integer zero: the native writer writes `0, 0`, which the native reader
    // also takes as nil. The format cannot carry integer zero and the bridge
    // keeps the native conversion.
    let zero = pluto::decode(&[0u8; 8]).expect("nil decodes");
    assert_eq!(zero, WireValue::Nil);
    assert_eq!(pluto::encode(&WireValue::Int(0)).unwrap(), vec![0u8; 8]);

    // Unrecovered: a non-zero table marker is the duplicate/reference form.
    let mut reference = Vec::new();
    pluto_table_head(&mut reference, 1);
    reference.truncate(reference.len() - 4);
    word(&mut reference, 7); // marker 7: the reference form
    let error = pluto::decode(&reference).expect_err("a reference marker fails");
    assert!(
        format!("{error:#}").contains("duplicate/reference"),
        "the failure names the unrecovered form: {error:#}"
    );

    // Unrecovered: an out-of-order object index is a back reference.
    let mut back = Vec::new();
    pluto_table_head(&mut back, 1);
    pluto_nil(&mut back);
    pluto_string(&mut back, 5, b"k");
    pluto_nil(&mut back);
    let error = pluto::decode(&back).expect_err("a back reference fails");
    assert!(
        format!("{error:#}").contains("out of order"),
        "the failure names the index form: {error:#}"
    );

    // Unrecovered: an unknown kind fails with the type number.
    let mut unknown = Vec::new();
    new_object(&mut unknown, 1, 9);
    word(&mut unknown, 0);
    let error = pluto::decode(&unknown).expect_err("an unknown kind fails");
    assert!(
        format!("{error:#}").contains("has type 9"),
        "the failure names the type: {error:#}"
    );

    // Unrecovered: functions fail by Lua type name through the bridge.
    let (mut lua, mut bindings) = fresh_lua();
    let error = run(
        &mut lua,
        &mut bindings,
        "return pluto.persist({}, {f = print})",
    )
    .expect_err("a function fails");
    assert!(
        format!("{error:#}").contains("function"),
        "the failure names the function type: {error:#}"
    );

    // Truncated input is a named failure, never a short result.
    let error = pluto::decode(&bytes[..bytes.len() - 3]).expect_err("a truncated stream fails");
    assert!(
        format!("{error:#}").contains("pluto:"),
        "the failure is named: {error:#}"
    );
}

/// Normalizes the table-key rule of the shared VM: an integral float key is
/// the integer key (Lua 5.1 `t[1.0]` is `t[1]`). The native serializer keeps
/// the two kinds apart on the wire, so a bridge comparison applies this first.
fn normalize(value: &WireValue) -> WireValue {
    match value {
        WireValue::Table { meta, pairs } => {
            let key = |key: &WireValue| match key {
                WireValue::Num(number)
                    if number.fract() == 0.
                        && *number >= -9_223_372_036_854_775_808.
                        && *number < 9_223_372_036_854_775_808. =>
                {
                    normalize(&WireValue::Int(*number as i64))
                }
                other => normalize(other),
            };
            WireValue::Table {
                meta: Box::new(normalize(meta)),
                pairs: pairs
                    .iter()
                    .map(|(key_value, item)| (key(key_value), normalize(item)))
                    .collect(),
            }
        }
        WireValue::Str(bytes) => WireValue::Str(bytes.clone()),
        other => other.clone(),
    }
}

// ---- shipped save files -----------------------------------------------------

/// The `BOWG`/`BOWX` container: 4-byte tag, format version 1003, the inflated
/// length, then one zlib stream.
struct SaveFile {
    tag: [u8; 4],
    version: u32,
    payload: Vec<u8>,
}

fn inflate_save(bytes: &[u8], name: &str) -> Result<SaveFile> {
    ensure!(
        bytes.len() > 12,
        "{name}: shorter than the 12-byte container header"
    );
    let tag: [u8; 4] = bytes[..4].try_into().expect("4 bytes");
    ensure!(
        tag.iter().all(u8::is_ascii_graphic),
        "{name}: container tag {tag:02x?} is not text"
    );
    let version = u32::from_le_bytes(bytes[4..8].try_into().expect("4 bytes"));
    ensure!(
        version == 1003,
        "{name}: container version {version} is not 1003"
    );
    let raw = u32::from_le_bytes(bytes[8..12].try_into().expect("4 bytes"));
    let mut payload = Vec::new();
    flate2::read::ZlibDecoder::new(&bytes[12..])
        .read_to_end(&mut payload)
        .with_context(|| format!("{name}: zlib stream"))?;
    ensure!(
        payload.len() == raw as usize,
        "{name}: inflated {} bytes, the header says {raw}",
        payload.len()
    );
    Ok(SaveFile {
        tag,
        version,
        payload,
    })
}

/// One `[u32 name length][name][u32 length][Pluto value]` record.
struct Record {
    name: String,
    at: usize,
    bytes: Vec<u8>,
}

/// Locates the self-consistent Pluto records of a var file.
///
/// The record shape is the one the shipped files use (`g.config`, `g.system`,
/// `g.script`): a name with its length, then a length that is exactly one
/// value in the recovered grammar. The surrounding header and footer are not
/// part of the value stream and are not guessed at; they are reported by the
/// caller. A payload with no such record (the `s.*` string store of
/// `system.dat`) yields an empty list.
fn pluto_records(payload: &[u8]) -> Vec<Record> {
    let mut records = Vec::new();
    let mut at = 0usize;
    while at + 8 <= payload.len() {
        let name_len =
            u32::from_le_bytes(payload[at..at + 4].try_into().expect("4 bytes")) as usize;
        if !(1..=64).contains(&name_len) || at + 4 + name_len + 4 > payload.len() {
            at += 1;
            continue;
        }
        let name_bytes = &payload[at + 4..at + 4 + name_len];
        if !name_bytes.iter().all(u8::is_ascii_graphic) {
            at += 1;
            continue;
        }
        let len_at = at + 4 + name_len;
        let length =
            u32::from_le_bytes(payload[len_at..len_at + 4].try_into().expect("4 bytes")) as usize;
        let start = len_at + 4;
        if length == 0 || start + length > payload.len() {
            at += 1;
            continue;
        }
        let candidate = &payload[start..start + length];
        if pluto::decode(candidate).is_ok() {
            records.push(Record {
                name: String::from_utf8_lossy(name_bytes).into_owned(),
                at,
                bytes: candidate.to_vec(),
            });
            at = start + length;
        } else {
            at += 1;
        }
    }
    records
}

fn snapshot(root: &std::path::Path) -> Vec<(String, u64, std::time::SystemTime)> {
    let mut out = Vec::new();
    for name in ["saveg.dat", "system.dat"] {
        let path = root.join("savedata").join(name);
        let metadata =
            std::fs::metadata(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
        out.push((
            name.to_string(),
            metadata.len(),
            metadata.modified().expect("mtime"),
        ));
    }
    out
}

/// Gated oracle: the shipped `savedata/{saveg,system}.dat` Pluto payloads
/// unpersist and re-persist byte for byte.
#[test]
fn artemis_pluto_reads_real_savedata() {
    let Ok(root) = std::env::var("ARTEMIS_CENSUS_GAME") else {
        eprintln!("artemis_pluto_reads_real_savedata: ARTEMIS_CENSUS_GAME is unset");
        return;
    };
    let root = std::path::PathBuf::from(root);
    let savedata = root.join("savedata");
    let stamp = std::time::SystemTime::now();
    let before = snapshot(&root);

    // Work on copies: the originals stay read-only, and `cmp` against the
    // originals after the run proves nothing was rewritten.
    let dir = tempfile::tempdir().expect("temporary directory");
    let mut total = 0usize;
    let mut per_file = Vec::new();
    for name in ["saveg.dat", "system.dat"] {
        let original = savedata.join(name);
        let bytes = std::fs::read(&original)
            .unwrap_or_else(|error| panic!("{}: {error}", original.display()));
        let copy = dir.path().join(name);
        std::fs::write(&copy, &bytes).expect("copy the sample");
        let copied = std::fs::read(&copy).expect("read the copy");
        assert_eq!(copied, bytes, "{name}: the copy matches the original");

        let save = inflate_save(&copied, name).expect("the container parses");
        let records = pluto_records(&save.payload);
        let mut lua = Lua::with_dialect(Dialect::Lua51);
        let mut file_total = 0usize;
        for record in &records {
            let value = pluto::decode(&record.bytes)
                .unwrap_or_else(|error| panic!("{name}: `{}`: {error:#}", record.name));
            let again = pluto::encode(&value)
                .unwrap_or_else(|error| panic!("{name}: `{}`: {error:#}", record.name));
            assert_eq!(
                again, record.bytes,
                "{name}: `{}` at byte {} does not round-trip byte for byte",
                record.name, record.at
            );
            // And through the Lua bridge: decode into a shared-VM table and
            // re-persist it, the path the game takes (`pluto.unpersist` →
            // mutate → `pluto.persist`). The VM's table keys normalize an
            // integral float key to the integer key (Lua 5.1 `t[1.0]` is
            // `t[1]`), while the native serializer distinguishes kind 2 and
            // kind 3 keys, so the bridge is compared after that documented
            // normalization: semantically exact, byte exact only while the
            // stream carries no integral float key (g.config here does; the
            // wire-level check above is the byte oracle for every record).
            let rebuilt = pluto::from_wire(&mut lua, &value)
                .unwrap_or_else(|error| panic!("{name}: `{}`: {error:#}", record.name));
            let wire = pluto::to_wire(&lua, &rebuilt)
                .unwrap_or_else(|error| panic!("{name}: `{}`: {error:#}", record.name));
            let bridged = pluto::encode(&wire)
                .unwrap_or_else(|error| panic!("{name}: `{}`: {error:#}", record.name));
            let decoded = pluto::decode(&bridged)
                .unwrap_or_else(|error| panic!("{name}: `{}`: {error:#}", record.name));
            assert_eq!(
                normalize(&decoded),
                normalize(&value),
                "{name}: `{}` at byte {} is not semantically equal through the Lua bridge",
                record.name,
                record.at
            );
            file_total += record.bytes.len();
        }
        total += file_total;
        per_file.push(format!(
            "{name}:{}:{file_total}",
            records
                .iter()
                .map(|record| record.name.as_str())
                .collect::<Vec<_>>()
                .join(",")
        ));
        // The bytes on disk are unchanged after the round trip.
        let after = std::fs::read(&original).expect("re-read the original");
        assert_eq!(after, bytes, "{name}: the original changed");
        println!(
            "pluto_sample_detail=tag={} version={} records={} pluto_bytes={file_total}",
            String::from_utf8_lossy(&save.tag),
            save.version,
            records.len()
        );
    }
    println!("pluto_sample_bytes={total} files={}", per_file.join(";"));

    assert!(
        total > 0,
        "no Pluto payload was found in the shipped samples"
    );

    let after = snapshot(&root);
    assert_eq!(before, after, "the probe changed the savedata directory");
    for (name, _, modified) in &after {
        assert!(
            *modified <= stamp,
            "{name} was written during the probe ({modified:?} > {stamp:?})"
        );
    }
}
