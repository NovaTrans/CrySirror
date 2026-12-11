// SPDX-License-Identifier: MPL-2.0
//! pc2android whole-string translation artifacts and source-container fingerprints.
use anyhow::{Context, Result, ensure};
use crysirror_core::{
    path::{Mount, VfsPath},
    service::ClientStorage,
};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
/// The artifact header: the standard table columns plus `build`.
const HEADER: &str = "key\tsource\ttarget\tcontext\tterms\tbuild";
/// One validated override artifact.
#[derive(Debug)]
pub struct Table {
    /// `source -> (key, target)`; a duplicate source is rejected at parse time.
    build: String,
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
        let mut keys = BTreeSet::new();
        let mut rows: BTreeMap<String, (String, String)> = BTreeMap::new();
        for (index, line) in lines.enumerate() {
            let number = index + 2;
            ensure!(
                !line.is_empty(),
                "translation table line {number}: empty row"
            );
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
            ensure!(
                !key.is_empty(),
                "translation table line {number}: empty key"
            );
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
            ensure!(
                !prefix.is_empty(),
                "translation table line {number}: empty engine prefix"
            );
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
            ensure!(
                keys.insert(key.clone()),
                "translation table line {number}: duplicate key {key}"
            );
            rows.insert(source, (key, target));
        }
        Ok(Self {
            build: build.context("translation table has no data rows")?,
            rows,
        })
    }
    pub fn engine(&self) -> &str {
        self.build.split_once(':').expect("validated build").0
    }
    pub fn len(&self) -> usize {
        self.rows.len()
    }
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }
    pub fn lookup(&self, source: &str) -> Option<(&str, &str)> {
        self.rows
            .get(source)
            .map(|(key, target)| (key.as_str(), target.as_str()))
    }
    /// Match the staging tool's extraction identity against the active client's assets.
    pub fn verify(&self, storage: &dyn ClientStorage) -> Result<()> {
        let mut containers: Vec<String> = match self.engine() {
            "aoi" => {
                let mut archives = Vec::new();
                for name in storage.list(Mount::Asset, "")? {
                    if name.ends_with(".vfs")
                        && storage
                            .metadata(Mount::Asset, &name)?
                            .is_some_and(|entry| !entry.is_directory)
                    {
                        archives.push(name);
                    }
                }
                ensure!(
                    !archives.is_empty(),
                    "aoi translation requires root .vfs archives"
                );
                archives
            }
            "artemis" => ["root.pfs", "root.pfs.000", "root.pfs.001", "root.pfs.002"]
                .into_iter()
                .map(str::to_owned)
                .collect(),
            "bishop" => vec!["data/bsxx.dat".into()],
            "pasture" => vec!["game.exe".into()],
            "srpgstudio" => vec!["data.dts".into()],
            other => anyhow::bail!("unsupported translation fingerprint for {other}"),
        };
        containers.sort();
        let mut digest = Sha256::new();
        for name in containers {
            let path = VfsPath::new(Mount::Asset, &name)?;
            let reader = storage
                .open_asset(&path)
                .with_context(|| format!("translation resource {name}"))?;
            let hash = crysirror_resource::checksum::sha256_reader(reader.as_ref(), u64::MAX)
                .with_context(|| format!("translation resource {name}"))?;
            digest.update(name.as_bytes());
            digest.update([0]);
            for byte in hash {
                const HEX: &[u8; 16] = b"0123456789abcdef";
                digest.update([HEX[(byte >> 4) as usize], HEX[(byte & 15) as usize]]);
            }
        }
        let actual = format!("{}:{:x}", self.engine(), digest.finalize());
        ensure!(
            self.build.eq_ignore_ascii_case(&actual),
            "translation build mismatch: table {}, game {actual}",
            self.build
        );
        Ok(())
    }
    /// Read and parse an artifact from disk.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn load(path: &std::path::Path) -> Result<Self> {
        let bytes =
            std::fs::read(path).with_context(|| format!("translation table {}", path.display()))?;
        Self::parse(&bytes)
    }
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
