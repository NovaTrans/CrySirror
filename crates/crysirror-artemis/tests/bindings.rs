//! `bindings.rs` behaviour: the registered `CLua` surface on the shared Lua
//! 5.1, the tag dispatch point and the usage census.
//!
//! Fixtures are hand-written scripts; real game data never enters the
//! repository (the census over the shipped pack is the gated example
//! `artemis_census`, see `docs/validation/artemis.md`).

use anyhow::{anyhow, Result};
use crysirror_artemis::bindings::{Bindings, Census, Route, ScriptSource, CLUA_METHODS, NATIVE_TAGS};
use crysirror_artemis::vm::{Machine, MachineConfig};
use crysirror_lua::{Dialect, Lua};
use std::collections::BTreeMap;
use std::sync::Arc;

/// A pack stand-in: entry path to bytes.
struct Map(BTreeMap<String, Vec<u8>>);

impl Map {
    fn new(entries: &[(&str, &[u8])]) -> Arc<Self> {
        Arc::new(Self(
            entries
                .iter()
                .map(|(name, bytes)| ((*name).to_string(), bytes.to_vec()))
                .collect(),
        ))
    }
}

impl ScriptSource for Map {
    fn read_script(&self, name: &str) -> Result<Vec<u8>> {
        self.0
            .get(name)
            .cloned()
            .ok_or_else(|| anyhow!("no pack entry `{name}`"))
    }
    fn script_names(&self) -> Vec<String> {
        self.0.keys().cloned().collect()
    }
}

fn lua51() -> Lua {
    Lua::with_dialect(Dialect::Lua51)
}

/// One `.asb` container: `ASB\0\0`, item count, then tag records.
fn asb(tags: &[&str]) -> Vec<u8> {
    let mut out = b"ASB\0\0".to_vec();
    out.extend_from_slice(&(tags.len() as i32).to_le_bytes());
    for tag in tags {
        out.extend_from_slice(&0i32.to_le_bytes());
        out.extend_from_slice(&(tag.len() as i32).to_le_bytes());
        out.extend_from_slice(tag.as_bytes());
        out.push(0);
        out.extend_from_slice(&1i32.to_le_bytes()); // line number
        out.extend_from_slice(&0i32.to_le_bytes()); // attribute count
    }
    out
}

fn corpus() -> Arc<Map> {
    Map::new(&[
        (
            "system/init.lua",
            b"tags = {}\n\
              function synthetic_loading(e)\n\
              \te:include(\"system/extra.lua\")\n\
              \te:now()\n\
              \te:tag{\"synthetic_probe\", id=1}\n\
              end\n\
              function tags.synthetic_bg(p)\n  return p\nend\n",
        ),
        ("system/extra.lua", b"extra_loaded = true\n"),
        (
            "script/00.ast",
            b"ast = {\n  {\n    {\"bg\", file=\"synthetic_bg\", id=3},\n    \
              {\"text\", key=\"hello\"},\n    {\"bg\", file=\"other\"},\n  },\n}\n",
        ),
        ("system/ui.asb", &asb(&["bg", "lydel"])),
        ("system/first.iet", b"*top\n[wt]\n[save]\n"),
    ])
}

#[test]
fn test_bindings_registers_clua_used_surface_on_shared_lua() {
    let source = corpus();
    let mut bindings = Bindings::new(source).expect("census over the synthetic corpus");
    // `tag` is used by the script but absent from the 44-name static table, so
    // it is registered because the usage surface contains it; `writeClipboard`
    // is registered because the static table does.
    assert!(bindings.is_known("tag"), "used, off the static table");
    assert!(bindings.is_known("include"), "used and static");
    assert!(bindings.is_known("writeClipboard"), "static only");
    assert!(!bindings.is_known("noSuchMethod"), "unknown stays unknown");

    let mut lua = lua51();
    let chunk = lua
        .compile(
            b"function synthetic_boot(engine)\n\
              \te = engine\n\
              \tlocal at = e:now()\n\
              \te:include(\"system/extra.lua\")\n\
              \te:tag{\"synthetic_probe\", id=7}\n\
              \treturn at\n\
              end\n",
            "synthetic_boot",
        )
        .expect("chunk compiles on the shared Lua 5.1");
    lua.call(&chunk, Vec::new(), &mut bindings)
        .expect("the chunk itself calls no method");
    let boot = lua.global("synthetic_boot");
    let event = bindings.object();
    lua.call(&boot, vec![event], &mut bindings)
        .expect("every method is registered");
    assert_eq!(
        lua.global("e").type_name(),
        "userdata",
        "the event object is the userdata the host dispatches"
    );
    assert_eq!(
        lua.global("extra_loaded").type_name(),
        "boolean",
        "include compiled and ran the pack entry on the shared VM"
    );
    let queued = bindings.queued();
    assert_eq!(queued.len(), 1);
    assert_eq!(queued[0].name, "synthetic_probe");
    assert_eq!(
        queued[0].attrs,
        [("id".to_string(), Some("7".to_string()))],
        "attributes arrive as the native tag fields"
    );
    assert!(
        bindings.diagnostics().is_empty(),
        "no unknown probe in this chunk: {:?}",
        bindings.diagnostics()
    );
}

