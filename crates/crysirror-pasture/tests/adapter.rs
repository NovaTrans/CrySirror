// Copyright (c) 2026 CrySirror contributors. MIT; see LICENSE.
//! Adapter contracts: host registration, the launch gate and the factory.
//!
//! Every fixture here is synthetic. The detection cases build a folder with the
//! Pasture structural fingerprint and an executable that is not the implemented
//! title archive, so recognition and the digest refusal can both be checked
//! without the reference build: no game file enters the repository and the
//! reference executable is never run.

use crysirror_core::{
    path::{Mount, VfsPath},
    service::{FileSystem, HostServices, InputFrame},
    state::{ClientId, Command},
    vm::VmAdapter,
    Error,
};
use crysirror_pasture::{
    adapter::{Config, Factory, PastureVm, CANVAS, ENGINE_ID},
    data, text,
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
        profile: text::PROFILE_ID.to_owned(),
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
            "profile": text::PROFILE_ID,
            "executable": "game.exe",
            "canvas": CANVAS,
        }),
        program: Vec::new(),
        systems: None,
    }
}

fn unchanged_input() -> InputFrame {
    InputFrame {
        buttons_down: 0,
        buttons_pressed: 0,
        pointer_x: 0,
        pointer_y: 0,
    }
}

/// Host double: serves one synthetic executable from the asset mount and
/// records every submitted command batch.
#[derive(Debug, Default)]
struct ExeHost {
    exe: Vec<u8>,
    submitted: usize,
}

impl FileSystem for ExeHost {
    fn read(&mut self, _: ClientId, path: &VfsPath) -> crysirror_core::Result<Vec<u8>> {
        if path.mount() == Mount::Asset && path.relative() == "game.exe" {
            Ok(self.exe.clone())
        } else {
            Err(Error::NotFound)
        }
    }
    fn write_atomic(&mut self, _: ClientId, _: &VfsPath, _: &[u8]) -> crysirror_core::Result<()> {
        Err(Error::Unsupported("pasture host double writes"))
    }
}

impl HostServices for ExeHost {
    fn now_ms(&self) -> u64 {
        0
    }
    fn submit(&mut self, _: ClientId, _: &[Command]) -> crysirror_core::Result<()> {
        self.submitted += 1;
        Ok(())
    }
}

/// Detection refuses a folder that carries no complete Pasture fingerprint:
/// the failure is the no-engine fallback, not a title-archive refusal.
fn assert_unrecognised(root: &std::path::Path, fact: &str) {
    let error = crysirror_launch::detect::detect(root)
        .expect_err("a folder missing a structural fact is not a launch plan")
        .to_string();
    assert!(
        error.contains("no supported game engine recognized"),
        "{fact}: detection claimed an engine instead: {error}"
    );
}

/// The engine's structural fingerprint and an executable that is not the
/// implemented title archive: `system/system.dat`, `pic/*.tad`,
/// `Shaders/*.hlsl` and `game.exe`, with no archive container.
fn structural_folder() -> tempfile::TempDir {
    let root = tempfile::tempdir().expect("a scratch game folder");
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
    fs::write(root.path().join("game.exe"), foreign_executable()).expect("game.exe");
    root
}

/// An executable no title archive lists; its digest cannot be forged into one.
fn foreign_executable() -> Vec<u8> {
    b"MZ\x90\x00 a foreign Pasture build \x00".to_vec()
}

#[test]
fn test_register_adds_pasture_factory_to_registry() {
    // The test name is the domain's frozen anchor (leaf 08.10); `pasture` there
    // names the title archive, while the factory registered is the Pasture
    // engine's single archive.
    let mut registry = AdapterRegistry::default();
    assert!(
        !registry.names().contains(&ENGINE_ID),
        "the registry starts without a pasture factory"
    );

    crysirror_pasture::adapter::register(&mut registry).expect("registering pasture");
    assert!(
        registry.names().contains(&ENGINE_ID),
        "the registry holds {:?}",
        registry.names()
    );

    // A second registration is a configuration error, not a silent replacement:
    // one process runs one factory per engine.
    assert!(
        crysirror_pasture::adapter::register(&mut registry).is_err(),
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
    foreign.config["profile"] = json!("pasture-i386-2099-01");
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
        "Pasture runs its native logic, not data actions"
    );
    assert!(PastureVm::new(CLIENT, config()).is_ok());
}

