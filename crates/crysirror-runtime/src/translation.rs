// SPDX-License-Identifier: MPL-2.0
//! Client-scoped presentation of validated whole-string translations (ADR 0106).
use crysirror_core::state::{ClientId, Command, Visual};
pub use crysirror_translation::override_table::Table;
use serde::Serialize;
use std::collections::BTreeSet;

/// Machine-readable counters published as the host `Status.translation`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Status {
    /// Number of loaded source strings.
    pub entries: u64,
    /// Applied and missing retain the embedded host's original status fields.
    pub applied: u64,
    pub missing: u64,
    /// Submitted text runs whose whole text was replaced by the table.
    pub matched: u64,
    /// Submitted text runs whose whole text was not in the table.
    pub missed: u64,
    /// Glyphs the run's font does not prove coverage for, summed over
    /// replaced targets.
    pub missing_glyphs: u64,
}

pub(crate) struct Override {
    pub client: ClientId,
    table: Table,
    status: Status,
    logged: BTreeSet<String>,
}

impl Override {
    pub fn new(client: ClientId, table: Table) -> Self {
        Self {
            client,
            table,
            status: Status::default(),
            logged: BTreeSet::new(),
        }
    }
    pub fn status(&self) -> Status {
        Status {
            entries: self.table.len() as u64,
            applied: self.status.matched,
            missing: self.status.missed,
            ..self.status
        }
    }

    pub fn apply(&self, commands: &[Command]) -> Vec<Command> {
        let mut out = commands.to_vec();
        for command in &mut out {
            if let Command::PutVisual { node, .. } = command
                && let Visual::Text(run) = &mut node.visual
                && let Some((_, target)) = self.table.lookup(&run.text)
            {
                run.text = target.to_owned();
            }
        }
        out
    }

    pub fn record(&mut self, text: &crysirror_text::TextSystem, original: &[Command]) {
        let scoped = text.for_client(self.client);
        for command in original {
            let Command::PutVisual { node, .. } = command else {
                continue;
            };
            let Visual::Text(run) = &node.visual else {
                continue;
            };
            let Some((key, target)) = self.table.lookup(&run.text) else {
                self.status.missed = self.status.missed.saturating_add(1);
                continue;
            };
            self.status.matched = self.status.matched.saturating_add(1);
            self.status.missing_glyphs = self
                .status
                .missing_glyphs
                .saturating_add(missing_glyphs(&scoped, &run.font, target));
            if self.logged.len() < 1024 && !self.logged.contains(key) {
                self.logged.insert(key.to_owned());
                log::info!("translation: matched {key}");
            }
        }
    }
}
/// Glyph occurrences in `target` that `font` does not prove it covers.
/// A face that cannot answer counts as uncovered: an unverifiable glyph counts as missing.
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
