//! Documentation contract for this crate.
//!
//! The onboarding contract asks the adapter README to state the mode, the
//! entry points, the ABI profile, mounts, the writable namespace, the encoding
//! policy, the remaining gaps and a four-state platform matrix, and the
//! validation note to keep implementation, compilation and behaviour evidence
//! in separate dated sections. Both are checked here so a rewrite cannot drop
//! one silently.

const README: &str = include_str!("../README.md");
const VALIDATION: &str = include_str!("../../../docs/validation/artemis.md");

/// `YYYY-MM-DD` anywhere in the text.
fn has_iso_date(text: &str) -> bool {
    text.as_bytes().windows(10).any(|window| {
        window[4] == b'-'
            && window[7] == b'-'
            && &window[..2] == b"20"
            && window[..4].iter().all(u8::is_ascii_digit)
            && window[5..7].iter().all(u8::is_ascii_digit)
            && window[8..].iter().all(u8::is_ascii_digit)
    })
}

#[test]
fn test_readme_records_adopt_mode_and_profile() {
    assert!(README.contains("Mode: `adopt`"), "the adopt mode is not declared");
    for needle in [
        "crysirror_artemis::adapter::register",
        "artemis-pf8-v1",
        "root.pfs.000",
        "savedata/",
        "Encoding:",
        "## Limitations",
        "## Platform matrix",
        "detect/artemis.rs",
    ] {
        assert!(README.contains(needle), "README lost `{needle}`");
    }
    // The four platform states are named, not folded into one "supported".
    for state in [
        "not connected",
        "source implemented",
        "release compiled",
        "behavior observed",
    ] {
        assert!(README.contains(state), "platform state `{state}` is missing");
    }
    // Every module is listed as an entry point.
    for module in ["`pfs`", "`script`", "`bindings`", "`vm`", "`host_map`", "`adapter`"] {
        assert!(README.contains(module), "module `{module}` is not documented");
    }
}

#[test]
fn test_validation_doc_separates_evidence_classes() {
    let section = |name: &str| {
        VALIDATION
            .find(&format!("\n## {name}\n"))
            .unwrap_or_else(|| panic!("validation note has no `## {name}` section"))
    };
    let implementation = section("实现");
    let compilation = section("编译");
    let behaviour = section("行为");
    assert!(
        implementation < compilation && compilation < behaviour,
        "evidence classes are not separated in implementation/compilation/behaviour order"
    );
    // Each class carries its own date, so a later session can tell which run a
    // claim belongs to.
    for (name, text) in [
        ("实现", &VALIDATION[implementation..compilation]),
        ("编译", &VALIDATION[compilation..behaviour]),
        ("行为", &VALIDATION[behaviour..]),
    ] {
        assert!(has_iso_date(text), "`## {name}` has no ISO date");
    }
}
