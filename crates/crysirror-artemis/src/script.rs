//! Artemis script containers: Lua 5.1 source, `.iet` tag text and `.asb` tokens.
//!
//! The `.asb` read rules and the `.iet` tag grammar are ported from
//! VNTranslationTools `VNTextPatch.Shared/Scripts/Artemis/{ArtemisAsbScript,ArtemisTxtScript}.cs`
//! at commit 36fbe909d02f2e9bb187443e03e2df595f56bfec (MIT). The licence text
//! and both source URLs live in `script.LICENSE` next to this file.
//!
//! This layer parses containers only. Lua source (`.ast`, `.lua`, `.ipt`) is
//! handed to the shared `crysirror-lua` crate as the original bytes under the
//! dialect the VM was built with; no syntax is re-parsed, rewritten or
//! re-interpreted here.

use anyhow::{bail, Context, Result};
use crysirror_lua::{Lua, Value};

/// One entry of a native tag stream produced by `.iet` or `.asb`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    /// Source line for `.iet` tags and `.asb` commands; `None` where the
    /// container records none (`.asb` labels).
    pub line: Option<u32>,
    /// Container name, carried per item so a failure can name its origin
    /// without threading the file name through every caller.
    pub source: String,
    pub kind: ItemKind,
}

/// What an [`Item`] holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ItemKind {
    /// `*name` (`.iet`) or a type-1 record (`.asb`).
    Label(String),
    /// `[name attr=value …]` (`.iet`) or a type-0 record (`.asb`). An
    /// attribute written as a bare word (`[loading off]`) has `None` as its
    /// value; values are kept byte-for-byte, escapes included.
    Tag {
        name: String,
        attrs: Vec<(String, Option<String>)>,
    },
    /// `[lua] … [/lua]` block: the bytes between the markers, verbatim.
    Lua(Vec<u8>),
}

/// A parsed Artemis script container.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Script {
    /// Lua 5.1 source, unchanged.
    Lua { name: String, source: Vec<u8> },
    /// `.iet` tag stream.
    Tags(Vec<Item>),
    /// `.asb` binary token stream.
    Asb(Vec<Item>),
}

/// Parse `bytes` according to the extension of `name`.
///
/// `.ast`/`.lua`/`.ipt` are Lua 5.1 source and pass through untouched;
/// `.iet` and `.asb` become the same [`Item`] stream so one native
/// dispatcher drives both containers.
pub fn parse(name: &str, bytes: &[u8]) -> Result<Script> {
    let ext = name.rsplit_once('.').map(|(_, ext)| ext.to_ascii_lowercase());
    match ext.as_deref() {
        Some("ast" | "lua" | "ipt") => Ok(Script::Lua {
            name: name.to_string(),
            source: bytes.to_vec(),
        }),
        Some("iet") => Ok(Script::Tags(parse_iet(name, bytes)?)),
        Some("asb") => Ok(Script::Asb(parse_asb(name, bytes)?)),
        Some(other) => bail!("{name}: no Artemis script parser for extension '.{other}'"),
        None => bail!("{name}: no Artemis script parser for a name without an extension"),
    }
}

impl Script {
    /// Load this script into the shared Lua VM under its own chunkname.
    ///
    /// Source goes to `Lua::compile` in the VM's dialect; a `\x1b` first byte
    /// selects the shared binary-chunk loader instead. A rejection is
    /// returned as-is: nothing is retried in another dialect.
    pub fn compile_on(&self, lua: &mut Lua) -> Result<Value> {
        match self {
            Script::Lua { name, source } => {
                let loaded = if source.first() == Some(&0x1b) {
                    lua.load_any(source, name)
                } else {
                    lua.compile(source, name)
                };
                loaded.with_context(|| format!("{name}: shared Lua rejected the script"))
            }
            Script::Tags(_) => bail!("tag stream is not Lua source"),
            Script::Asb(_) => bail!("asb stream is not Lua source"),
        }
    }
}

// ---- .iet ------------------------------------------------------------------