#[test]
fn test_bindings_census_reports_used_surface() {
    let source = corpus();
    let census = Census::run(source.as_ref()).expect("census");
    assert_eq!(census.scripts, 4, "init.lua, extra.lua, 00.ast and first.iet");
    assert_eq!(census.asb_parsed, 1);
    assert_eq!(census.by_extension.get("ast"), Some(&1));
    assert_eq!(census.by_extension.get("lua"), Some(&2));
    assert_eq!(census.by_extension.get("iet"), Some(&1));
    assert_eq!(
        census.clua_used.iter().map(String::as_str).collect::<Vec<_>>(),
        ["include", "now", "tag"],
        "`e:<name>` with the receiver identifier `e`"
    );
    assert_eq!(
        census.clua_used_off_static_table(),
        ["tag"],
        "only off-table names are reported here"
    );
    assert_eq!(
        census.tags_defined.iter().map(String::as_str).collect::<Vec<_>>(),
        ["synthetic_bg"]
    );
    assert_eq!(
        census.ast_commands.iter().map(|(name, count)| (name.as_str(), *count)).collect::<Vec<_>>(),
        [("bg", 2), ("text", 1)],
        "a `.ast` table whose first element is a string is a command entry"
    );
    assert_eq!(
        census
            .container_tags
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        ["bg", "lydel", "save", "wt"],
        "every `.asb`/`.iet` tag record counts"
    );
    assert_eq!(
        census.native_tags_used(),
        ["lydel", "save"],
        "`lydel` and `save` are native; `bg`/`text`/`wt` are `tags.*` handlers"
    );
    assert_eq!(
        census.lua_tags_used(),
        ["bg", "text", "wt"],
        "`wt` is not in the 146-name catalogue: `tags.wt` is the framework's handler"
    );
    assert!(
        NATIVE_TAGS.contains(&"lydel") && CLUA_METHODS.contains(&"now"),
        "the static tables are the frozen native name tables"
    );
}

#[test]
fn test_bindings_unimplemented_known_clua_method_fails_visibly() {
    let mut bindings = Bindings::new(corpus()).expect("census");
    let mut lua = lua51();
    // `writeClipboard` is in the 44-name table, so the index hands out a real
    // function; the method itself is Open and must say so.
    let chunk = lua
        .compile(
            b"function probe(engine)\n  return engine:writeClipboard(\"x\")\nend\n",
            "probe",
        )
        .expect("compiles");
    lua.call(&chunk, Vec::new(), &mut bindings).expect("definition");
    let probe = lua.global("probe");
    let event = bindings.object();
    let error = lua
        .call(&probe, vec![event], &mut bindings)
        .expect_err("an Open method is not silently a nil or a made-up value");
    let error = format!("{error:#}");
    assert!(error.contains("writeClipboard"), "{error}");
    assert!(error.contains("Open"), "{error}");
}

#[test]
fn test_bindings_unlisted_tag_fails_visibly() {
    let source = corpus();
    let mut bindings = Bindings::new(source.clone()).expect("census");
    // The dispatch point reads the framework's own `tags` table, so the fixture
    // is loaded the way the boot script loads it: as a Lua chunk.
    let mut lua = lua51();
    let init = source.read_script("system/init.lua").expect("fixture");
    let chunk = lua.compile(&init, "system/init.lua").expect("compiles");
    lua.call(&chunk, Vec::new(), &mut bindings).expect("defines tags.*");
    assert_eq!(bindings.route(&lua, "lydel"), Route::Native);
    assert_eq!(bindings.route(&lua, "synthetic_bg"), Route::Lua);
    assert_eq!(bindings.route(&lua, "wait"), Route::Dual);
    assert_eq!(bindings.route(&lua, "noSuchTag"), Route::Unknown);

    // The dispatch point that fails: a stream tag no namespace defines.
    let source = Map::new(&[
        (
            "system.ini",
            b"[WINDOWS]\nWIDTH = 1280\nHEIGHT = 720\nBOOT = system/first.iet\n",
        ),
        ("system/first.iet", b"*top\n[noSuchTag id=\"1\"]\n"),
    ]);
    let config = MachineConfig::from_source(source.as_ref()).expect("system.ini");
    let mut machine = Machine::boot(source, config).expect("boot");
    let error = machine.step(16).expect_err("an unlisted tag is not skipped");
    let error = format!("{error:#}");
    assert!(error.contains("unknown tag `noSuchTag`"), "{error}");
    assert!(error.contains("system/first.iet"), "{error}");
}

#[test]
fn test_bindings_rebuild_registers_identical_surface() {
    let first = Bindings::new(corpus()).expect("census");
    let second = Bindings::new(corpus()).expect("census again");
    assert_eq!(
        first.registered(),
        second.registered(),
        "the registered surface is a pure function of the pack"
    );
    assert!(first.registered().len() >= CLUA_METHODS.len());
    for name in CLUA_METHODS {
        assert!(first.is_known(name), "static method `{name}` is registered");
    }
    assert_eq!(first.diagnostics(), second.diagnostics());
    assert_eq!(first.queued(), second.queued());
}
