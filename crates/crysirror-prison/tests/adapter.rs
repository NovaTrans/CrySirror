// Copyright (c) 2026 CrySirror contributors. MIT; see LICENSE.
//! Adapter contracts: host registration, the launch gate and the factory.
//!
//! Every fixture here is synthetic. The detection case builds a folder with the
//! Prison layout and a foreign executable, so the refusal can be checked without
//! the reference build: the digest is the only thing the check reads. Game data
//! never enters the repository and the reference executable is never run.

use crysirror_core::state::ClientId;
use crysirror_prison::{
    adapter::{Config, Factory, PrisonVm, CANVAS, ENGINE_ID},
    data,
};
use crysirror_runtime::{
    model::{Action, ClientSpec},
    runtime::{AdapterRegistry, VmFactory},
};
use serde_json::json;
use std::fs;

const CLIENT: ClientId = ClientId(7);

fn config() -> Config {
    Config {
        profile: crysirror_prison::text::PROFILE_ID.to_owned(),
        executable: "game.exe".to_owned(),
        canvas: CANVAS,
    }
}

fn spec() -> ClientSpec {
    ClientSpec {
        name: "game".to_owned(),
        adapter: ENGINE_ID.to_owned(),
        game: "local-installed".to_owned(),
        asset_prefix: String::new(),
        config: json!({
            "profile": crysirror_prison::text::PROFILE_ID,
            "executable": "game.exe",
            "canvas": CANVAS,
        }),
        program: Vec::new(),
        systems: None,
    }
}

#[test]
fn test_register_adds_prison_factory_to_registry() {
    let mut registry = AdapterRegistry::default();
    assert!(
        !registry.names().contains(&ENGINE_ID),
        "the registry starts without a prison factory"
    );

    crysirror_prison::adapter::register(&mut registry).expect("registering prison");
    assert!(
        registry.names().contains(&ENGINE_ID),
        "the registry holds {:?}",
        registry.names()
    );

    // A second registration is a configuration error, not a silent replacement:
    // one process runs one factory per engine.
    assert!(
        crysirror_prison::adapter::register(&mut registry).is_err(),
        "a duplicate registration must be refused"
    );
    assert_eq!(
        registry
            .names()
            .iter()
            .filter(|name| **name == ENGINE_ID)
            .count(),
        1,
        "the engine is registered exactly once"
    );

    // A configuration this port cannot run fails at creation, before any session
    // exists: no half-built VM is handed to a host.
    let mut foreign = spec();
    foreign.config["profile"] = json!("prison-i386-2099-01");
    assert!(
        Factory.create(CLIENT, &foreign).is_err(),
        "a foreign profile must not create a session"
    );
    let mut program = spec();
    program.program = vec![Action::Sprite {
        id: 0,
        asset: "a.png".to_owned(),
        rect: [0, 0, 1, 1],
        z: 0,
        tint: [255, 255, 255, 255],
    }];
    assert!(
        Factory.create(CLIENT, &program).is_err(),
        "Prison runs its native logic, not data actions"
    );
    assert!(PrisonVm::new(CLIENT, config()).is_ok());
}

#[test]
fn test_detect_rejects_foreign_build_digest() {
    let root = tempfile::tempdir().expect("a scratch game folder");
    // The measured loose-file layout: `system/system.dat`, `pic/*.tad` and
    // `Shaders/*.hlsl`, with no archive container.
    let system = root.path().join("system");
    fs::create_dir_all(&system).expect("system directory");
    fs::write(system.join("system.dat"), vec![0u8; data::BLOB_BYTES]).expect("system.dat");
    let picture = root.path().join("pic").join("bg");
    fs::create_dir_all(&picture).expect("picture directory");
    fs::write(picture.join("1.tad"), b"2 q8 q8 q").expect("a picture container");
    let shaders = root.path().join("Shaders");
    fs::create_dir_all(&shaders).expect("shader directory");
    fs::write(
        shaders.join("VertexShader.hlsl"),
        b"float4 main() : SV_POSITION {}\n",
    )
    .expect("a shader");

    // A build that is not the profile: the layout matches, the identity does not.
    let foreign = b"MZ\x90\x00 a foreign Prison build \x00".to_vec();
    fs::write(root.path().join("game.exe"), &foreign).expect("game.exe");
    let digest = crysirror_prison::text::exe_sha256(&foreign);
    assert_ne!(digest, crysirror_prison::text::PROFILE_EXE_SHA256);

    let error = crysirror_launch::detect::detect(root.path())
        .expect_err("a foreign digest must not produce a plan")
        .to_string();
    assert!(
        error.contains("unsupported Prison build"),
        "the refusal names the build: {error}"
    );
    assert!(
        error.contains(&digest),
        "the refusal carries the measured digest {digest}: {error}"
    );
}

#[test]
fn test_factory_recreates_equivalent_vm() {
    let spec = spec();
    let first = Factory.create(CLIENT, &spec).expect("the first session");
    let second = Factory.create(CLIENT, &spec).expect("the second session");

    for vm in [&first, &second] {
        assert_eq!(vm.engine_id(), ENGINE_ID);
        assert!(
            !vm.diagnostics().is_empty(),
            "diagnostics are available before boot"
        );
    }
    let diagnostics = first.diagnostics();
    assert_eq!(
        diagnostics,
        second.diagnostics(),
        "the same spec produces the same session state"
    );

    // Two creations are two sessions: each owns its own state.
    let first_address = format!("{:p}", &*first as *const dyn crysirror_core::vm::VmAdapter);
    let second_address = format!("{:p}", &*second as *const dyn crysirror_core::vm::VmAdapter);
    assert_ne!(first_address, second_address, "each create owns its own VM");

    // An unbooted session has no state to snapshot, and the refusal leaves it
    // exactly as it was.
    assert!(
        first.snapshot().is_err(),
        "an unbooted session must refuse a snapshot instead of inventing one"
    );
    assert_eq!(
        first.diagnostics(),
        diagnostics,
        "a refused snapshot changes nothing"
    );

    let parsed: serde_json::Value = serde_json::from_slice(&diagnostics).expect("diagnostics parse");
    assert_eq!(parsed["booted"], json!(false));
    assert_eq!(parsed["engine"], json!(ENGINE_ID));
    assert_eq!(parsed["profile"], json!(crysirror_prison::text::PROFILE_ID));
    assert_eq!(
        parsed["canvas"],
        json!(CANVAS),
        "the canvas in diagnostics is the native client extent"
    );
}
