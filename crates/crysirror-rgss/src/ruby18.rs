// SPDX-License-Identifier: MPL-2.0
//! Ruby 1.8 produces a byte integer for a question-mark literal. Classify
//! tokens before mruby compiles a section so ordinary one-byte strings,
//! predicates, conditional expressions and text in heredocs keep their types.
use anyhow::{Result, ensure};
use lib_ruby_parser::{Lexer, Parser, ParserOptions};
use std::borrow::Cow;

pub fn source<'a>(version: u8, input: &'a [u8], scopes: &[Vec<Vec<u8>>]) -> Result<Cow<'a, [u8]>> {
    if version >= 3
        || !input
            .windows(2)
            .any(|p| p[0] == b'?' && !p[1].is_ascii_whitespace())
    {
        return Ok(Cow::Borrowed(input));
    }
    // Ruby 1.8 also accepts a literal raw high byte in an unencoded script.
    // Keep byte offsets stable for the lexer and read that byte from the source.
    let mut lexical = input.to_vec();
    for i in 1..lexical.len() {
        if input[i - 1] == b'?' && !input[i].is_ascii() {
            lexical[i] = b'~';
        }
    }
    let parser = Parser::new(lexical, ParserOptions::default());
    for name in scopes
        .iter()
        .flatten()
        .filter_map(|s| std::str::from_utf8(s).ok())
    {
        parser.static_env.declare(name);
    }
    let parsed = parser.do_parse();
    let mut edits = Vec::new();
    for token in parsed
        .tokens
        .iter()
        .filter(|t| t.token_type == Lexer::tCHAR)
    {
        let loc = token.loc;
        let Some(raw) = input.get(loc.begin..loc.end) else {
            continue;
        };
        if raw.first() != Some(&b'?') {
            continue;
        }
        let byte = match raw {
            [b'?', b] => *b,
            _ => {
                ensure!(
                    token.as_bytes().len() == 1,
                    "unsupported Ruby 1.8 character literal at byte {}",
                    loc.begin
                );
                token.as_bytes()[0]
            }
        };
        edits.push((loc.begin, loc.end, byte));
    }
    if edits.is_empty() {
        return Ok(Cow::Borrowed(input));
    }
    // A heredoc's expression can be tokenized before the rest of its opener.
    edits.sort_unstable();
    let mut out = Vec::with_capacity(input.len());
    let mut end = 0;
    for (start, next, byte) in edits {
        ensure!(start >= end, "overlapping RGSS literal spans");
        out.extend_from_slice(&input[end..start]);
        out.extend_from_slice(byte.to_string().as_bytes());
        end = next;
    }
    out.extend_from_slice(&input[end..]);
    Ok(Cow::Owned(out))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn strings_heredocs_regex_and_ternaries_keep_their_source() {
        let input =
            b"a=?A; b=true ? a : ?\\t; c=obj.ok?; s=%q(?A); r=/[?A]/; h=<<TXT\n?A #{?B}\nTXT\n";
        let expected =
            b"a=65; b=true ? a : 9; c=obj.ok?; s=%q(?A); r=/[?A]/; h=<<TXT\n?A #{66}\nTXT\n";
        assert_eq!(source(1, input, &[]).unwrap().as_ref(), expected);
        assert_eq!(source(3, input, &[]).unwrap().as_ref(), input);
    }
    #[test]
    fn high_and_escaped_bytes_match_mri18() {
        assert_eq!(
            source(2, b"[?\xff,?\\xE9,?\\377,?\\C-A,?\\M-a,?\\C-?,??]", &[])
                .unwrap()
                .as_ref(),
            b"[255,233,255,1,225,127,63]"
        );
    }
}
