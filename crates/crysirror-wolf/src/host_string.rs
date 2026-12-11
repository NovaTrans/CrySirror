// SPDX-License-Identifier: MPL-2.0
//! 122 string operations (`Game.exe` 3.739 `0xA15850`; manual
//! `04ev_string`, hidden codes `04ev_string_specialcode`).
//!
//! Int 0 is the target string variable (bit 4 of the flags: int 0 holds
//! the variable's number), int 1 the flags, int 2 the source operand.
//! Flags bits 0–3 select the source (0 the text in string 0, 1 a string
//! variable, 2 a variable holding a string variable's number, 3 keyboard
//! input of at most int 2 bytes; bit 12 cancellable, bit 13 start from
//! the current text). Bits 8–11 with bit 18 select the operation:
//!
//! | code | operation |
//! | --- | --- |
//! | 0x000 | `=` |
//! | 0x100 | `+=` |
//! | 0x200 | first line of the source |
//! | 0x300 | cut the first line (removed from a variable source) |
//! | 0x400 | cut the first character (display codes are one unit) |
//! | 0x500 | read the file named by the source |
//! | 0x600 | write the target's text to the file named by the source |
//! | 0x700 | file list of the folder named by the source |
//! | 0x800 | remove every occurrence of the source from the target |
//! | 0x900 | replace the source with string 1 in the target |
//! | 0xA00 | keep the target up to the source text |
//! | 0xB00 | keep the target after the source text |
//! | 0xC00 / 0xD00 | encrypted file read / write |
//! | 0xE00 | read a file as Base64 |
//! | 0xF00 | write the target's Base64 to the file named by the source |
//! | 0x40000 | the source without display codes |
//! | 0x40100 | cut the last character |
//! | 0x40200 | run a hidden code (`<<NAME>>argument`) |
//! | 0x40300 | cut the source up to string 1 (rest stays in the source) |
//! | 0x40400 | regular-expression replace with string 1 |
//! | 0x40500 / 0x40600 | regular-expression capture (first / every match on lines) |
//!
//! Operations 0x100, 0x600, 0x800–0xB00, 0xF00 and the regular-expression
//! ones read the target first (`Game.exe` loads the left side for exactly
//! these). Text the operation cannot find gives `<<NotFound>>`; a missing
//! file reads `<NoFile>`. The second string field (string 1) is the
//! replacement or delimiter (inference from the editor's two-field
//! operations).

use crate::data::command::Command;
use crate::host::Run;
use crate::interp::Flow;
use crate::vars::{Scope, Vars};

const NOT_FOUND: &str = "<<NotFound>>";

/// A keyboard entry waiting for the host's text input (122 source 3).
#[derive(Clone, Debug)]
pub struct KeyboardEntry {
    pub max_bytes: usize,
    pub cancellable: bool,
    pub text: String,
    /// Set by the adapter: `Some(Some(text))` committed, `Some(None)`
    /// cancelled.
    pub result: Option<Option<String>>,
}