/// `.iet` text: labels, tags and `[lua]` blocks, one item per tag.
///
/// Lines are classified after dropping one trailing `\r`; a line whose first
/// non-space bytes are `//` is a comment (mid-line text is never stripped, so
/// a `//` inside a quoted attribute stays data). `[lua]` blocks keep their
/// interior bytes verbatim, `\r\n` included. A non-blank line is either a
/// label or a run of `[tag …]` groups; anything else fails visibly, because an
/// `.iet` stream carries no free text (the real `system/first.iet` has none).
fn parse_iet(name: &str, bytes: &[u8]) -> Result<Vec<Item>> {
    let text = std::str::from_utf8(bytes).with_context(|| format!("{name}: .iet is not UTF-8"))?;
    let lines: Vec<&str> = text.split('\n').collect();
    let mut items = Vec::new();
    let mut index = 0;
    while index < lines.len() {
        let line_no = index as u32 + 1;
        let line = lines[index].strip_suffix('\r').unwrap_or(lines[index]);
        let body = line.trim_start();
        if body.is_empty() || body.starts_with("//") {
            index += 1;
            continue;
        }
        if let Some(label) = body.strip_prefix('*') {
            let label = label.trim();
            if label.is_empty() {
                bail!("{name}:{line_no}: empty label");
            }
            items.push(Item {
                line: Some(line_no),
                source: name.to_string(),
                kind: ItemKind::Label(label.to_string()),
            });
            index += 1;
            continue;
        }
        if !body.starts_with('[') {
            bail!("{name}:{line_no}: text outside a tag: {body}");
        }
        let groups = parse_groups(name, line_no, body)?;
        if groups.iter().any(|(group, _)| group == "/lua") {
            bail!("{name}:{line_no}: [/lua] without an open [lua] block");
        }
        if let Some((_, attrs)) = groups.iter().find(|(group, _)| group == "lua") {
            if groups.len() != 1 {
                bail!("{name}:{line_no}: [lua] must be the only tag on its line");
            }
            if !attrs.is_empty() {
                bail!("{name}:{line_no}: [lua] takes no attributes");
            }
            let opened = line_no;
            index += 1;
            let mut block = Vec::new();
            let mut closed = false;
            while index < lines.len() {
                let raw = lines[index];
                let body = raw.strip_suffix('\r').unwrap_or(raw);
                if body.trim_start() == "[/lua]" {
                    closed = true;
                    index += 1;
                    break;
                }
                block.extend_from_slice(raw.as_bytes());
                block.push(b'\n');
                index += 1;
            }
            if !closed {
                bail!("{name}:{opened}: [lua] block is not closed by [/lua]");
            }
            items.push(Item {
                line: Some(opened),
                source: name.to_string(),
                kind: ItemKind::Lua(block),
            });
            continue;
        }
        for (group, attrs) in groups {
            items.push(Item {
                line: Some(line_no),
                source: name.to_string(),
                kind: ItemKind::Tag {
                    name: group,
                    attrs,
                },
            });
        }
        index += 1;
    }
    Ok(items)
}

/// Split one line into `[command arg…]` groups.
///
/// Grammar (VNTranslationTools `ArtemisTxtScript.CommandRegex`): a command
/// name excludes `]`, `'` and whitespace; each attribute is a name excluding
/// `]`, `=` and whitespace, optionally `= value` with whitespace around `=`;
/// a value is `"…"` or `'…'` (a backslash escapes the next byte, kept raw) or
/// a bare run excluding `]`, `"`, `'` and whitespace.
fn parse_groups(
    name: &str,
    line_no: u32,
    line: &str,
) -> Result<Vec<(String, Vec<(String, Option<String>)>)>> {
    let bytes = line.as_bytes();
    let mut at = 0;
    let mut groups = Vec::new();
    while at < bytes.len() {
        while at < bytes.len() && matches!(bytes[at], b' ' | b'\t') {
            at += 1;
        }
        if at == bytes.len() {
            break;
        }
        if bytes[at] != b'[' {
            bail!("{name}:{line_no}: unexpected text after a tag: {}", &line[at..]);
        }
        at += 1;
        let start = at;
        while at < bytes.len() && !matches!(bytes[at], b']' | b'\'' | b' ' | b'\t') {
            at += 1;
        }
        if at == start {
            bail!("{name}:{line_no}: empty tag name");
        }
        let command = line[start..at].to_string();
        let mut attrs = Vec::new();
        loop {
            while at < bytes.len() && matches!(bytes[at], b' ' | b'\t') {
                at += 1;
            }
            if at == bytes.len() {
                bail!("{name}:{line_no}: tag [{command}] is not closed by ']'");
            }
            if bytes[at] == b']' {
                at += 1;
                break;
            }
            let key_start = at;
            while at < bytes.len() && !matches!(bytes[at], b']' | b'=' | b' ' | b'\t') {
                at += 1;
            }
            if at == key_start {
                bail!(
                    "{name}:{line_no}: tag [{command}] has an empty attribute name near {:?}",
                    &line[at..]
                );
            }
            let key = line[key_start..at].to_string();
            while at < bytes.len() && matches!(bytes[at], b' ' | b'\t') {
                at += 1;
            }
            if at < bytes.len() && bytes[at] == b'=' {
                at += 1;
                while at < bytes.len() && matches!(bytes[at], b' ' | b'\t') {
                    at += 1;
                }
                if at == bytes.len() {
                    bail!("{name}:{line_no}: tag [{command}] attribute '{key}' has no value");
                }
                let value = match bytes[at] {
                    quote @ (b'"' | b'\'') => {
                        at += 1;
                        let value_start = at;
                        while at < bytes.len() && bytes[at] != quote {
                            if bytes[at] == b'\\' && at + 1 < bytes.len() {
                                at += 2;
                            } else {
                                at += 1;
                            }
                        }
                        if at == bytes.len() {
                            bail!("{name}:{line_no}: tag [{command}] attribute '{key}' has no closing quote");
                        }
                        let value = line[value_start..at].to_string();
                        at += 1;
                        value
                    }
                    _ => {
                        let value_start = at;
                        while at < bytes.len()
                            && !matches!(bytes[at], b']' | b' ' | b'\t' | b'"' | b'\'')
                        {
                            at += 1;
                        }
                        line[value_start..at].to_string()
                    }
                };
                attrs.push((key, Some(value)));
            } else {
                attrs.push((key, None));
            }
        }
        groups.push((command, attrs));
    }
    Ok(groups)
}

