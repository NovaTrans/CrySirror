//! Script-host tests. Fixtures are hand-written JavaScript; the retail store is
//! only read through `SRPG_CENSUS_GAME` and never copied here.

use std::fs;
use std::io::Cursor;
use std::path::PathBuf;

use anyhow::Result;
use boa_engine::JsValue;
use crysirror_core::path::VfsPath;
use crysirror_core::service::{FileSystem, HostServices};
use crysirror_core::state::{ClientId, Command};
use crysirror_srpgstudio::archive::sdts::{
    Record, RecordState, Store, read_header, read_store_run,
};
use crysirror_srpgstudio::census::GAME_DIR_ENV;
use crysirror_srpgstudio::script_js::{
    Js, LoadReport, RootDispatch, SRPG_STUDIO_JS, engine_hooks, inventory,
};

/// FNV-1a over the directory text's UTF-8 bytes: retail names stay out of the
/// repository while the pins keep the exact content.
fn text_digest(text: &str) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in text.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

fn utf16z(text: &str) -> Vec<u8> {
    let mut bytes: Vec<u8> = text
        .encode_utf16()
        .flat_map(|unit| unit.to_le_bytes())
        .collect();
    // Every script record carries one terminator unit inside its declared length.
    bytes.extend_from_slice(&[0, 0]);
    bytes
}

fn script_store(records: &[(&str, Vec<u8>)]) -> (Cursor<Vec<u8>>, Store) {
    let mut bytes = Vec::new();
    let mut list = Vec::new();
    for (name, data) in records {
        let offset = bytes.len() as u64;
        bytes.extend_from_slice(data);
        list.push(Record {
            name: (*name).to_string(),
            offset,
            len: data.len() as u32,
            state: RecordState::Plain,
        });
    }
    let store = Store {
        offset: 0,
        end: bytes.len() as u64,
        records: list,
    };
    (Cursor::new(bytes), store)
}

fn js() -> Js {
    Js::new(&SRPG_STUDIO_JS).expect("script host")
}

/// The host answers `root.*`; `clock` is the value the fixtures read back.
struct TestHost {
    clock: u64,
}

impl FileSystem for TestHost {
    fn read(&mut self, _client: ClientId, _path: &VfsPath) -> crysirror_core::Result<Vec<u8>> {
        Ok(b"external".to_vec())
    }
    fn write_atomic(
        &mut self,
        _client: ClientId,
        _path: &VfsPath,
        _data: &[u8],
    ) -> crysirror_core::Result<()> {
        Ok(())
    }
}

impl HostServices for TestHost {
    fn submit(&mut self, _client: ClientId, _commands: &[Command]) -> crysirror_core::Result<()> {
        Ok(())
    }
    fn now_ms(&self) -> u64 {
        self.clock
    }
}

/// Answers every member with the host clock, so the value proves the call
/// reached the host service boundary.
struct ClockDispatch {
    calls: usize,
}

impl RootDispatch for ClockDispatch {
    fn call_root(
        &mut self,
        host: &mut dyn HostServices,
        _member: &str,
        _args: &[JsValue],
    ) -> Result<JsValue> {
        self.calls += 1;
        Ok(JsValue::from(host.now_ms() as f64))
    }
}

