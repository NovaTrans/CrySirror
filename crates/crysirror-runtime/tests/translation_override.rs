//! Host translation mounting, scoped scene submission and glyph accounting (ADR 0106).
use crysirror_core::{
    service::{FontLoadSource, FontLoadSpec, FontLoadState, HostServices, SIMPLE_TEXT_LAYOUT},
    state::{ClientId, Color, Command, Rect, TextRun, Visual, VisualNode},
};
use crysirror_runtime::{Runtime, translation::Table};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

const HEADER: &str = "key\tsource\ttarget\tcontext\tterms\tbuild";

fn sha() -> String {
    "e78a9addacd233158b839065c86acd337e6c669d2fbd80c228e62a8f5990b059".into()
}
fn row(key: &str, source: &str, target: &str) -> String {
    format!("{key}\t{source}\t{target}\t\t\tpasture:{}\n", sha())
}
fn table(rows: &[(&str, &str, &str)]) -> String {
    let mut tsv = format!("{HEADER}\n");
    for (key, source, target) in rows {
        tsv.push_str(&row(key, source, target));
    }
    tsv
}

// Harness VM submits ordinary scene commands; fingerprinting reads real files
// from the same scoped storage used by an installed adapter.
struct HarnessFactory(&'static str);
struct HarnessVm(&'static str, crysirror_runtime::script::ScriptVm);

impl crysirror_core::vm::VmAdapter for HarnessVm {
    fn engine_id(&self) -> &'static str {
        self.0
    }
    fn snapshot_schema(&self) -> u32 {
        self.1.snapshot_schema()
    }
    fn snapshot(&self) -> crysirror_core::Result<Vec<u8>> {
        self.1.snapshot()
    }
    fn restore(&mut self, data: &[u8]) -> crysirror_core::Result<()> {
        self.1.restore(data)
    }
    fn step(
        &mut self,
        host: &mut dyn HostServices,
        input: crysirror_core::service::InputFrame,
        budget: u32,
    ) -> crysirror_core::Result<crysirror_core::vm::VmYield> {
        self.1.step(host, input, budget)
    }
}
impl crysirror_runtime::runtime::VmFactory for HarnessFactory {
    fn create(
        &self,
        id: ClientId,
        _: &crysirror_runtime::model::ClientSpec,
    ) -> anyhow::Result<Box<dyn crysirror_core::vm::VmAdapter>> {
        Ok(Box::new(HarnessVm(
            self.0,
            crysirror_runtime::script::ScriptVm::new(id, vec![])?,
        )))
    }
}
fn runtime(root: &std::path::Path) -> Runtime {
    game_runtime(root, "pasture", &["game.exe"])
}
fn game_runtime(root: &std::path::Path, adapter: &'static str, files: &[&str]) -> Runtime {
    for name in files {
        let path = root.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, name.as_bytes()).unwrap();
    }
    let project = serde_json::from_value(serde_json::json!({
        "schema": 2, "name": "translation override", "content_revision": "1",
        "canvas": [64, 64], "assets": "assets",
        "clients": [{"name":"a","adapter":adapter,"game":"a"},
                    {"name":"b","adapter":"crysirror-script-v1","game":"b"}]
    }))
    .unwrap();
    let mut registry = crysirror_runtime::AdapterRegistry::default();
    registry
        .register(adapter, Arc::new(HarnessFactory(adapter)))
        .unwrap();
    Runtime::with_asset_root(project, root, &root.join("state"), registry).unwrap()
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
        ("pasture:scene#1", "こんにちは", "你好"),
        ("pasture:scene#2", "a\\nb", "甲乙"),
    ]);
    let table = Table::parse(bytes.as_bytes()).unwrap();
    runtime.mount_translation(table).unwrap();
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
        ("pasture:scene#1", "同じ", "一"),
        ("pasture:scene#2", "同じ", "二"),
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
        ("key\tsource\ttarget\n".to_owned(), "header must be"),
        (
            format!("{HEADER}\n{}", row("pasture:a#1", "source", "")),
            "empty target",
        ),
        (
            format!("{HEADER}\n{}", row("plain-key", "source", "target")),
            "has no engine prefix",
        ),
        (
            format!(
                "{HEADER}\n{}",
                row("pasture:a#1", "source", "target")
                    .replace(&format!("pasture:{}", sha()), &format!("other:{}", sha()))
            ),
            "does not name engine",
        ),
        (
            format!(
                "{HEADER}\n{}{}",
                row("pasture:a#1", "s1", "t1"),
                row("pasture:a#2", "s2", "t2").replace(&sha(), &"cd".repeat(32))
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
        ("pasture:scene#1", "covered", "A"),
        ("pasture:scene#2", "gap", "B"),
    ]);
    runtime
        .mount_translation(Table::parse(bytes.as_bytes()).unwrap())
        .unwrap();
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