impl Run<'_> {
    pub(crate) fn set_string(&mut self, vars: &mut Vars, cmd: &Command, scope: Scope, first: bool) -> Flow {
        let flags = cmd.arg(1);
        let source_kind = flags & 0xf;
        let op = flags & 0x40f00;
        let target = if flags & 0x10 != 0 { vars.get(self, cmd.arg(0), scope) } else { cmd.arg(0) };
        let regex_op = matches!(op, 0x40400 | 0x40500 | 0x40600);
        // The source text.
        let source = match source_kind {
            0 => {
                let raw = cmd.string(0);
                if regex_op { expand_marked(vars, self, raw, scope) } else { crate::text::expand_plain(vars, self, raw, scope) }
            }
            1 => vars.get_string(self, cmd.arg(2), scope),
            2 => {
                let v = cmd.arg(2);
                let at = if crate::interp::is_variable(v) { vars.get(self, v, scope) } else { v };
                vars.get_string(self, at, scope)
            }
            3 => {
                if first || self.game.keyboard.is_none() {
                    let initial = if flags & 0x2000 != 0 { vars.get_string(self, target, scope) } else { String::new() };
                    let bytes = vars.get(self, cmd.arg(2), scope).clamp(4, 5000) as usize;
                    self.game.keyboard = Some(KeyboardEntry { max_bytes: bytes, cancellable: flags & 0x1000 != 0, text: initial, result: None });
                    return Flow::Again;
                }
                match self.game.keyboard.as_ref().and_then(|k| k.result.clone()) {
                    None => return Flow::Again,
                    Some(r) => {
                        self.game.keyboard = None;
                        match r {
                            Some(t) => t,
                            // A cancelled entry leaves the target unchanged.
                            None => return Flow::Next,
                        }
                    }
                }
            }
            k => {
                log::warn!("WOLF: string source {k}");
                return Flow::Next;
            }
        };
        let second = || cmd.strings.get(1).cloned().unwrap_or_default();
        let current = vars.get_string(self, target, scope);
        // Writes the shortened source back when it is a variable.
        let source_var = match source_kind {
            1 => Some(cmd.arg(2)),
            2 => Some(if crate::interp::is_variable(cmd.arg(2)) { vars.get(self, cmd.arg(2), scope) } else { cmd.arg(2) }),
            _ => None,
        };
        let result = match op {
            0x000 => source,
            0x100 => current + &source,
            0x200 => source.split('\n').next().unwrap_or("").to_owned(),
            0x300 => {
                let (line, rest) = match source.split_once('\n') {
                    Some((a, b)) => (a.to_owned(), b.to_owned()),
                    None => (source.clone(), String::new()),
                };
                if let Some(v) = source_var {
                    vars.set_string(v, scope, rest);
                }
                line
            }
            0x400 => {
                let (unit, rest) = split_first_unit(&source);
                if let Some(v) = source_var {
                    vars.set_string(v, scope, rest.to_owned());
                }
                unit.to_owned()
            }
            0x40100 => {
                let (rest, unit) = split_last_unit(&source);
                if let Some(v) = source_var {
                    vars.set_string(v, scope, rest.to_owned());
                }
                unit.to_owned()
            }
            0x500 | 0xC00 => {
                let bytes = self.game.assets.as_ref().and_then(|a| a.read_file(&source));
                let bytes = if op == 0xC00 { bytes.and_then(|b| crate::crypt::decrypt_text(&b)) } else { bytes };
                match bytes {
                    Some(b) => crate::files::decode_text(&b, ((flags >> 12) & 0xf) as u8),
                    None => "<NoFile>".to_owned(),
                }
            }
            0x600 | 0xD00 => {
                let bytes = crate::files::encode_text(&current, flags & 0x1000 == 0);
                let bytes = if op == 0xD00 { crate::crypt::encrypt_text(&bytes) } else { Some(bytes) };
                match (bytes, self.game.assets.as_ref()) {
                    (Some(b), Some(a)) => {
                        if let Err(e) = a.write_file(&source, &b) {
                            log::warn!("WOLF: file output {source:?}: {e:#}");
                        }
                    }
                    (None, _) => {}
                    (_, None) => log::warn!("WOLF: no file access"),
                }
                current
            }
            0x700 => match self.game.assets.as_ref().and_then(|a| a.list_dir(&source)) {
                Some(names) => names.join("\n"),
                None => "<<ERROR>>".to_owned(),
            },
            0x800 => current.replace(&source, ""),
            0x900 => {
                let with = crate::text::expand_plain(vars, self, &second(), scope);
                if source.is_empty() { current } else { current.replace(&source, &with) }
            }
            0xA00 => match current.find(&source) {
                Some(i) if !source.is_empty() => current[..i].to_owned(),
                _ => NOT_FOUND.to_owned(),
            },
            0xB00 => match current.find(&source) {
                Some(i) if !source.is_empty() => current[i + source.len()..].to_owned(),
                _ => NOT_FOUND.to_owned(),
            },
            0xE00 => {
                use base64::Engine as _;
                match self.game.assets.as_ref().and_then(|a| a.read_file(&source)) {
                    Some(b) => base64::engine::general_purpose::STANDARD.encode(b),
                    None => "<NoFile>".to_owned(),
                }
            }
            0xF00 => {
                use base64::Engine as _;
                match base64::engine::general_purpose::STANDARD.decode(current.trim()) {
                    Ok(bytes) => {
                        if let Some(Err(e)) = self.game.assets.as_ref().map(|a| a.write_file(&source, &bytes)) {
                            log::warn!("WOLF: Base64 output {source:?}: {e:#}");
                        }
                    }
                    Err(_) => log::warn!("WOLF: Base64 text could not be restored"),
                }
                current
            }
            0x40000 => strip_codes(&source),
            0x40200 => self.hidden_code(vars, &source, scope),
            0x40300 => {
                let delimiter = crate::text::expand_plain(vars, self, &second(), scope);
                match source.find(&delimiter) {
                    Some(i) if !delimiter.is_empty() => {
                        if let Some(v) = source_var {
                            vars.set_string(v, scope, source[i + delimiter.len()..].to_owned());
                        }
                        source[..i].to_owned()
                    }
                    _ => NOT_FOUND.to_owned(),
                }
            }
            0x40400 | 0x40500 | 0x40600 => {
                let pattern = source;
                match regex::Regex::new(&pattern) {
                    Ok(re) => match op {
                        0x40400 => {
                            let with = expand_marked(vars, self, &second(), scope);
                            re.replace_all(&current, with.as_str()).into_owned()
                        }
                        0x40500 => re.captures(&current).map(|c| captured(&c)).unwrap_or_default(),
                        _ => re.captures_iter(&current).map(|c| captured(&c)).collect::<Vec<_>>().join("\n"),
                    },
                    Err(e) => {
                        log::warn!("WOLF: invalid regular expression {pattern:?}: {e}");
                        current
                    }
                }
            }
            other => {
                log::warn!("WOLF: string operation {other:#x}");
                return Flow::Next;
            }
        };
        vars.set_string(target, scope, result);
        Flow::Next
    }
}