#[test]
fn srpg_js_loads_all_script_units_in_definition_order() -> Result<()> {
    let (mut reader, store) = script_store(&[
        (
            "base\\first.js",
            utf16z(
                "var order = [];\n\
                 order.push('first');\n\
                 var prelude = [typeof sys_executeCode, typeof sys_isCondition, typeof sys_getObjectFromString, typeof sys_inputArray, typeof defineObject];\n\
                 var base = { inherited: 7, tag: 'base' };\n\
                 var derived = defineObject(base, { tag: 'derived', extra: 1 });\n",
            ),
        ),
        (
            "base\\second.js",
            utf16z("order.push('second'); defineObject = function (first) { return first; };"),
        ),
        (
            "base\\third.js",
            utf16z(
                "order.push('third'); var replaced = defineObject({ tag: 'kept' }, { tag: 'ignored' });",
            ),
        ),
        ("CursorEx\\sample.png", b"\x89PNG\r\n\x1a\n".to_vec()),
    ]);
    let mut js = js();
    let report: LoadReport = js.load_store(&store, &mut reader)?;

    assert_eq!(report.units, 3, "only `.js` records are units");
    assert_eq!(report.evaluated, 3);
    assert_eq!(report.failed, Vec::new());
    let order = js.eval_code("order.join(',')")?;
    assert_eq!(js.text(&order)?, "first,second,third");
    let prelude = js.eval_code("prelude.every(function (kind) { return kind === 'function'; })")?;
    assert!(
        prelude.to_boolean(),
        "sys_* and defineObject exist before the first unit"
    );
    let inherited = js.eval_code("derived.inherited")?;
    assert_eq!(
        inherited.as_number(),
        Some(7.0),
        "defineObject derives through the prototype"
    );
    let replaced = js.eval_code("replaced.tag")?;
    assert_eq!(
        js.text(&replaced)?,
        "kept",
        "a later unit's defineObject is the current global"
    );
    Ok(())
}

#[test]
fn srpg_js_root_minimal_set_answers_through_host_services() -> Result<()> {
    let (mut reader, store) = script_store(&[(
        "base\\base-top.js",
        utf16z(
            "var width = root.getGameAreaWidth();\n\
             function later() { return root.getMouseX(); }\n",
        ),
    )]);
    let mut js = js();
    js.set_dispatch(Box::new(ClockDispatch { calls: 0 }));
    let mut host = TestHost { clock: 640 };
    let mut scope = js.host(&mut host);
    let report = scope.load_store(&store, &mut reader)?;
    assert_eq!(
        report.root_members,
        vec!["getGameAreaWidth".to_string()],
        "the load-time set is the members reached outside function bodies"
    );
    let width = scope.eval_code("width")?;
    assert_eq!(
        width.as_number(),
        Some(640.0),
        "the answer came from HostServices"
    );
    let error = scope.eval_code("later()").expect_err("runtime member");
    assert!(
        error.to_string().contains("getMouseX"),
        "a runtime member outside the load-time set fails by name: {error}"
    );
    Ok(())
}

#[test]
fn srpg_js_unknown_root_member_fails_visibly() -> Result<()> {
    let mut js = js();
    let error = js
        .eval_code("root.notAThing(1)")
        .expect_err("unknown member");
    assert!(
        error.to_string().contains("notAThing"),
        "the error names the member: {error}"
    );

    js.register_root("getMouseX")?;
    let error = js
        .eval_code("root.getMouseX()")
        .expect_err("registered member without a dispatch");
    assert!(
        error.to_string().contains("getMouseX") && error.to_string().contains("dispatch"),
        "a registered member without a dispatch names both: {error}"
    );

    js.set_dispatch(Box::new(ClockDispatch { calls: 0 }));
    let mut host = TestHost { clock: 1 };
    let mut scope = js.host(&mut host);
    let answered = scope.eval_code("root.getMouseX()")?;
    assert_eq!(answered.as_number(), Some(1.0));
    Ok(())
}

#[test]
fn srpg_js_single_interpreter_only() {
    let root = env!("CARGO_MANIFEST_DIR");
    let manifest = fs::read_to_string(format!("{root}/Cargo.toml")).expect("manifest");
    let engines: Vec<&str> = manifest
        .lines()
        .map(str::trim)
        .filter(|line| line.starts_with("boa_engine"))
        .collect();
    assert_eq!(engines.len(), 1, "one declared JS runtime: {engines:?}");
    let lowered = manifest.to_ascii_lowercase();
    for other in [
        "quickjs",
        "rquickjs",
        "v8",
        "hermes",
        "duktape",
        "deno_core",
        "jscript",
    ] {
        assert!(
            !lowered.contains(other),
            "the manifest must not carry a second interpreter ({other})"
        );
    }

    let mut owners = Vec::new();
    for entry in fs::read_dir(format!("{root}/src")).expect("src") {
        let path = entry.expect("entry").path();
        if path.extension().is_none_or(|kind| kind != "rs") {
            continue;
        }
        let source = fs::read_to_string(&path).expect("source");
        // The invariant is one interpreter *instance per session*: only the
        // script host builds a `Context`. `draw.rs` builds native objects
        // inside the context it is handed, so it names the crate without
        // constructing a second interpreter.
        if source.contains("Context::default") {
            owners.push(
                path.file_name()
                    .expect("name")
                    .to_string_lossy()
                    .to_string(),
            );
        }
    }
    assert_eq!(
        owners,
        vec!["script_js.rs".to_string()],
        "the context is built in exactly one module"
    );
}

