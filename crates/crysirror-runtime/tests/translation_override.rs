//! Runtime whole-string translation override (ADR 0105
//! `SATD-crysirror-runtime-translation-override`): mounted
//! `pc2android-l10n.tsv` tables replace submitted `Visual::Text` runs by
//! exact match, keep unmatched text intact and publish machine-readable
//! counters. The synthetic coverage face below is authored data, not a
//! redistributed font binary.
use crysirror_core::{
    service::{FontLoadSource, FontLoadSpec, FontLoadState, HostServices, SIMPLE_TEXT_LAYOUT},
    state::{ClientId, Color, Command, Rect, TextRun, Visual, VisualNode},
};
use crysirror_runtime::{translation::Table, Runtime};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

const HEADER: &str = "key\tsource\ttarget\tcontext\tterms\tbuild";

fn sha() -> String {
    "ab".repeat(32)
}
fn row(key: &str, source: &str, target: &str) -> String {
    format!("{key}\t{source}\t{target}\t\t\tcrysirror:{}\n", sha())
}
fn table(rows: &[(&str, &str, &str)]) -> String {
    let mut tsv = format!("{HEADER}\n");
    for (key, source, target) in rows {
        tsv.push_str(&row(key, source, target));
    }
    tsv
}

fn runtime(root: &std::path::Path) -> Runtime {
    let project = serde_json::from_value(serde_json::json!({
        "schema": 2,
        "name": "translation override",
        "content_revision": "1",
        "canvas": [64, 64],
        "assets": "assets",
        "clients": [{"name": "a", "adapter": "crysirror-script-v1", "game": "a"}]
    }))
    .unwrap();
    Runtime::with_asset_root(project, root, &root.join("state"), Default::default()).unwrap()
}

fn text_command(id: u32, text: &str, font: &str, size_px: u16) -> Command {
    Command::PutVisual {
        id,
        node: VisualNode {
            z: 0,
            visual: Visual::Text(TextRun {
                text: text.into(),
                font: font.into(),
                size_px,
                bounds: Rect {
                    x: 0,
                    y: 0,
                    width: 256,
                    height: 48,
                },
                color: Color([255, 255, 255, 255]),
                layout_profile: SIMPLE_TEXT_LAYOUT.into(),
            }),
        },
    }
}

fn visual_text(runtime: &Runtime, id: u32) -> Option<String> {
    runtime
        .host
        .scene
        .visuals()
        .iter()
        .find(|(object, _)| object.client == ClientId(1) && object.local == id)
        .and_then(|(_, node)| match &node.visual {
            Visual::Text(run) => Some(run.text.clone()),
            Visual::Sprite(_) => None,
        })
}

fn coverage_face() -> Arc<[u8]> {
    let mut b = b"TVP pre-rendered font\x1a".to_vec();
    b.extend([1, 2]);
    b.extend(1u32.to_le_bytes());
    b.extend(36u32.to_le_bytes());
    b.extend(38u32.to_le_bytes());
    b.extend((b'A' as u16).to_le_bytes());
    b.extend(58u32.to_le_bytes());
    for v in [2i16, 2, -1, 2, 3, 0, 4, 0] {
        b.extend(v.to_le_bytes());
    }
    b.extend([32, 0x43]);
    b.into()
}

/// Load the authored one-glyph face ('A') through the shared font worker and
/// return its canonical alias for `TextRun.font`.
fn load_coverage_face(runtime: &mut Runtime) -> String {
    let fonts = runtime.host.font_library(ClientId(1)).unwrap();
    let job = fonts
        .begin(FontLoadSpec {
            name: "default".into(),
            source: FontLoadSource::PrecomputedBytes {
                bytes: coverage_face(),
                pixel_size: 12,
            },
            face_index: 0,
        })
        .unwrap();
    let until = Instant::now() + Duration::from_secs(5);
    loop {
        match fonts.status(job).unwrap() {
            FontLoadState::Ready(info) => {
                fonts.release_job(job).unwrap();
                return info.alias;
            }
            FontLoadState::Failed(error) => panic!("{error}"),
            FontLoadState::Pending => {
                assert!(Instant::now() < until, "font worker did not finish");
                std::thread::yield_now();
            }
        }
    }
}

