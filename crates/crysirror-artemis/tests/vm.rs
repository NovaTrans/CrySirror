//! `vm.rs` behaviour: the native tag stream, the `[wt]` wait, the tag queue
//! and the visible failures around them.
//!
//! The boot fixture mirrors the real `system/first.iet` shape (`*top`, a `[lua]`
//! block defining `system_initlua`, then `[calllua]` chains) but its scripts
//! are written here; the real pack is only read by the gated census example.

use anyhow::{anyhow, Result};
use crysirror_artemis::bindings::ScriptSource;
use crysirror_artemis::vm::{Machine, MachineConfig, VmYield};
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

const SYSTEM_INI: &[u8] = b"[WINDOWS]\nWIDTH = 1280\nHEIGHT = 720\nFPS = 60\n\
                           BOOT = system/first.iet\nSAVEPATH = savedata\n";

/// `first.iet` in the sample's shape: one `[lua]` block, a `[calllua]` chain and
/// one `[wt]` after the second call.
const FIRST_IET: &[u8] = b"/////////////////////////////////////////////////////\r\n\
// synthetic boot\r\n\
/////////////////////////////////////////////////////\r\n\
*top\r\n\
[lua]\r\n\
function system_initlua(engine)\r\n\
\te = engine\r\n\
\te:include(\"system/init.lua\")\r\n\
end\r\n\
[/lua]\r\n\
[calllua function=\"system_initlua\"]\r\n\
[calllua function=\"system_loadinglua\"][wt]\r\n\
[stop]\r\n";

const INIT_LUA: &[u8] = b"tags = {}\n\
function system_loadinglua()\n\
\te:tag{\"synthetic_probe\", \"first\", id=\"1\"}\n\
end\n\
function tags.synthetic_probe(p)\n\
\tsynthetic_probe_ran = p.id .. \":\" .. tostring(p[\"0\"])\n\
end\n";

fn boot(source: Arc<Map>) -> Machine {
    let config = MachineConfig::from_source(source.as_ref()).expect("system.ini parses");
    Machine::boot(source, config).expect("boot script loads")
}

#[test]
fn test_machine_reaches_first_wait_from_synthetic_boot() {
    let source = Map::new(&[
        ("system.ini", SYSTEM_INI),
        ("system/first.iet", FIRST_IET),
        ("system/init.lua", INIT_LUA),
    ]);
    let config = MachineConfig::from_source(source.as_ref()).expect("system.ini parses");
    assert_eq!(config.width, 1280);
    assert_eq!(config.height, 720);
    assert_eq!(config.fps, 60);
    assert_eq!(config.boot, "system/first.iet");
    assert_eq!(config.save_path, "savedata");

    let mut machine = Machine::boot(source, config).expect("boot");
    // Label, `[lua]` block, two `[calllua]` items: four stream items before the
    // `[wt]`, whose queue the second call filled.
    assert_eq!(
        machine.step(64).expect("first wait"),
        VmYield::WaitUntil {
            label: "top".to_string(),
            executed: 4
        }
    );
    assert_eq!(machine.bindings().queued().len(), 1);

    // The next step drains the queue (the `tags.synthetic_probe` Lua handler)
    // and then runs `[stop]`.
    let halt = machine.step(64).expect("queue drain and stop");
    assert!(matches!(halt, VmYield::Halted { .. }), "{halt:?}");
    // A handler receives the attributes under their native keys: a bare word of
    // the queued table is the positional argument `"0"`, a named field keeps
    // its name (`system/adv/func.lua` reads `p["0"]` the same way).
    let seen = machine.global("synthetic_probe_ran");
    let seen = seen
        .as_bytes()
        .map(|bytes| String::from_utf8_lossy(bytes).into_owned());
    assert_eq!(seen.as_deref(), Some("1:first"));
}

#[test]
fn test_vm_unhandled_clua_call_fails_visibly() {
    // A registered method without an implementation: the call inside Lua has to
    // surface, not to be swallowed by the script layer.
    let source = Map::new(&[
        ("system.ini", SYSTEM_INI),
        (
            "system/first.iet",
            b"*top\n[lua]\nfunction synthetic_open(engine)\n  return engine:writeClipboard(\"x\")\nend\n[/lua]\n\
              [calllua function=\"synthetic_open\"]\n",
        ),
    ]);
    let mut machine = boot(source);
    let error = machine.step(16).expect_err("the Open method fails the step");
    let error = format!("{error:#}");
    assert!(error.contains("writeClipboard"), "{error}");
    assert!(error.contains("Open"), "{error}");
}

#[test]
fn test_vm_unknown_tag_fails_with_source_location() {
    let source = Map::new(&[
        ("system.ini", SYSTEM_INI),
        ("system/first.iet", b"*top\n[wt]\n[noSuchTag id=\"1\"]\n[stop]\n"),
    ]);
    let mut machine = boot(source);
    // The first `[wt]` has an empty queue, so it is satisfied and the stream
    // continues into the unknown tag.
    let error = machine.step(16).expect_err("an unknown tag fails the step");
    let error = format!("{error:#}");
    assert!(error.contains("unknown tag `noSuchTag`"), "{error}");
    assert!(error.contains("system/first.iet:3"), "{error}");
    assert!(error.contains("label `top`"), "{error}");
    assert!(error.contains("item 2"), "{error}");
}

#[test]
fn test_vm_reboot_reaches_same_first_wait() {
    let entries: &[(&str, &[u8])] = &[
        ("system.ini", SYSTEM_INI),
        ("system/first.iet", FIRST_IET),
        ("system/init.lua", INIT_LUA),
    ];
    let first = {
        let mut machine = boot(Map::new(entries));
        machine.step(64).expect("first wait")
    };
    let second = {
        let mut machine = boot(Map::new(entries));
        machine.step(64).expect("first wait again")
    };
    assert_eq!(first, second, "a reboot yields the same first wait");
    let VmYield::WaitUntil { label, executed } = first else {
        panic!("expected a wait, got {first:?}");
    };
    assert_eq!((label.as_str(), executed), ("top", 4));
}
