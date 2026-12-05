// SPDX-License-Identifier: MIT
//! The 02.5 acceptance surface: the `API` denominator and `call_native`.

use crysirror_bishop::system::{API, ApiEntry, Status, call_native};
use crysirror_lua::Value;
use std::collections::{BTreeMap, BTreeSet};

fn open_rows() -> impl Iterator<Item = &'static ApiEntry> {
    API.iter().filter(|row| row.status == Status::Open)
}

fn int_result(values: Vec<Value>) -> i64 {
    match values.as_slice() {
        [Value::Int(value)] => *value,
        other => panic!("expected one integer, got {other:?}"),
    }
}

fn text_result(values: Vec<Value>) -> String {
    match values.as_slice() {
        [Value::Str(bytes)] => String::from_utf8(bytes.to_vec()).expect("string result is UTF-8"),
        other => panic!("expected one string, got {other:?}"),
    }
}

/// No row may be half-implemented: `Handled` rows dispatch, `Open` rows fail
/// with their own name, and no row is `Partial` or silently empty.
#[test]
fn bishop_inventory_has_no_partial_rows() {
    assert_eq!(API.len(), 638);
    let mut handled = 0;
    for row in API {
        assert!(!row.purpose.is_empty(), "{} carries no purpose", row.id);
        match row.status {
            Status::Handled => {
                handled += 1;
                assert!(
                    row.gap.is_empty(),
                    "{} is Handled but carries gap `{}`",
                    row.id,
                    row.gap
                );
                assert!(
                    call_native(row.id, &[Value::str("x")]).is_ok(),
                    "{} is Handled but has no contract",
                    row.id
                );
            }
            Status::OriginalNoop => {
                assert!(
                    row.gap.is_empty(),
                    "{} is OriginalNoop but carries gap `{}`",
                    row.id,
                    row.gap
                );
                assert!(
                    call_native(row.id, &[])
                        .expect("an OriginalNoop row dispatches")
                        .is_empty(),
                    "{} is OriginalNoop but returns values",
                    row.id
                );
            }
            Status::Open => {
                assert!(
                    row.gap.starts_with("SATD-bishop-"),
                    "{} is Open without a SATD key",
                    row.id
                );
                let error = format!(
                    "{:#}",
                    call_native(row.id, &[Value::str("x")]).expect_err("an Open row must fail")
                );
                assert!(
                    error.contains(row.id),
                    "{} fails without its name: {error}",
                    row.id
                );
            }
        }
    }
    assert_eq!(handled, 3, "the Handled set is exactly the three complete contracts");
}

/// The three complete contracts, exercised through `call_native`.
#[test]
fn bishop_native_call_dispatches_listed_api() {
    // 0x601abc rtl.WideStringLength: UTF-16 code units; nil is 0.
    assert_eq!(
        int_result(call_native("native:201abc", &[Value::str("abc")]).unwrap()),
        3
    );
    assert_eq!(
        int_result(call_native("native:201abc", &[Value::str("武将")]).unwrap()),
        2
    );
    assert_eq!(
        int_result(call_native("native:201abc", &[Value::str("\u{1d11e}")]).unwrap()),
        2,
        "a surrogate pair counts as two code units"
    );
    assert_eq!(
        int_result(call_native("native:201abc", &[Value::Nil]).unwrap()),
        0,
        "the body returns 0 for a nil string"
    );

    // 0x229a58 sysutils.ExtractFilePath: Copy(S,1,LastDelimiter("\:",S)).
    assert_eq!(
        text_result(call_native("native:229a58", &[Value::str(r"c:\game\data\x.bsg")]).unwrap()),
        r"c:\game\data\"
    );
    assert_eq!(
        text_result(call_native("native:229a58", &[Value::str(r"\\srv\share\f.txt")]).unwrap()),
        r"\\srv\share\"
    );
    assert_eq!(
        text_result(call_native("native:229a58", &[Value::str("d:x")]).unwrap()),
        "d:",
        "the colon is a delimiter too"
    );
    assert_eq!(
        text_result(call_native("native:229a58", &[Value::str("co010011")]).unwrap()),
        "",
        "no delimiter yields the empty string"
    );

    // 0x607444 rtl-strscan: byte count before the first NUL.
    assert_eq!(
        int_result(call_native("native:207444", &[Value::bytes(b"abc\0tail")]).unwrap()),
        3
    );
    assert_eq!(
        int_result(call_native("native:207444", &[Value::bytes(b"abc")]).unwrap()),
        3
    );

    let handled: Vec<&str> = API
        .iter()
        .filter(|row| row.status == Status::Handled)
        .map(|row| row.id)
        .collect();
    assert_eq!(handled, ["native:201abc", "native:207444", "native:229a58"]);
}