#[test]
fn srpg_js_reboot_reaches_same_global_state() -> Result<()> {
    let records = [(
        "base\\state.js",
        utf16z(
            "var state = { turns: 0, names: [] };\n\
             function advance() { state.turns += 1; state.names.push('turn' + state.turns); return state.turns; }\n\
             advance(); advance();\n",
        ),
    )];
    let mut states = Vec::new();
    for _ in 0..2 {
        let (mut reader, store) = script_store(&records);
        let mut js = js();
        let report = js.load_store(&store, &mut reader)?;
        assert_eq!(report.evaluated, 1);
        let turns = js.eval_code("advance()")?;
        let names = js.eval_code("state.names.join('/')")?;
        states.push((turns.as_number(), js.text(&names)?));
    }
    assert_eq!(
        states[0], states[1],
        "a reboot reaches the same global state"
    );
    assert_eq!(states[0].0, Some(3.0));
    Ok(())
}

/// The retail store, read only, when `SRPG_CENSUS_GAME` names the copy.
#[test]
fn srpg_js_loads_retail_store_when_gated() -> Result<()> {
    let Some(dir) = std::env::var_os(GAME_DIR_ENV) else {
        eprintln!("srpg_js_loads_retail_store_when_gated: {GAME_DIR_ENV} is not set, skipping");
        return Ok(());
    };
    let dir = PathBuf::from(dir);
    let mut file = fs::File::open(dir.join("data.dts"))?;
    let header = read_header(&mut file)?;
    let run_start = *header.groups.last().expect("group table");
    let stores = read_store_run(&mut file, run_start, header.payload_end)?;
    let scripts = stores
        .iter()
        .find(|store| {
            store
                .records
                .iter()
                .any(|record| record.name.to_ascii_lowercase().ends_with(".js"))
        })
        .expect("script store");

    let counts = inventory(scripts, &mut file)?;
    assert_eq!(counts.units, 255);
    assert_eq!(counts.root_members_literal, 101);
    assert_eq!(counts.root_members_code, 98);
    assert_eq!(counts.root_members_load, 0);
    assert_eq!(counts.hooks_in_store, 26);

    let engine = fs::read(dir.join("game.exe"))?;
    assert_eq!(engine_hooks(&engine).len(), 27);

    let mut js = js();
    let report = js.load_store(scripts, &mut file)?;
    assert_eq!(report.units, 255);
    // Unit 219's declaration carries an ideographic comma no JavaScript
    // grammar accepts (the file name is pinned by digest). This copy's
    // `game.ini` carries `ScriptErrorTerminate=0`, so the engine logs the
    // error and keeps the rest of the store; 36 later units still evaluated.
    assert_eq!(report.evaluated, 254, "{:?}", report.failed);
    assert_eq!(report.failed.len(), 1, "{:?}", report.failed);
    let (unit, error) = &report.failed[0];
    assert_eq!(
        text_digest(unit),
        0xf0a6_8eb2_574f_c58f,
        "unit 219's script name matches the measured text"
    );
    assert!(
        error.contains('、') && error.contains("673"),
        "the error locates the invalid character: {error}"
    );
    assert_eq!(report.root_members, Vec::<String>::new());
    Ok(())
}

