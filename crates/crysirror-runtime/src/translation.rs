// SPDX-License-Identifier: MPL-2.0
//! Host-mounted translation override for submitted text runs.
//!
//! ADR 0105 tracks this mechanism as
//! `SATD-crysirror-runtime-translation-override` (see `SATD.md`). A host may
//! mount `pc2android-l10n.tsv` — the standard localization table columns plus
//! a `build` column, UTF-8, no JSON. `SharedHost::submit` calls
//! [`Override::apply`] before the command batch reaches the scene, replacing
//! whole `TextRun.text` values by exact match. Unmatched text keeps the
//! original string and is only counted; fonts, sizes, bounds, colors and
//! layout profiles are never modified.
use anyhow::{Context, Result, ensure};
use crysirror_core::state::{ClientId, Command, Visual, VisualNode};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

/// The artifact header: the standard table columns plus `build`.
const HEADER: &str = "key\tsource\ttarget\tcontext\tterms\tbuild";
/// At most this many distinct keys log a first-match line.
const LOG_BUDGET: usize = 1024;

/// Machine-readable counters published as the host `Status.translation`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Status {
    /// Submitted text runs whose whole text was replaced by the table.
    pub matched: u64,
    /// Submitted text runs whose whole text was not in the table.
    pub missed: u64,
    /// Glyphs the run's font does not prove coverage for, summed over
    /// replaced targets. A non-zero value marks the rendered string red.
    pub missing_glyphs: u64,
}

/// One validated override artifact.
#[derive(Debug)]
pub struct Table {
    /// `source -> (key, target)`; a duplicate source is rejected at parse time.
    /// The engine prefix and the single `build` value are checked while
    /// parsing; they are not needed for exact-source lookup afterwards.
    rows: BTreeMap<String, (String, String)>,
}

impl Table {
    /// Parse and validate an override artifact. Every violation fails by name
    /// here; the runtime never starts with a partially valid table.
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let text = std::str::from_utf8(bytes).context("translation table is not UTF-8")?;
        // A single trailing newline is the normal row terminator, not a row.
        let text = text.strip_suffix('\n').unwrap_or(text);
        let mut lines = text
            .split('\n')
            .map(|line| line.strip_suffix('\r').unwrap_or(line));
        let header = lines.next().context("translation table is empty")?;
        ensure!(
            header == HEADER,
            "translation table header must be '{HEADER}', found '{header}'"
        );
        let mut engine: Option<String> = None;
        let mut build: Option<String> = None;
        let mut rows: BTreeMap<String, (String, String)> = BTreeMap::new();
        for (index, line) in lines.enumerate() {
            let number = index + 2;
            ensure!(!line.is_empty(), "translation table line {number}: empty row");
            let cells: Vec<&str> = line.split('\t').collect();
            ensure!(
                cells.len() == 6,
                "translation table line {number}: expected 6 columns, found {}",
                cells.len()
            );
            let key = unescape(cells[0]);
            let source = unescape(cells[1]);
            let target = unescape(cells[2]);
            let row_build = unescape(cells[5]);
            ensure!(!key.is_empty(), "translation table line {number}: empty key");
            ensure!(
                !source.is_empty(),
                "translation table line {number}: empty source"
            );
            ensure!(
                !target.is_empty(),
                "translation table line {number}: empty target"
            );
            let (prefix, _) = key.split_once(':').with_context(|| {
                format!("translation table line {number}: key '{key}' has no engine prefix")
            })?;
            ensure!(!prefix.is_empty(), "translation table line {number}: empty engine prefix");
            match &engine {
                Some(seen) => ensure!(
                    prefix == seen,
                    "translation table line {number}: key prefix '{prefix}' differs from '{seen}'"
                ),
                None => engine = Some(prefix.to_owned()),
            }
            let (build_engine, digest) = row_build.split_once(':').with_context(|| {
                format!(
                    "translation table line {number}: build '{row_build}' is not '<engine>:<sha256>'"
                )
            })?;
            ensure!(
                build_engine == prefix,
                "translation table line {number}: build '{row_build}' does not name engine '{prefix}'"
            );
            ensure!(
                digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit()),
                "translation table line {number}: build '{row_build}' digest is not sha256 hex"
            );
            match &build {
                Some(seen) => ensure!(
                    row_build == *seen,
                    "translation table line {number}: build '{row_build}' differs from '{seen}' (single build required)"
                ),
                None => build = Some(row_build),
            }
            ensure!(
                !rows.contains_key(&source),
                "translation table line {number}: duplicate source '{source}'"
            );
            rows.insert(source, (key, target));
        }
        ensure!(
            engine.is_some() && build.is_some(),
            "translation table has no data rows"
        );
        Ok(Self { rows })
    }
    /// Read and parse an artifact from disk.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn load(path: &std::path::Path) -> Result<Self> {
        let bytes = std::fs::read(path)
            .with_context(|| format!("translation table {}", path.display()))?;
        Self::parse(&bytes)
    }
}