#[test]
fn test_detect_rejects_foreign_build_digest() {
    let root = structural_folder();

    // The structure matches; the build does not. The digest selects the title
    // archive, so this is a named refusal rather than a plan that fails later
    // against the wrong offsets.
    let foreign = foreign_executable();
    let digest = text::exe_sha256(&foreign);
    assert_ne!(digest, text::PROFILE_EXE_SHA256);

    let error = crysirror_launch::detect::detect(root.path())
        .expect_err("a foreign digest must not produce a plan")
        .to_string();
    assert!(
        error.contains("unsupported Pasture title archive"),
        "the refusal names the title gate: {error}"
    );
    assert!(
        error.contains(&digest),
        "the refusal carries the measured digest {digest}: {error}"
    );
    assert!(
        error.contains(text::TITLE_PROFILE),
        "the refusal lists the implemented archive: {error}"
    );
}

#[test]
fn pasture_structural_fingerprint_selects_engine() {
    let root = structural_folder();

    // The four structural facts commit the folder to Pasture; the only thing
    // missing is a title archive for its digest. That the failure is the title
    // gate (not an unrecognised layout) is what says the structure selected the
    // engine.
    let error = crysirror_launch::detect::detect(root.path())
        .expect_err("a synthetic digest is not an implemented title archive")
        .to_string();
    assert!(
        error.starts_with("unsupported Pasture title archive"),
        "the engine was recognised from the structure and only the title archive is missing: {error}"
    );

    // Every structural fact is load-bearing for recognition: without it no
    // engine claims the folder, so the digest is never consulted.
    let system = root.path().join("system").join("system.dat");
    fs::remove_file(&system).expect("drop system.dat");
    assert_unrecognised(root.path(), "system/system.dat is part of the fingerprint");
    fs::write(&system, vec![0u8; data::BLOB_BYTES]).expect("restore system.dat");

    let shaders = root.path().join("Shaders");
    fs::remove_dir_all(&shaders).expect("drop the shaders");
    assert_unrecognised(root.path(), "Shaders/*.hlsl is part of the fingerprint");
    fs::create_dir_all(&shaders).expect("restore the shader directory");
    fs::write(shaders.join("VertexShader.hlsl"), b"float4 main() : SV_POSITION {}\n")
        .expect("restore the shader");

    let picture = root.path().join("pic").join("bg").join("1.tad");
    fs::remove_file(&picture).expect("drop the picture container");
    assert_unrecognised(root.path(), "pic/*.tad is part of the fingerprint");
    fs::write(&picture, b"2 q8 q8 q").expect("restore the picture container");

    let executable = root.path().join("game.exe");
    fs::remove_file(&executable).expect("drop the executable");
    assert_unrecognised(root.path(), "game.exe is part of the fingerprint");
    fs::write(&executable, foreign_executable()).expect("restore the executable");

    // With the fingerprint restored the folder is Pasture again: the refusal is
    // the title gate, and the measured digest is not one of the archives.
    let error = crysirror_launch::detect::detect(root.path())
        .expect_err("the synthetic digest is still not an implemented archive")
        .to_string();
    assert!(
        error.starts_with("unsupported Pasture title archive"),
        "{error}"
    );
}

#[test]
fn pasture_unknown_title_digest_is_refused_by_name() {
    let exe = foreign_executable();
    let digest = text::exe_sha256(&exe);
    assert_ne!(digest, text::PROFILE_EXE_SHA256);

    let mut host = ExeHost {
        exe,
        ..Default::default()
    };
    let mut vm = PastureVm::new(CLIENT, config()).expect("a valid configuration");
    let error = vm
        .step(&mut host, unchanged_input(), 64)
        .expect_err("an unknown title digest must not boot a session")
        .to_string();

    assert!(
        error.contains("unsupported Pasture title archive"),
        "the boot refusal names the title gate: {error}"
    );
    assert!(
        error.contains(&digest),
        "the refusal carries the measured digest {digest}: {error}"
    );
    assert!(
        error.contains(text::TITLE_PROFILE),
        "the refusal lists the implemented archive `{}`: {error}",
        text::TITLE_PROFILE
    );
    assert!(
        error.contains(text::PROFILE_EXE_SHA256),
        "the archive list carries the implemented digest: {error}"
    );
    assert_eq!(
        host.submitted, 0,
        "no frame ran, so nothing was executed under the implemented archive's rules"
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
    assert_eq!(parsed["profile"], json!(text::PROFILE_ID));
    assert_eq!(
        parsed["canvas"],
        json!(CANVAS),
        "the canvas in diagnostics is the native client extent"
    );
}