/// The captured groups of a match (all groups, or the whole match).
fn captured(c: &regex::Captures<'_>) -> String {
    if c.len() > 1 {
        c.iter().skip(1).flatten().map(|m| m.as_str()).collect::<Vec<_>>().join("")
    } else {
        c.get(0).map_or(String::new(), |m| m.as_str().to_owned())
    }
}

/// Expands only the `<<…>>` parts of a regular expression (codes inside
/// them), removing the markers; `\<\<` is a literal `<<`.
pub fn expand_marked(vars: &Vars, w: &mut dyn crate::vars::World, s: &str, scope: Scope) -> String {
    let s = s.replace("\\<\\<", "\u{1}");
    let mut out = String::new();
    let mut rest = s.as_str();
    while let Some(i) = rest.find("<<") {
        out.push_str(&rest[..i]);
        let after = &rest[i + 2..];
        match after.find(">>") {
            Some(j) => {
                out.push_str(&crate::text::expand_plain(vars, w, &after[..j], scope));
                rest = &after[j + 2..];
            }
            None => {
                out.push_str(&rest[i..]);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    out.replace('\u{1}', "<<")
}

/// Display codes whose argument is text: cutting one character takes only
/// their opening (`\r[`), as the manual describes.
const TEXT_ARGUMENT_CODES: [&str; 4] = ["r", "img", "imgS", "font"];

/// Splits off the first character, a display code counting as one unit.
pub fn split_first_unit(s: &str) -> (&str, &str) {
    if s.is_empty() {
        return ("", "");
    }
    let len = code_len(s).unwrap_or_else(|| s.chars().next().map_or(0, char::len_utf8));
    s.split_at(len)
}

/// Byte length of a display code at the start of `s`.
fn code_len(s: &str) -> Option<usize> {
    let b = s.as_bytes();
    if b.first() != Some(&b'\\') || b.len() < 2 {
        return None;
    }
    if b[1] == b'\\' {
        return Some(2);
    }
    let name_end = 1 + s[1..].find(|c: char| !c.is_ascii_alphabetic()).unwrap_or(s.len() - 1);
    if name_end == 1 {
        return Some(1 + s[1..].chars().next().map_or(0, char::len_utf8));
    }
    let name = &s[1..name_end];
    match b.get(name_end) {
        Some(b'[') if TEXT_ARGUMENT_CODES.contains(&name) => Some(name_end + 1),
        Some(b'[') => Some(s[name_end..].find(']').map_or(s.len(), |j| name_end + j + 1)),
        Some(b'+' | b'-') => Some(name_end + 1),
        _ => Some(name_end),
    }
}

/// Splits off the last character (a whole trailing display code when the
/// string ends with one).
pub fn split_last_unit(s: &str) -> (&str, &str) {
    let mut at = 0;
    let mut last = 0;
    while at < s.len() {
        last = at;
        let (unit, _) = split_first_unit(&s[at..]);
        at += unit.len().max(1);
    }
    s.split_at(last)
}

/// Removes display codes (`\c[1]`, `\A+`, `\img[…]`, …); ruby keeps its
/// base text. `\\` stays a backslash.
pub fn strip_codes(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while !rest.is_empty() {
        if rest.starts_with("\\\\") {
            out.push('\\');
            rest = &rest[2..];
            continue;
        }
        if rest.starts_with("\\r[") {
            let body = &rest[3..];
            let end = body.find(']').unwrap_or(body.len());
            out.push_str(body[..end].split(',').next().unwrap_or(""));
            rest = &body[(end + 1).min(body.len())..];
            continue;
        }
        if let Some(n) = code_len(rest) {
            let mut n = n;
            // Text-argument codes are removed up to their closing bracket.
            if rest[..n].ends_with('[') {
                n += rest[n..].find(']').map_or(rest.len() - n, |j| j + 1);
            }
            rest = &rest[n..];
            continue;
        }
        let c = rest.chars().next().unwrap_or(' ');
        out.push(c);
        rest = &rest[c.len_utf8()..];
    }
    out
}

/// Width with half-width characters 1 and full-width 2 (display codes and
/// line breaks do not count; `\\` counts 1).
pub fn width_count(s: &str) -> usize {
    strip_codes(s).chars().filter(|c| *c != '\n').map(|c| if is_half(c) { 1 } else { 2 }).sum()
}

pub fn is_half(c: char) -> bool {
    let u = c as u32;
    u < 0x80 || (0xff61..=0xff9f).contains(&u)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn units_treat_codes_as_one() {
        assert_eq!(split_first_unit("\\c[1]ab"), ("\\c[1]", "ab"));
        assert_eq!(split_first_unit("\\A+x"), ("\\A+", "x"));
        assert_eq!(split_first_unit("\\r[漢,かん]"), ("\\r[", "漢,かん]"));
        assert_eq!(split_first_unit("あい"), ("あ", "い"));
        assert_eq!(split_last_unit("ab\\c[2]"), ("ab", "\\c[2]"));
        assert_eq!(split_last_unit("あい"), ("あ", "い"));
    }

    #[test]
    fn codes_strip_to_text() {
        assert_eq!(strip_codes("\\c[1]あ\\r[漢,かん]\\img[a.png]x\\\\"), "あ漢x\\");
        assert_eq!(width_count("あAい"), 5);
    }
}