/// A mounted table plus its run-time counters.
pub struct Override {
    table: Table,
    matched: u64,
    missed: u64,
    missing_glyphs: u64,
    /// Keys already logged; bounded so a large table cannot flood the log.
    logged: BTreeSet<String>,
}

impl Override {
    pub fn new(table: Table) -> Self {
        Self {
            table,
            matched: 0,
            missed: 0,
            missing_glyphs: 0,
            logged: BTreeSet::new(),
        }
    }
    pub fn status(&self) -> Status {
        Status {
            matched: self.matched,
            missed: self.missed,
            missing_glyphs: self.missing_glyphs,
        }
    }
    /// Replace whole `TextRun.text` values. Exact whole-string matches only:
    /// no substring, template or regex matching, and no font/size/bounds/
    /// color/layout_profile change.
    pub fn apply(
        &mut self,
        text: &crysirror_text::TextSystem,
        client: ClientId,
        commands: &[Command],
    ) -> Vec<Command> {
        let scoped = text.for_client(client);
        commands
            .iter()
            .map(|command| {
                let Command::PutVisual { id, node } = command else {
                    return command.clone();
                };
                let Visual::Text(run) = &node.visual else {
                    return command.clone();
                };
                let Some((key, target)) = self.table.rows.get(&run.text).cloned() else {
                    self.missed = self.missed.saturating_add(1);
                    return command.clone();
                };
                self.matched = self.matched.saturating_add(1);
                self.note_match(&key);
                self.missing_glyphs = self
                    .missing_glyphs
                    .saturating_add(missing_glyphs(&scoped, &run.font, &target));
                let mut run = run.clone();
                run.text = target;
                Command::PutVisual {
                    id: *id,
                    node: VisualNode {
                        z: node.z,
                        visual: Visual::Text(run),
                    },
                }
            })
            .collect()
    }
    /// One log line per key, bounded by [`LOG_BUDGET`]. Misses are only
    /// counted, never logged per run.
    fn note_match(&mut self, key: &str) {
        if self.logged.len() < LOG_BUDGET && self.logged.insert(key.to_owned()) {
            log::info!("translation: matched {key}");
        }
    }
}

/// Glyph occurrences in `target` that `font` does not prove it covers.
/// A face that cannot answer counts as uncovered: an unverifiable glyph is
/// red, not assumed present.
fn missing_glyphs(text: &crysirror_text::TextSystem, font: &str, target: &str) -> u64 {
    let mut missing = 0u64;
    for character in target.chars() {
        if character.is_control() || character.is_whitespace() {
            continue;
        }
        match text.glyph_id(font, character) {
            Ok(0) | Err(_) => missing = missing.saturating_add(1),
            Ok(_) => {}
        }
    }
    missing
}

/// Undo `localization_table._escape`: `\\`, `\t`, `\r`, `\n`; any other
/// backslash sequence is preserved verbatim.
fn unescape(cell: &str) -> String {
    let mut output = String::with_capacity(cell.len());
    let mut chars = cell.chars();
    while let Some(character) = chars.next() {
        if character != '\\' {
            output.push(character);
            continue;
        }
        match chars.next() {
            Some('t') => output.push('\t'),
            Some('r') => output.push('\r'),
            Some('n') => output.push('\n'),
            Some('\\') => output.push('\\'),
            Some(other) => {
                output.push('\\');
                output.push(other);
            }
            None => output.push('\\'),
        }
    }
    output
}