#[test]
fn install_checks_game_build_and_engine_and_scopes_substitution_to_its_client() {
    let dir = tempfile::tempdir().unwrap();
    let mut rt = runtime(dir.path());
    let bytes = table(&[("pasture:start", "Start", "Translated")]);
    let path = dir.path().join("pc2android-l10n.tsv");
    std::fs::write(&path, &bytes).unwrap();
    rt.install_translation_override(&path).unwrap();
    rt.host
        .submit(ClientId(2), &[text_command(1, "Start", "font", 12)])
        .unwrap();
    assert!(
        rt.host
            .scene
            .visuals()
            .iter()
            .any(|(id, node)| id.client == ClientId(2)
                && matches!(&node.visual, Visual::Text(run) if run.text == "Start"))
    );
    let before = rt.translation_status().unwrap();
    assert_eq!(before.entries, 1);
    assert_eq!(before.matched, 0);
    assert!(
        rt.host
            .submit(ClientId(1), &[text_command(1, "Start", "font", 0)])
            .is_err()
    );
    assert_eq!(rt.translation_status().unwrap(), before);

    std::fs::write(&path, bytes.replace("pasture:", "bishop:")).unwrap();
    assert!(
        rt.install_translation_override(&path)
            .unwrap_err()
            .to_string()
            .contains("no client")
    );
    std::fs::write(&path, bytes).unwrap();
    std::fs::write(dir.path().join("game.exe"), b"another revision").unwrap();
    assert!(
        rt.install_translation_override(&path)
            .unwrap_err()
            .to_string()
            .contains("build mismatch")
    );
    rt.host
        .submit(ClientId(1), &[text_command(1, "Start", "font", 12)])
        .unwrap();
    assert_eq!(visual_text(&rt, 1).as_deref(), Some("Translated"));
}

#[test]
fn fingerprints_match_staging_vectors_for_all_five_adapters() {
    // Expected digests from the staging algorithm with each file containing its relative name.
    let cases: &[(&str, &[&str], &str)] = &[
        (
            "aoi",
            &["b.vfs", "a.vfs"],
            "97a96e2b1fac4b74bff98448af5978257364a480b5522290ed718a3eab311ae1",
        ),
        (
            "artemis",
            &["root.pfs", "root.pfs.000", "root.pfs.001", "root.pfs.002"],
            "24ce9d0810d9f520a5218978420ee9e2be899e498e5a38df7cc58306b4786f19",
        ),
        (
            "bishop",
            &["data/bsxx.dat"],
            "7c249ca1b1369b0e86d6a8630152c6cf555dc197fe1c023046a014349d297452",
        ),
        (
            "pasture",
            &["game.exe"],
            "e78a9addacd233158b839065c86acd337e6c669d2fbd80c228e62a8f5990b059",
        ),
        (
            "srpgstudio",
            &["data.dts"],
            "5c05b6d760f3ec3f9983550a46b485c50cd6a101f889a2dad568e45d65a39f14",
        ),
    ];
    for &(engine, files, digest) in cases {
        let dir = tempfile::tempdir().unwrap();
        let mut rt = game_runtime(dir.path(), engine, files);
        if engine == "aoi" {
            std::fs::create_dir(dir.path().join("ignored.vfs")).unwrap();
        }
        let bytes = format!("{HEADER}\n{engine}:s\tStart\tTranslated\t\t\t{engine}:{digest}\n");
        rt.mount_translation(Table::parse(bytes.as_bytes()).unwrap())
            .unwrap();
    }
}
