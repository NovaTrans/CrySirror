//! Integration tests for the player factory: host registration, the config
//! contract and repeatable construction.
//!
//! The factory does not read game data here: mounting happens on the first
//! `step`, where the host delivers the client-scoped asset capability. These
//! tests pin the registration surface and the validation boundary, so a
//! missing or shuffled volume list fails before any read.
use crysirror_artemis::adapter::{self, Config, Factory, PROFILE};
use crysirror_core::state::ClientId;
use crysirror_runtime::model::ClientSpec;
use crysirror_runtime::runtime::VmFactory;
use crysirror_runtime::AdapterRegistry;
use serde_json::{json, Value};

const CLIENT: ClientId = ClientId(3);

fn spec(config: Value) -> ClientSpec {
    serde_json::from_value(json!({
        "name": "game",
        "adapter": "artemis",
        "game": "local-installed",
        "config": config,
    }))
    .expect("client spec")
}

fn config() -> Value {
    json!({
        "profile": PROFILE,
        "boot": "system/first.iet",
        "canvas": [1280, 720],
        "fps": 60,
        "save_path": "savedata",
        "volumes": ["root.pfs", "root.pfs.000", "root.pfs.001", "root.pfs.002"],
    })
}

#[test]
fn test_register_adds_artemis_factory_to_registry() {
    let mut registry = AdapterRegistry::default();
    adapter::register(&mut registry).expect("artemis factory registers");
    assert!(
        registry.names().contains(&"artemis"),
        "artemis missing from {:?}",
        registry.names()
    );
    // The registry rejects a duplicate: a second wiring of the same engine is
    // a host defect, not a silent override.
    assert!(
        adapter::register(&mut registry).is_err(),
        "duplicate artemis registration was accepted"
    );
}

#[test]
fn test_invalid_config_is_rejected() {
    // Every rejection is a config this engine cannot honour: an unknown
    // profile, a shuffled mount order, a path that escapes the capability, a
    // stage outside any native build, and an unknown key.
    let mut broken: Vec<(&str, Value)> = Vec::new();
    let mut unknown_profile = config();
    unknown_profile["profile"] = json!("artemis-pf9-v1");
    broken.push(("unknown profile", unknown_profile));
    let mut no_volumes = config();
    no_volumes["volumes"] = json!([]);
    broken.push(("empty volume list", no_volumes));
    let mut base_last = config();
    base_last["volumes"] = json!(["root.pfs.000", "root.pfs"]);
    broken.push(("base volume not first", base_last));
    let mut descending = config();
    descending["volumes"] = json!(["root.pfs", "root.pfs.002", "root.pfs.001"]);
    broken.push(("patch volumes descending", descending));
    let mut not_numeric = config();
    not_numeric["volumes"] = json!(["root.pfs", "root.pfs.patch"]);
    broken.push(("non-numeric patch suffix", not_numeric));
    let mut traversal = config();
    traversal["volumes"] = json!(["root.pfs", "../root.pfs.000"]);
    broken.push(("volume traversal", traversal));
    let mut boot_traversal = config();
    boot_traversal["boot"] = json!("../system/first.iet");
    broken.push(("BOOT traversal", boot_traversal));
    let mut save_traversal = config();
    save_traversal["save_path"] = json!("savedata/../../escape");
    broken.push(("SAVEPATH traversal", save_traversal));
    let mut empty_stage = config();
    empty_stage["canvas"] = json!([0, 720]);
    broken.push(("zero canvas axis", empty_stage));
    let mut bad_fps = config();
    bad_fps["fps"] = json!(0);
    broken.push(("zero frame rate", bad_fps));
    let mut unknown_key = config();
    unknown_key["start"] = json!("system/first.iet");
    broken.push(("unknown key", unknown_key));
    for (case, config) in broken {
        assert!(
            Factory.create(CLIENT, &spec(config.clone())).is_err(),
            "invalid config was accepted: {case}: {config}"
        );
    }
    // Actions belong to the data VM; this engine executes native tag streams.
    let with_program: ClientSpec = serde_json::from_value(json!({
        "name": "game",
        "adapter": "artemis",
        "game": "local-installed",
        "config": config(),
        "program": [{"op": "wait", "ms": 1}],
    }))
    .expect("spec with a data-VM program");
    assert!(
        Factory.create(CLIENT, &with_program).is_err(),
        "a data-VM program was accepted by the native factory"
    );
    // The valid config is the control: validation must not reject the sample's
    // own start-up contract.
    let parsed: Config = serde_json::from_value(config()).expect("sample config parses");
    parsed.validate().expect("sample config validates");
}

#[test]
fn test_factory_create_is_repeatable() {
    let factory = Factory;
    let spec = spec(config());
    let first = factory.create(CLIENT, &spec).expect("first create");
    let second = factory.create(CLIENT, &spec).expect("second create");
    assert_eq!(first.engine_id(), "artemis");
    assert_eq!(second.engine_id(), first.engine_id());
    assert_eq!(second.snapshot_schema(), first.snapshot_schema());
    // Nothing is mounted yet, so both diagnostics describe the same dormant
    // boot contract; a second create never inherits the first one's state.
    assert_eq!(
        second.diagnostics(),
        first.diagnostics(),
        "repeated create changed the dormant state"
    );
    let report: Value = serde_json::from_slice(&first.diagnostics()).expect("diagnostics JSON");
    assert_eq!(report["booted"], json!(false));
    assert_eq!(report["profile"], json!(PROFILE));
    assert_eq!(report["canvas"], json!([1280, 720]));
    assert_eq!(report["volumes"].as_array().map(Vec::len), Some(4));
    // Snapshot policy is a recorded refusal, not an empty success.
    assert!(first.snapshot().is_err());
}
