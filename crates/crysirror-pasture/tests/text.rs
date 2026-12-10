//! Text table tests. Every PE fixture here is synthetic and ASCII-only in
//! source form; the real-binary checks run only when `PASTURE_TITLE_DIR` points
//! at an installation, and they never print segment content.

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

use crysirror_pasture::text::{self, FormatKind, FormatKinds};

const IMAGE_BASE: u32 = 0x400000;
const RDATA_VA: u32 = 0x1000;
const TRSTR_VA: u32 = 0x2000;
const RELOC_VA: u32 = 0x3000;
const RDATA_RAW: usize = 0x200;
const TRSTR_RAW: usize = 0x400;
const RELOC_RAW: usize = 0x500;
const RDATA_SIZE: usize = 0x200;
const TRSTR_SIZE: usize = 0x100;
const RELOC_SIZE: usize = 0x10;

/// Build a PE32 image whose `.rdata` carries `content`; `.trstr` is zero-filled
/// and `.reloc` holds no entries.
fn pe_with_rdata(content: &[u8]) -> Vec<u8> {
    assert!(content.len() <= RDATA_SIZE);
    let mut image = vec![0u8; RELOC_RAW + RELOC_SIZE];
    image[..2].copy_from_slice(b"MZ");
    image[0x3c..0x40].copy_from_slice(&0x80u32.to_le_bytes());

    let pe = 0x80usize;
    image[pe..pe + 4].copy_from_slice(b"PE\0\0");
    image[pe + 4..pe + 6].copy_from_slice(&0x14cu16.to_le_bytes());
    image[pe + 6..pe + 8].copy_from_slice(&3u16.to_le_bytes());
    image[pe + 20..pe + 22].copy_from_slice(&0xe0u16.to_le_bytes());

    let optional = pe + 24;
    image[optional..optional + 2].copy_from_slice(&0x10bu16.to_le_bytes());
    image[optional + 28..optional + 32].copy_from_slice(&IMAGE_BASE.to_le_bytes());

    let table = optional + 0xe0;
    write_section(
        &mut image[table..table + 40],
        b".rdata",
        RDATA_VA,
        RDATA_SIZE,
        RDATA_RAW,
    );
    write_section(
        &mut image[table + 40..table + 80],
        b".trstr",
        TRSTR_VA,
        TRSTR_SIZE,
        TRSTR_RAW,
    );
    write_section(
        &mut image[table + 80..table + 120],
        b".reloc",
        RELOC_VA,
        RELOC_SIZE,
        RELOC_RAW,
    );

    image[RDATA_RAW..RDATA_RAW + content.len()].copy_from_slice(content);
    image
}

fn write_section(header: &mut [u8], name: &[u8], va: u32, raw_size: usize, raw_offset: usize) {
    header[..name.len()].copy_from_slice(name);
    header[8..12].copy_from_slice(&(raw_size as u32).to_le_bytes());
    header[12..16].copy_from_slice(&va.to_le_bytes());
    header[16..20].copy_from_slice(&(raw_size as u32).to_le_bytes());
    header[20..24].copy_from_slice(&(raw_offset as u32).to_le_bytes());
    header[36..40].copy_from_slice(&0x4000_0040u32.to_le_bytes());
}

/// Append one NUL-terminated UTF-16LE segment and return its RVA-derived id.
fn push_segment(content: &mut Vec<u8>, segment: &str) -> u32 {
    let id = RDATA_VA + content.len() as u32;
    for unit in segment.encode_utf16() {
        content.extend_from_slice(&unit.to_le_bytes());
    }
    content.extend_from_slice(&[0, 0]);
    id
}

#[test]
fn test_scan_pool_builds_table_from_synthetic_utf16() {
    let mut content = Vec::new();
    let kana = push_segment(&mut content, "\u{3042}\u{3044}\u{3046}");
    let formatted = push_segment(&mut content, "\u{5024} %s %d");
    let ideographs = push_segment(&mut content, "\u{6f22}\u{5b57}");
    // A run that opens on a fresh boundary but carries a control unit must be
    // rejected without letting its tail open a segment of its own.
    content.extend_from_slice(&[0x42, 0x30, 0x01, 0x00, 0x44, 0x30, 0x00, 0x00]);

    let image = pe_with_rdata(&content);
    let table = text::scan_pool(&image).expect("synthetic image must scan");

    assert_eq!(table.len(), 3);
    let ids: Vec<u32> = table.iter().map(|segment| segment.id()).collect();
    assert_eq!(ids, vec![kana, formatted, ideographs]);
    assert_eq!(kana, 0x1000);
    assert_eq!(formatted, 0x1008);
    assert_eq!(ideographs, 0x1018);

    let kana_segment = table.get(kana).expect("kana segment resolves by id");
    assert_eq!(kana_segment.text(), "\u{3042}\u{3044}\u{3046}");
    assert_eq!(kana_segment.section(), ".rdata");
    assert!(kana_segment.has_kana());

    let formatted_segment = table.get(formatted).expect("formatted segment resolves");
    assert_eq!(
        formatted_segment.format_kinds(),
        FormatKinds { s: true, d: true }
    );
    assert!(!formatted_segment.has_kana());

    let ideograph_segment = table.get(ideographs).expect("ideograph segment resolves");
    assert_eq!(ideograph_segment.chars(), 2);
    assert_eq!(ideograph_segment.format_kinds(), FormatKinds::default());

    assert_eq!(table.format_kinds(kana), Some(FormatKinds::default()));
    assert_eq!(table.format_kinds(0xdead), None);
    assert!(table.get(0xdead).is_none());
    assert_eq!(table.kana_segments(), 1);
    assert_eq!(table.format_segments(FormatKind::S), 1);
    assert_eq!(table.format_segments(FormatKind::D), 1);
    assert_eq!(table.total_chars(), 12);
    // The synthetic `.reloc` holds no HIGHLOW entries.
    assert_eq!(table.pointer_referenced(), 0);
}