// ---- .asb ------------------------------------------------------------------

/// `.asb` binary tokens (VNTranslationTools `ArtemisAsbScript.ReadFile`).
///
/// Header `ASB\0\0` + i32 item count; item = i32 type, where type 0 is a
/// command (name, i32 line number, i32 attribute count, name/value string
/// pairs) and type 1 is a label (name). Every string is i32 byte length +
/// UTF-8 payload + NUL. An unknown type, a string whose length does not reach
/// its NUL, and bytes left after the last item all fail visibly.
fn parse_asb(name: &str, bytes: &[u8]) -> Result<Vec<Item>> {
    if bytes.len() < 9 || &bytes[..5] != b"ASB\0\0" {
        bail!(
            "{name}: not an ASB container ({} bytes; want the 'ASB\\0\\0' header and an item count)",
            bytes.len()
        );
    }
    let mut cursor = Cursor {
        name,
        bytes,
        at: 5,
    };
    let count = cursor.i32("item count")?;
    if count < 0 {
        bail!("{name}: negative ASB item count {count}");
    }
    let mut items = Vec::new();
    for index in 0..count {
        let kind = cursor
            .i32("item type")
            .with_context(|| format!("{name}: item {index}"))?;
        match kind {
            0 => {
                let command = cursor.string(index)?;
                let line = cursor.i32("line number")?;
                let attr_count = cursor.i32("attribute count")?;
                if attr_count < 0 {
                    bail!("{name}: item {index} ({command}): negative attribute count {attr_count}");
                }
                let mut attrs = Vec::new();
                for _ in 0..attr_count {
                    let key = cursor.string(index)?;
                    let value = cursor.string(index)?;
                    attrs.push((key, Some(value)));
                }
                items.push(Item {
                    line: (line >= 0).then_some(line as u32),
                    source: name.to_string(),
                    kind: ItemKind::Tag {
                        name: command,
                        attrs,
                    },
                });
            }
            1 => {
                let label = cursor.string(index)?;
                items.push(Item {
                    line: None,
                    source: name.to_string(),
                    kind: ItemKind::Label(label),
                });
            }
            other => bail!(
                "{name}: item {index}: unknown ASB item type {other} (want 0 command or 1 label)"
            ),
        }
    }
    if cursor.at != bytes.len() {
        bail!(
            "{name}: {} trailing byte(s) after {count} items",
            bytes.len() - cursor.at
        );
    }
    Ok(items)
}

struct Cursor<'a> {
    name: &'a str,
    bytes: &'a [u8],
    at: usize,
}

impl Cursor<'_> {
    fn i32(&mut self, what: &str) -> Result<i32> {
        let raw = self.bytes.get(self.at..self.at + 4).with_context(|| {
            format!(
                "{}: truncated {what} at 0x{:x} ({} bytes)",
                self.name,
                self.at,
                self.bytes.len()
            )
        })?;
        self.at += 4;
        Ok(i32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]))
    }

    fn string(&mut self, index: i32) -> Result<String> {
        let length = self.i32("string length")?;
        if length < 0 {
            bail!("{}: item {index}: negative string length {length}", self.name);
        }
        let length = length as usize;
        let end = self.at + length;
        let body = self
            .bytes
            .get(self.at..end)
            .with_context(|| format!("{}: item {index}: string length {length} runs past the container end", self.name))?;
        match self.bytes.get(end) {
            Some(0) => {}
            Some(_) => bail!(
                "{}: item {index}: string length {length} is not followed by NUL",
                self.name
            ),
            None => bail!(
                "{}: item {index}: string length {length} has no NUL terminator",
                self.name
            ),
        }
        if body.contains(&0) {
            // `ReadString` reads up to the first NUL and then requires the
            // declared length to match, so an interior NUL is a length
            // mismatch there and a nameless string here.
            bail!(
                "{}: item {index}: string length {length} covers an interior NUL",
                self.name
            );
        }
        let text = std::str::from_utf8(body)
            .with_context(|| format!("{}: item {index}: string is not UTF-8", self.name))?;
        self.at = end + 1;
        Ok(text.to_string())
    }
}
