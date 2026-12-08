//! The pattern engine behind mruby-regexp. CrySirror replaced SabiRuby's `regex-automata`
//! translation with [`engine`], a backtracking matcher for Ruby's own syntax, so that
//! backreferences, lookaround, atomic groups and possessive repeats work as MRI programs
//! expect.
//!
//! This module is the pattern side alone. The Ruby classes built on it — `Regexp`, `MatchData`
//! and the String methods — are ported from the reference in `crate::builtins::ext_regexp`.

use alloc::{string::String, vec::Vec};

pub mod engine;

/// Regexp flags, as the reference numbers them internally (`RE_FLAG_*`).
pub const FLAG_IGNORECASE: u32 = 1;
pub const FLAG_MULTILINE: u32 = 2;
pub const FLAG_DOTALL: u32 = 4;
pub const FLAG_EXTENDED: u32 = 8;
/// CrySirror: the pattern reads characters as UTF-8 even over byte strings and `\w` takes
/// every multibyte character, which is Ruby 1.8 with `$KCODE = "u"`.
pub const FLAG_KCODE_U: u32 = 0x100;

/// The limits the reference's engine carries, kept as constants because the tests read them
/// (`Regexp::STEP_LIMIT` and friends).
pub const STEP_LIMIT: u32 = 1_000_000;
pub const STACK_LIMIT: u32 = 2048;
pub const PARSE_DEPTH_LIMIT: u32 = 4096;

/// Maximum captures the surface reports (`RE_MAX_CAPTURES`).
pub const MAX_CAPTURES: usize = 32;

/// The largest repeat count a pattern may write (`RE_MAX_REPEAT`).
pub const MAX_REPEAT: u32 = 32768;

/// A named capture of a compiled pattern (`re_named_capture`).
#[derive(Clone)]
pub struct NamedCapture {
    pub name: Vec<u8>,
    pub group: u16,
}

/// A compiled pattern (`mrb_regexp_pattern`).
pub struct Pattern {
    prog: engine::Program,
    /// number of capture groups, including group 0
    pub num_captures: u16,
    pub named_captures: Vec<NamedCapture>,
    pub flags: u32,
    /// the pattern string is byte-read
    pub binary: bool,
}

/// What a compile refused, as the message `RegexpError` carries.
pub type CompileError = String;

/// Bytes of the character at `i`, or one byte where the string is byte-read (`mrb_re_charlen`).
pub fn charlen(b: &[u8], i: usize, binary: bool) -> usize {
    crate::builtins::string::utf8len(b, i, (!binary && cfg!(feature = "utf8")).into())
}

/// Compile a pattern string (`mrb_re_compile`). `binary` says the pattern's bytes spell no
/// characters.
pub fn compile(pattern: &[u8], flags: u32, binary: bool) -> Result<Pattern, CompileError> {
    let kcode = flags & FLAG_KCODE_U != 0;
    let units = crate::builtins::string::Chars::from(kcode || (!binary && cfg!(feature = "utf8")));
    compile_in(pattern, flags, binary, units)
}

/// Compile a pattern whose source string reads with `units` (a legacy multibyte
/// encoding such as Shift_JIS).
pub(crate) fn compile_in(pattern: &[u8], flags: u32, binary: bool, units: crate::builtins::string::Chars) -> Result<Pattern, CompileError> {
    let kcode = flags & FLAG_KCODE_U != 0;
    let mut eflags = 0;
    if flags & FLAG_IGNORECASE != 0 {
        eflags |= engine::I;
    }
    if flags & FLAG_DOTALL != 0 {
        eflags |= engine::M;
    }
    if flags & FLAG_EXTENDED != 0 {
        eflags |= engine::X;
    }
    let prog = engine::compile(pattern, eflags, units, kcode)?;
    let num_captures = (prog.ngroups + 1) as u16;
    if num_captures as usize > MAX_CAPTURES {
        return Err(String::from("too many capture groups are specified"));
    }
    let named_captures = prog.names.iter().map(|(n, g)| NamedCapture { name: n.clone(), group: *g as u16 }).collect();
    Ok(Pattern { prog, num_captures, named_captures, flags: flags & !FLAG_KCODE_U, binary })
}

/// The capture slots a match fills: `[start0, end0, start1, end1, …]` in bytes, `-1` for a group
/// that took no part (`mrb_re_exec`). `None` where the subject holds no match at or after
/// `start`.
pub fn exec(pat: &Pattern, hay: &[u8], start: usize, want_captures: bool) -> Option<Vec<i32>> {
    exec_in(pat, hay, start, want_captures, None)
}

/// `exec` reading the subject with its own character rule.
pub(crate) fn exec_in(pat: &Pattern, hay: &[u8], start: usize, want_captures: bool, subject: Option<crate::builtins::string::Chars>) -> Option<Vec<i32>> {
    if start > hay.len() {
        return None;
    }
    let caps = engine::search(&pat.prog, hay, start, subject)?;
    if !want_captures {
        return Some(alloc::vec![caps[0], caps[1]]);
    }
    Some(caps)
}

/// The last match that starts at or before `limit`, which is what `rindex`, `byterindex` and
/// `rpartition` ask for (`mrb_re_rexec`).
pub fn rexec(pat: &Pattern, hay: &[u8], limit: usize, want_captures: bool) -> Option<Vec<i32>> {
    rexec_in(pat, hay, limit, want_captures, None)
}

/// `rexec` reading the subject with its own character rule.
pub(crate) fn rexec_in(pat: &Pattern, hay: &[u8], limit: usize, want_captures: bool, subject: Option<crate::builtins::string::Chars>) -> Option<Vec<i32>> {
    let limit = limit.min(hay.len());
    let mut best: Option<Vec<i32>> = None;
    let mut pos = 0usize;
    while pos <= limit {
        let Some(caps) = exec_in(pat, hay, pos, want_captures, subject) else { break };
        let beg = caps[0] as usize;
        if beg > limit {
            break;
        }
        // the next start is the next character, not a byte inside this one
        pos = beg + subject.filter(|u| !matches!(u, crate::builtins::string::Chars::Bytes | crate::builtins::string::Chars::Utf8)).map_or(1, |u| crate::builtins::string::utf8len(hay, beg, u));
        best = Some(caps);
    }
    best
}