/// Ids are unique, and the id namespaces pin the denominator the 02.1 pass
/// produced: 580 immediate targets, 53 variable-operand records, 5 names.
#[test]
fn bishop_native_inventory_has_unique_ids() {
    let mut seen = BTreeSet::new();
    for row in API {
        assert!(seen.insert(row.id), "duplicate id {}", row.id);
    }

    let mut namespaces = BTreeMap::new();
    for row in API {
        let namespace = row.id.split(':').next().unwrap_or_default();
        *namespaces.entry(namespace).or_insert(0usize) += 1;
    }
    assert_eq!(namespaces.get("native"), Some(&580));
    assert_eq!(namespaces.get("dynamic"), Some(&53));
    assert_eq!(namespaces.get("global"), Some(&3));
    assert_eq!(namespaces.get("expr"), Some(&2));

    let mut statuses = BTreeMap::new();
    for row in API {
        *statuses.entry(row.status).or_insert(0usize) += 1;
    }
    assert_eq!(statuses.get(&Status::Handled), Some(&3));
    assert_eq!(statuses.get(&Status::Open), Some(&635));
    assert_eq!(statuses.get(&Status::OriginalNoop), None);
}

/// Every `Open` row's gap key has a section in `SATD.md`, and every numbered
/// SATD section is pointed at by at least one row.
#[test]
fn bishop_open_api_is_registered_in_satd() {
    const SATD: &str = include_str!("../SATD.md");
    let registered: BTreeSet<&str> = open_rows().map(|row| row.gap).collect();
    assert_eq!(registered.len(), 10, "{registered:?}");

    for key in &registered {
        let heading = format!("## {key}");
        assert!(SATD.contains(&heading), "SATD.md has no `{heading}` section");
    }
    let mut numbered = 0;
    for line in SATD
        .lines()
        .filter(|line| line.starts_with("## SATD-bishop-0"))
    {
        numbered += 1;
        let key = line
            .trim_start_matches("## ")
            .split_whitespace()
            .next()
            .unwrap_or_default();
        assert!(
            registered.contains(key),
            "SATD.md registers `{key}` but no Open row points at it"
        );
    }
    assert_eq!(numbered, registered.len(), "SATD.md has stale numbered sections");
}

/// An id outside the inventory, and an id that is listed but `Open`, both fail
/// with the id in the message; matching is exact, not by prefix.
#[test]
fn bishop_unlisted_native_call_fails_with_name() {
    let error = format!(
        "{:#}",
        call_native("native:00dead00", &[]).expect_err("an unlisted id must fail")
    );
    assert!(error.contains("native:00dead00"), "{error}");
    assert!(error.contains("not in the Bishop API inventory"), "{error}");

    let error = format!(
        "{:#}",
        call_native("global:LoadExScript", &[]).expect_err("a listed Open id must fail")
    );
    assert!(error.contains("global:LoadExScript"), "{error}");
    assert!(error.contains("SATD-bishop-010"), "{error}");

    assert!(call_native("native:201ab", &[]).is_err(), "prefix match is not a row");
    assert!(call_native("", &[]).is_err());
}
