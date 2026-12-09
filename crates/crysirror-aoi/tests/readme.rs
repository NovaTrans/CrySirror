//! The crate README and the validation note must state their own contract.
//!
//! These are structure assertions over checked-in text: they prove the document
//! names the mode, the profile, the writable namespace, the limits and the four
//! platform states. They cannot prove the statements are true; that is what the
//! behavior half of `docs/validation/aoi.md` is for.

use std::path::PathBuf;

fn crate_file(name: &str) -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(name);
    std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("read {}: {error}", path.display()))
}

fn repo_file(name: &str) -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../")
        .join(name);
    std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("read {}: {error}", path.display()))
}

#[test]
fn test_readme_records_adopt_mode_and_profile() {
    let readme = crate_file("README.md");
    for required in [
        "`adopt`",
        "aoi-win32-x86-box8",
        "## Entry point",
        "## Mounts",
        "## Writable namespace",
        "dragon.sav",
        "## Encoding policy",
        "## Limits and remaining gaps",
        "## Platform matrix",
    ] {
        assert!(
            readme.contains(required),
            "README.md does not mention {required}"
        );
    }
    // The mode is a native-semantics claim, not an engine reimplementation: the
    // README must also say which side owns the decoders.
    assert!(
        readme.contains("aoi/iph"),
        "README.md names the shared decoder"
    );
    assert!(
        readme.contains("no pixel or PCM decoder exists in this crate")
            || readme.contains("No pixel or PCM decoder exists in this crate"),
        "README.md states that the crate owns no decoder"
    );
}

#[test]
fn test_validation_doc_separates_evidence_classes() {
    let note = repo_file("docs/validation/aoi.md");
    for heading in ["## 实现", "## 编译", "## 行为"] {
        assert!(note.contains(heading), "the note lacks {heading}");
    }
    // Behavior entries carry a date and a command; unobserved items say so.
    let behavior = note.split("## 行为").nth(1).expect("a behavior section");
    let dated = behavior
        .lines()
        .filter(|line| line.starts_with("- 20"))
        .count();
    assert!(dated >= 5, "only {dated} dated behavior entries");
    assert!(
        behavior.contains("未观察") || behavior.contains("not observed"),
        "the note must name what was not observed"
    );
    assert!(
        behavior.contains("cargo test") && behavior.contains("cargo run"),
        "behavior entries must carry the commands that produced them"
    );
    let compile = note.split("## 编译").nth(1).expect("a compile section");
    assert!(
        compile.contains("cargo test -p crysirror-aoi --release"),
        "the compile class names its command"
    );
    assert!(
        compile.contains("not compiled"),
        "the compile class names what it did not compile"
    );
}

#[test]
fn test_platform_matrix_uses_four_states() {
    let readme = crate_file("README.md");
    let matrix = readme.split("## Platform matrix").nth(1).expect("a matrix");
    for state in [
        "not connected",
        "source implemented",
        "release compiled",
        "behavior observed",
    ] {
        assert!(
            matrix.contains(state),
            "the platform matrix never uses the state {state}"
        );
    }
    // Every target row is present, so a platform is never silently dropped.
    for target in ["Desktop (macOS", "PS Vita", "Switch", "Headless replay"] {
        assert!(
            matrix.contains(target),
            "the platform matrix has no {target} row"
        );
    }
}