#[test]
fn test_scan_pool_rescan_is_deterministic() {
    let mut content = Vec::new();
    push_segment(&mut content, "\u{3042}\u{3044}\u{3046}");
    push_segment(&mut content, "\u{5024} %s %d");
    content.extend_from_slice(&[0x42, 0x30, 0x01, 0x00, 0x44, 0x30, 0x00, 0x00]);
    let image = pe_with_rdata(&content);

    let first = text::scan_pool(&image).expect("first scan succeeds");
    let second = text::scan_pool(&image).expect("second scan succeeds");
    let digest = |table: &text::TextTable| {
        table
            .iter()
            .map(|segment| {
                (
                    segment.id(),
                    segment.section(),
                    segment.text().to_string(),
                    segment.format_kinds(),
                    segment.has_kana(),
                )
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(digest(&first), digest(&second));
    assert_eq!(first.len(), second.len());
}

#[test]
fn test_verify_pool_identity_rejects_other_digest() {
    let foreign = b"not the profile build";
    let error = text::verify_pool_identity(foreign)
        .expect_err("a foreign digest must not verify")
        .to_string();
    assert!(error.contains("SHA-256"), "unexpected error: {error}");
    assert!(
        error.contains(text::TITLE_PROFILE),
        "the implemented title archive is reported: {error}"
    );
    assert!(
        error.contains(&text::PROFILE_EXE_SHA256[..8]),
        "the expected digest prefix must be reported: {error}"
    );
    let measured = text::exe_sha256(foreign);
    assert!(
        error.contains(&measured[..8]),
        "the measured digest prefix must be reported: {error}"
    );

    // A build with the profile's section layout is still foreign: the digest,
    // not the layout, decides identity, and the failure names the build.
    let mut content = Vec::new();
    push_segment(&mut content, "\u{3042}\u{3044}\u{3046}");
    let image = pe_with_rdata(&content);
    assert_eq!(
        text::scan_pool(&image)
            .expect("the profile layout scans")
            .len(),
        1,
        "the fixture must present a scanable pool"
    );
    let error = text::verify_pool_identity(&image)
        .expect_err("a layout match with another digest must not verify")
        .to_string();
    assert!(error.contains("SHA-256"), "unexpected error: {error}");
    assert!(
        error.contains(&text::PROFILE_EXE_SHA256[..8]),
        "the expected digest prefix must be reported: {error}"
    );
    let measured = text::exe_sha256(&image);
    assert!(
        error.contains(&measured[..8]),
        "the measured digest prefix must be reported: {error}"
    );
}

#[test]
fn test_extract_requires_game_dir_env() {
    let error = text::require_game_dir(None)
        .expect_err("an unset variable must fail by name")
        .to_string();
    assert!(
        error.contains("PASTURE_TITLE_DIR"),
        "unexpected error: {error}"
    );

    let absent =
        std::env::temp_dir().join(format!("crysirror-pasture-absent-{}", std::process::id()));
    assert!(!absent.exists(), "fixture path unexpectedly exists");
    let error = text::require_game_dir(Some(OsString::from(&absent)))
        .expect_err("a non-directory must fail by name")
        .to_string();
    assert!(
        error.contains("PASTURE_TITLE_DIR"),
        "unexpected error: {error}"
    );
}

#[test]
fn test_sources_embed_no_game_text() {
    let sources = source_files();
    assert!(sources.len() >= 10, "source walk found too few files");

    // The pool is rebuilt from `game.exe` at run time, so any kana or ideograph
    // literal in a source file is Japanese text that leaked into the
    // repository. Fixtures spell such units as `\u{...}` escapes.
    let literals = japanese_literals(&sources);
    assert!(
        literals.is_empty(),
        "repository sources embed kana/ideographs: {literals:?}"
    );

    match std::env::var_os("PASTURE_TITLE_DIR") {
        Some(dir) => {
            let table = scan_real_pool(Path::new(&dir));
            let needles: Vec<String> = table
                .iter()
                .filter(|segment| segment.chars() >= 4)
                .map(|segment| segment.text().to_string())
                .collect();
            assert!(!needles.is_empty(), "the real pool must yield needles");
            let hits = embedded_segments(&sources, &needles);
            assert!(
                hits.is_empty(),
                "repository sources embed game text: {hits:?}"
            );
        }
        None => {
            // Without the sample, prove the scanner itself catches an embedded
            // segment using a synthetic placeholder sequence.
            let needle = "\u{3042}\u{3044}\u{3046}\u{3048}".to_string();
            assert!(
                embedded_segments(&sources, std::slice::from_ref(&needle)).is_empty(),
                "the synthetic placeholder leaked into the crate sources"
            );
            let planted = [("planted".to_string(), format!("// {needle}\n"))];
            assert_eq!(
                embedded_segments(&planted, std::slice::from_ref(&needle)).len(),
                1,
                "the scanner must flag an embedded pool segment"
            );
        }
    }
}

#[test]
fn test_scan_pool_real_exe_matches_probe_counts() {
    let Some(dir) = std::env::var_os("PASTURE_TITLE_DIR") else {
        eprintln!("skipping: PASTURE_TITLE_DIR is not set");
        return;
    };
    let table = scan_real_pool(Path::new(&dir));

    assert_eq!(table.len(), 3642);
    assert_eq!(table.total_chars(), 51997);
    assert_eq!(table.kana_segments(), 226);
    assert_eq!(table.format_segments(FormatKind::S), 21);
    assert_eq!(table.format_segments(FormatKind::D), 11);
    assert_eq!(table.pointer_referenced(), 3422);
    assert_eq!(
        table
            .iter()
            .filter(|segment| segment.section() == ".trstr")
            .count(),
        97
    );
    let kana_chars: usize = table
        .iter()
        .filter(|segment| segment.has_kana())
        .map(|segment| segment.chars())
        .sum();
    assert_eq!(kana_chars, 1621);
    let trstr_chars: usize = table
        .iter()
        .filter(|segment| segment.section() == ".trstr")
        .map(|segment| segment.chars())
        .sum();
    assert_eq!(trstr_chars, 1396);
    // The census premise behind layout-driven wrapping: the pool has no
    // control units and no embedded newlines.
    assert!(
        table
            .iter()
            .all(|segment| !segment.text().chars().any(|c| (c as u32) < 0x20)),
        "pool segments must carry no control characters"
    );
    for segment in table.iter() {
        let resolved = table.get(segment.id()).expect("every id resolves");
        assert_eq!(resolved.id(), segment.id());
    }
}

fn scan_real_pool(dir: &Path) -> text::TextTable {
    let exe_path = dir.join("game.exe");
    let bytes =
        fs::read(&exe_path).unwrap_or_else(|error| panic!("read {}: {error}", exe_path.display()));
    text::verify_pool_identity(&bytes).expect("the sample must match the profile digest");
    text::scan_pool(&bytes).expect("the sample must scan")
}

fn source_files() -> Vec<(String, String)> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    for subdirectory in ["src", "tests", "examples"] {
        collect_rust_sources(&root.join(subdirectory), &mut files);
    }
    files
}

fn collect_rust_sources(dir: &Path, out: &mut Vec<(String, String)>) {
    let entries =
        fs::read_dir(dir).unwrap_or_else(|error| panic!("read {}: {error}", dir.display()));
    let mut paths: Vec<PathBuf> = entries
        .map(|entry| entry.expect("directory entry").path())
        .collect();
    paths.sort();
    for path in paths {
        if path.is_dir() {
            collect_rust_sources(&path, out);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            let content = fs::read_to_string(&path)
                .unwrap_or_else(|error| panic!("read {}: {error}", path.display()));
            out.push((path.display().to_string(), content));
        }
    }
}

fn japanese_literals(sources: &[(String, String)]) -> Vec<String> {
    let mut hits = Vec::new();
    for (path, content) in sources {
        let literals = content
            .chars()
            .filter(|character| {
                matches!(
                    *character as u32,
                    0x3041..=0x30ff | 0x3400..=0x4dbf | 0x4e00..=0x9fff
                )
            })
            .count();
        if literals > 0 {
            hits.push(format!("{path} carries {literals} kana/ideograph literals"));
        }
    }
    hits
}

fn embedded_segments(sources: &[(String, String)], needles: &[String]) -> Vec<String> {
    let mut hits = Vec::new();
    for (path, content) in sources {
        for needle in needles {
            if content.contains(needle.as_str()) {
                hits.push(format!(
                    "{path} embeds a {}-character pool segment",
                    needle.chars().count()
                ));
            }
        }
    }
    hits
}