#[test]
fn runtime_translation_override_replaces_submitted_text_runs() {
    let dir = tempfile::tempdir().unwrap();
    let mut runtime = runtime(dir.path());
    // The middle row exercises the artifact escaping for a multi-line source.
    let bytes = table(&[
        ("crysirror:scene#1", "こんにちは", "你好"),
        ("crysirror:scene#2", "a\\nb", "甲乙"),
    ]);
    let table = Table::parse(bytes.as_bytes()).unwrap();
    runtime.mount_translation(table);
    runtime
        .host
        .submit(
            ClientId(1),
            &[
                text_command(1, "こんにちは", "unloaded-face", 16),
                text_command(2, "a\nb", "unloaded-face", 16),
                text_command(3, "未登録", "unloaded-face", 16),
            ],
        )
        .unwrap();
    assert_eq!(visual_text(&runtime, 1).as_deref(), Some("你好"));
    assert_eq!(visual_text(&runtime, 2).as_deref(), Some("甲乙"));
    // An unmatched run keeps its original text and is only counted.
    assert_eq!(visual_text(&runtime, 3).as_deref(), Some("未登録"));
    let status = runtime.translation_status().unwrap();
    assert_eq!(status.matched, 2);
    assert_eq!(status.missed, 1);
    // The face named by the runs is not loaded, so no target glyph is proven:
    // an unverifiable glyph counts red instead of being assumed present.
    assert_eq!(status.missing_glyphs, 4);
}

#[test]
fn runtime_translation_override_rejects_duplicate_sources() {
    let dir = tempfile::tempdir().unwrap();
    let mut runtime = runtime(dir.path());
    let bytes = table(&[
        ("crysirror:scene#1", "同じ", "一"),
        ("crysirror:scene#2", "同じ", "二"),
    ]);
    let error = Table::parse(bytes.as_bytes()).unwrap_err();
    assert!(
        format!("{error:#}").contains("duplicate source"),
        "{error:#}"
    );
    // The host install path is fail-closed: the bad table never mounts and
    // the session cannot continue as if the source text were translated.
    let path = dir.path().join("pc2android-l10n.tsv");
    std::fs::write(&path, bytes).unwrap();
    let error = runtime.install_translation_override(&path).unwrap_err();
    assert!(
        format!("{error:#}").contains("duplicate source"),
        "{error:#}"
    );
    assert!(runtime.translation_status().is_none());
}

#[test]
fn runtime_translation_override_rejects_malformed_tables_by_name() {
    let cases: [(String, &str); 5] = [
        (
            "key\tsource\ttarget\n".to_owned(),
            "header must be",
        ),
        (
            format!("{HEADER}\n{}", row("crysirror:a#1", "source", "")),
            "empty target",
        ),
        (
            format!("{HEADER}\n{}", row("plain-key", "source", "target")),
            "has no engine prefix",
        ),
        (
            format!(
                "{HEADER}\n{}",
                row("crysirror:a#1", "source", "target").replace("crysirror:ab", "other:ab")
            ),
            "does not name engine",
        ),
        (
            format!(
                "{HEADER}\n{}{}",
                row("crysirror:a#1", "s1", "t1"),
                row("crysirror:a#2", "s2", "t2").replace(&sha(), &"cd".repeat(32))
            ),
            "single build required",
        ),
    ];
    for (bytes, expected) in cases {
        let error = Table::parse(bytes.as_bytes()).unwrap_err();
        assert!(
            format!("{error:#}").contains(expected),
            "'{expected}' missing from: {error:#}"
        );
    }
}

#[test]
fn runtime_translation_override_counts_missing_glyphs_from_shared_text_query() {
    let dir = tempfile::tempdir().unwrap();
    let mut runtime = runtime(dir.path());
    let font = load_coverage_face(&mut runtime);
    let bytes = table(&[
        ("crysirror:scene#1", "covered", "A"),
        ("crysirror:scene#2", "gap", "B"),
    ]);
    runtime.mount_translation(Table::parse(bytes.as_bytes()).unwrap());
    runtime
        .host
        .submit(
            ClientId(1),
            &[
                text_command(1, "covered", &font, 12),
                text_command(2, "gap", &font, 12),
            ],
        )
        .unwrap();
    assert_eq!(visual_text(&runtime, 1).as_deref(), Some("A"));
    assert_eq!(visual_text(&runtime, 2).as_deref(), Some("B"));
    let status = runtime.translation_status().unwrap();
    assert_eq!(status.matched, 2);
    assert_eq!(status.missed, 0);
    // 'A' is in the authored face; 'B' has no glyph in it.
    assert_eq!(status.missing_glyphs, 1);
}
