// SPDX-License-Identifier: MPL-2.0
//! Translation override tables for embedded hosts (`pc2android-l10n.tsv`).
//!
//! The embedded host (`crysirror-desktop/src/app/embedded.rs`, commit
//! 9d2c5b6b) installs an explicit override artifact and reports its
//! counters. The table format and substitution rules were not committed with
//! that host change, so installing an override fails by name instead of
//! running the game untranslated; without an override nothing changes.
use serde::Serialize;
use std::path::Path;

/// Counters of a mounted translation table.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Status {
    /// Rows loaded from the table.
    pub entries: u64,
    /// Source strings replaced so far.
    pub applied: u64,
    /// Source strings looked up without a row.
    pub missing: u64,
}

impl crate::runtime::Runtime {
    /// Mount a translation override table before any VM starts.
    pub fn install_translation_override(&mut self, path: &Path) -> anyhow::Result<()> {
        anyhow::bail!(
            "translation override '{}' requested, but this runtime has no translation table support (format not specified)",
            path.display()
        )
    }
    /// Counters of the mounted table; None while no table is mounted.
    pub fn translation_status(&self) -> Option<Status> {
        None
    }
}
