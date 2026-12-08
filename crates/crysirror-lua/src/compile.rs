// SPDX-License-Identifier: MPL-2.0
//! Lua source compiler: lexer, parser to an AST and code generation into
//! Lua 5.3 instruction words (the interpreter's instruction set).
//!
//! The grammar is the union of Lua 5.1, LuaJIT 2.x and Lua 5.2/5.3
//! (`goto`/labels, `//`, bitwise operators, `\z`, `\x`, `\u{}` escapes).
//! The dialect decides number literals (Lua 5.1 and LuaJIT have only
//! floats) and the 5.1 implicit `arg` table of vararg functions.
use crate::chunk::{Bytes, Constant, Proto};
use crate::value::Dialect;
use anyhow::{Context, Result, bail, ensure};
use std::collections::HashMap;
use std::sync::Arc;

// ---- lexer -----------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    Name(String),
    Str(Vec<u8>),
    Int(i64),
    Num(f64),
    Sym(&'static str),
    Eof,
}

const KEYWORDS: [&str; 22] = [
    "and", "break", "do", "else", "elseif", "end", "false", "for", "function", "goto", "if", "in", "local", "nil", "not", "or",
    "repeat", "return", "then", "true", "until", "while",
];
const SYMBOLS: [&str; 33] = [
    "...", "..", "==", "~=", "<=", ">=", "<<", ">>", "//", "::", "+", "-", "*", "/", "%", "^", "#", "&", "~", "|", "<", ">", "=",
    "(", ")", "{", "}", "[", "]", ";", ":", ",", ".",
];

struct Lexer<'a> {
    src: &'a [u8],
    at: usize,
    line: i32,
}

impl<'a> Lexer<'a> {
    fn peek(&self, n: usize) -> u8 {
        self.src.get(self.at + n).copied().unwrap_or(0)
    }

    fn long_bracket(&mut self) -> Option<usize> {
        // At '[': count '=' up to the second '['.
        let mut n = 1;
        while self.peek(n) == b'=' {
            n += 1;
        }
        (self.peek(n) == b'[').then_some(n - 1)
    }

    fn long_string(&mut self, level: usize) -> Result<Vec<u8>> {
        self.at += level + 2;
        if self.peek(0) == b'\r' || self.peek(0) == b'\n' {
            self.newline();
        }
        let mut out = Vec::new();
        loop {
            match self.peek(0) {
                0 if self.at >= self.src.len() => bail!("unfinished long string/comment"),
                b']' => {
                    let mut n = 1;
                    while self.peek(n) == b'=' {
                        n += 1;
                    }
                    if n - 1 == level && self.peek(n) == b']' {
                        self.at += n + 1;
                        return Ok(out);
                    }
                    out.push(b']');
                    self.at += 1;
                }
                b'\r' | b'\n' => {
                    self.newline();
                    out.push(b'\n');
                }
                c => {
                    out.push(c);
                    self.at += 1;
                }
            }
        }
    }

    fn newline(&mut self) {
        let c = self.peek(0);
        self.at += 1;
        let d = self.peek(0);
        if (d == b'\r' || d == b'\n') && d != c {
            self.at += 1;
        }
        self.line += 1;
    }

    fn string(&mut self, quote: u8, dialect: Dialect) -> Result<Vec<u8>> {
        self.at += 1;
        let mut out = Vec::new();
        loop {
            let c = self.peek(0);
            if self.at >= self.src.len() {
                bail!("unfinished string");
            }
            match c {
                _ if c == quote => {
                    self.at += 1;
                    return Ok(out);
                }
                b'\n' | b'\r' => bail!("unfinished string"),
                b'\\' => {
                    self.at += 1;
                    let e = self.peek(0);
                    match e {
                        b'n' => out.push(b'\n'),
                        b't' => out.push(b'\t'),
                        b'r' => out.push(b'\r'),
                        b'a' => out.push(7),
                        b'b' => out.push(8),
                        b'f' => out.push(12),
                        b'v' => out.push(11),
                        b'\\' | b'"' | b'\'' => out.push(e),
                        b'\n' | b'\r' => {
                            self.newline();
                            out.push(b'\n');
                            continue;
                        }
                        b'x' => {
                            let hex = std::str::from_utf8(self.src.get(self.at + 1..self.at + 3).context("hexadecimal digit expected")?)?;
                            out.push(u8::from_str_radix(hex, 16).context("hexadecimal digit expected")?);
                            self.at += 2;
                        }
                        b'z' => {
                            self.at += 1;
                            while self.peek(0).is_ascii_whitespace() {
                                if matches!(self.peek(0), b'\n' | b'\r') {
                                    self.newline();
                                } else {
                                    self.at += 1;
                                }
                            }
                            continue;
                        }
                        b'u' => {
                            ensure!(self.peek(1) == b'{', "missing '{{' in \\u{{xxxx}}");
                            let mut end = self.at + 2;
                            while self.src.get(end).is_some_and(u8::is_ascii_hexdigit) {
                                end += 1;
                            }
                            ensure!(self.src.get(end) == Some(&b'}'), "missing '}}' in \\u{{xxxx}}");
                            let code = u32::from_str_radix(std::str::from_utf8(&self.src[self.at + 2..end])?, 16)?;
                            let mut buf = [0; 4];
                            out.extend(char::from_u32(code).context("UTF-8 value too large")?.encode_utf8(&mut buf).as_bytes());
                            self.at = end;
                        }
                        d if d.is_ascii_digit() => {
                            let mut v = 0u32;
                            let mut n = 0;
                            while n < 3 && self.peek(0).is_ascii_digit() {
                                v = v * 10 + u32::from(self.peek(0) - b'0');
                                self.at += 1;
                                n += 1;
                            }
                            ensure!(v <= 255, "decimal escape too large");
                            out.push(v as u8);
                            continue;
                        }
                        // Lua 5.1 (and LuaJIT) keep an unknown escape as the
                        // backslash plus the character (luaX_lex default arm);
                        // Lua 5.2+ rejects it.
                        _ if matches!(dialect, Dialect::Lua51 | Dialect::LuaJit) => {
                            out.push(b'\\');
                            out.push(e);
                        }
                        _ => bail!("invalid escape sequence '\\{}'", e as char),
                    }
                    self.at += 1;
                }
                _ => {
                    out.push(c);
                    self.at += 1;
                }
            }
        }
    }

    fn number(&mut self, dialect: Dialect) -> Result<Tok> {
        let start = self.at;
        let hex = self.peek(0) == b'0' && matches!(self.peek(1), b'x' | b'X');
        if hex {
            self.at += 2;
        }
        loop {
            let c = self.peek(0);
            let exp = if hex { matches!(c, b'p' | b'P') } else { matches!(c, b'e' | b'E') };
            if exp && matches!(self.peek(1), b'+' | b'-') {
                self.at += 2;
            } else if c.is_ascii_alphanumeric() || c == b'.' {
                self.at += 1;
            } else {
                break;
            }
        }
        let mut text = std::str::from_utf8(&self.src[start..self.at])?.to_ascii_lowercase();
        // LuaJIT 64-bit integer suffixes (FFI); the value is kept as a number.
        for suffix in ["ull", "ll"] {
            if let Some(t) = text.strip_suffix(suffix) {
                text = t.to_string();
            }
        }
        let float_only = dialect != Dialect::Lua53;
        if hex {
            let body = &text[2..];
            if !body.contains(['.', 'p']) {
                // Hex integers wrap around in 5.3; 5.1 reads them as doubles.
                let mut v: u64 = 0;
                let mut f = 0f64;
                for d in body.chars() {
                    let x = d.to_digit(16).context("malformed number")?;
                    v = v.wrapping_mul(16).wrapping_add(u64::from(x));
                    f = f * 16. + f64::from(x);
                }
                return Ok(if float_only { Tok::Num(f) } else { Tok::Int(v as i64) });
            }
            let (mant, exp) = body.split_once('p').unwrap_or((body, "0"));
            let (int, frac) = mant.split_once('.').unwrap_or((mant, ""));
            let mut v = 0f64;
            for d in int.chars() {
                v = v * 16. + f64::from(d.to_digit(16).context("malformed number")?);
            }
            let mut scale = 1. / 16.;
            for d in frac.chars() {
                v += f64::from(d.to_digit(16).context("malformed number")?) * scale;
                scale /= 16.;
            }
            let e: i32 = exp.parse().context("malformed number")?;
            return Ok(Tok::Num(v * 2f64.powi(e)));
        }
        if !float_only && text.bytes().all(|b| b.is_ascii_digit()) {
            if let Ok(v) = text.parse::<i64>() {
                return Ok(Tok::Int(v));
            }
        }
        Ok(Tok::Num(text.parse::<f64>().with_context(|| format!("malformed number near '{text}'"))?))
    }

    fn next(&mut self, dialect: Dialect) -> Result<(Tok, i32)> {
        loop {
            let c = self.peek(0);
            if self.at >= self.src.len() {
                return Ok((Tok::Eof, self.line));
            }
            match c {
                b'\n' | b'\r' => self.newline(),
                b' ' | b'\t' | 11 | 12 => self.at += 1,
                b'-' if self.peek(1) == b'-' => {
                    self.at += 2;
                    if self.peek(0) == b'['
                        && let Some(level) = self.long_bracket()
                    {
                        self.long_string(level)?;
                        continue;
                    }
                    while self.at < self.src.len() && !matches!(self.peek(0), b'\n' | b'\r') {
                        self.at += 1;
                    }
                }
                b'[' if self.long_bracket().is_some() => {
                    let level = self.long_bracket().unwrap();
                    let line = self.line;
                    return Ok((Tok::Str(self.long_string(level)?), line));
                }
                b'"' | b'\'' => {
                    let line = self.line;
                    return Ok((Tok::Str(self.string(c, dialect)?), line));
                }
                b'0'..=b'9' => return Ok((self.number(dialect)?, self.line)),
                b'.' if self.peek(1).is_ascii_digit() => return Ok((self.number(dialect)?, self.line)),
                _ if c.is_ascii_alphabetic() || c == b'_' || c >= 0x80 => {
                    let start = self.at;
                    while self.peek(0).is_ascii_alphanumeric() || self.peek(0) == b'_' || self.peek(0) >= 0x80 {
                        self.at += 1;
                    }
                    let word = String::from_utf8_lossy(&self.src[start..self.at]).into_owned();
                    if let Some(k) = KEYWORDS.iter().find(|k| **k == word) {
                        return Ok((Tok::Sym(k), self.line));
                    }
                    return Ok((Tok::Name(word), self.line));
                }
                _ => {
                    for s in SYMBOLS {
                        if self.src[self.at..].starts_with(s.as_bytes()) {
                            self.at += s.len();
                            return Ok((Tok::Sym(s), self.line));
                        }
                    }
                    bail!("unexpected symbol near '{}'", c as char);
                }
            }
        }
    }
}

// ---- AST -------------------------------------------------------------------

#[derive(Clone, Debug)]
enum Expr {
    Nil,
    True,
    False,
    Vararg,
    Int(i64),
    Num(f64),
    Str(Vec<u8>),
    Function(Box<FuncBody>),
    Table(Vec<Field>),
    Bin(&'static str, Box<Expr>, Box<Expr>),
    Un(&'static str, Box<Expr>),
    Name(String),
    Index(Box<Expr>, Box<Expr>),
    Call(Box<Expr>, Vec<Expr>, i32),
    Method(Box<Expr>, Vec<u8>, Vec<Expr>, i32),
    Paren(Box<Expr>),
}

#[derive(Clone, Debug)]
enum Field {
    Pos(Expr),
    Named(Expr, Expr),
}

#[derive(Clone, Debug)]
struct FuncBody {
    params: Vec<String>,
    vararg: bool,
    body: Block,
    line: i32,
    end_line: i32,
    uses_vararg: bool,
}

#[derive(Clone, Debug)]
enum Stat {
    Local(Vec<String>, Vec<Expr>, i32),
    Assign(Vec<Expr>, Vec<Expr>, i32),
    Call(Expr, i32),
    Do(Block),
    While(Expr, Block, i32),
    Repeat(Block, Expr, i32),
    If(Vec<(Expr, Block)>, Option<Block>, i32),
    NumFor(String, Expr, Expr, Option<Expr>, Block, i32),
    GenFor(Vec<String>, Vec<Expr>, Block, i32),
    Function(Expr, Box<FuncBody>, i32),
    LocalFunction(String, Box<FuncBody>, i32),
    Return(Vec<Expr>, i32),
    Break(i32),
    Goto(String, i32),
    Label(String),
}

type Block = Vec<Stat>;

// ---- parser ----------------------------------------------------------------

struct Parser<'a> {
    lex: Lexer<'a>,
    tok: Tok,
    line: i32,
    ahead: Option<(Tok, i32)>,
    dialect: Dialect,
    vararg_stack: Vec<bool>,
}

fn binary_priority(op: &str) -> Option<(u8, u8)> {
    Some(match op {
        "or" => (1, 1),
        "and" => (2, 2),
        "<" | ">" | "<=" | ">=" | "~=" | "==" => (3, 3),
        "|" => (4, 4),
        "~" => (5, 5),
        "&" => (6, 6),
        "<<" | ">>" => (7, 7),
        ".." => (9, 8),
        "+" | "-" => (10, 10),
        "*" | "/" | "//" | "%" => (11, 11),
        "^" => (14, 13),
        _ => return None,
    })
}
const UNARY_PRIORITY: u8 = 12;

impl<'a> Parser<'a> {
    fn advance(&mut self) -> Result<()> {
        let (tok, line) = match self.ahead.take() {
            Some(t) => t,
            None => self.lex.next(self.dialect)?,
        };
        self.tok = tok;
        self.line = line;
        Ok(())
    }
    fn lookahead(&mut self) -> Result<&Tok> {
        if self.ahead.is_none() {
            self.ahead = Some(self.lex.next(self.dialect)?);
        }
        Ok(&self.ahead.as_ref().unwrap().0)
    }
    fn is(&self, s: &str) -> bool {
        matches!(&self.tok, Tok::Sym(t) if *t == s)
    }
    fn accept(&mut self, s: &str) -> Result<bool> {
        if self.is(s) {
            self.advance()?;
            Ok(true)
        } else {
            Ok(false)
        }
    }
    fn expect(&mut self, s: &str) -> Result<()> {
        ensure!(self.accept(s)?, "'{s}' expected near {}", self.describe());
        Ok(())
    }
    fn describe(&self) -> String {
        match &self.tok {
            Tok::Name(n) => format!("'{n}'"),
            Tok::Sym(s) => format!("'{s}'"),
            Tok::Str(s) => format!("'{}'", String::from_utf8_lossy(s)),
            Tok::Int(v) => format!("'{v}'"),
            Tok::Num(v) => format!("'{v}'"),
            Tok::Eof => "<eof>".into(),
        }
    }
    fn name(&mut self) -> Result<String> {
        match std::mem::replace(&mut self.tok, Tok::Eof) {
            Tok::Name(n) => {
                self.advance()?;
                Ok(n)
            }
            other => {
                self.tok = other;
                bail!("<name> expected near {}", self.describe())
            }
        }
    }

    fn block_end(&self) -> bool {
        matches!(self.tok, Tok::Eof) || self.is("end") || self.is("else") || self.is("elseif") || self.is("until")
    }

    fn block(&mut self) -> Result<Block> {
        let mut out = Vec::new();
        while !self.block_end() {
            if self.is("return") {
                let line = self.line;
                self.advance()?;
                let exprs = if self.block_end() || self.is(";") { Vec::new() } else { self.expr_list()? };
                self.accept(";")?;
                out.push(Stat::Return(exprs, line));
                ensure!(self.block_end(), "'end' expected near {}", self.describe());
                break;
            }
            if let Some(s) = self.statement()? {
                out.push(s);
            }
        }
        Ok(out)
    }

    fn statement(&mut self) -> Result<Option<Stat>> {
        let line = self.line;
        if self.accept(";")? {
            return Ok(None);
        }
        if self.accept("if")? {
            let mut arms = Vec::new();
            let cond = self.expr()?;
            self.expect("then")?;
            arms.push((cond, self.block()?));
            let mut otherwise = None;
            loop {
                if self.accept("elseif")? {
                    let cond = self.expr()?;
                    self.expect("then")?;
                    arms.push((cond, self.block()?));
                } else if self.accept("else")? {
                    otherwise = Some(self.block()?);
                    self.expect("end")?;
                    break;
                } else {
                    self.expect("end")?;
                    break;
                }
            }
            return Ok(Some(Stat::If(arms, otherwise, line)));
        }
        if self.accept("while")? {
            let cond = self.expr()?;
            self.expect("do")?;
            let body = self.block()?;
            self.expect("end")?;
            return Ok(Some(Stat::While(cond, body, line)));
        }
        if self.accept("do")? {
            let body = self.block()?;
            self.expect("end")?;
            return Ok(Some(Stat::Do(body)));
        }
        if self.accept("for")? {
            let first = self.name()?;
            if self.accept("=")? {
                let start = self.expr()?;
                self.expect(",")?;
                let limit = self.expr()?;
                let step = if self.accept(",")? { Some(self.expr()?) } else { None };
                self.expect("do")?;
                let body = self.block()?;
                self.expect("end")?;
                return Ok(Some(Stat::NumFor(first, start, limit, step, body, line)));
            }
            let mut names = vec![first];
            while self.accept(",")? {
                names.push(self.name()?);
            }
            self.expect("in")?;
            let exprs = self.expr_list()?;
            self.expect("do")?;
            let body = self.block()?;
            self.expect("end")?;
            return Ok(Some(Stat::GenFor(names, exprs, body, line)));
        }
        if self.accept("repeat")? {
            let body = self.block()?;
            self.expect("until")?;
            let cond = self.expr()?;
            return Ok(Some(Stat::Repeat(body, cond, line)));
        }
        if self.accept("function")? {
            let mut target = Expr::Name(self.name()?);
            let mut method = false;
            loop {
                if self.accept(".")? {
                    target = Expr::Index(Box::new(target), Box::new(Expr::Str(self.name()?.into_bytes())));
                } else if self.accept(":")? {
                    target = Expr::Index(Box::new(target), Box::new(Expr::Str(self.name()?.into_bytes())));
                    method = true;
                    break;
                } else {
                    break;
                }
            }
            let body = self.func_body(method, line)?;
            return Ok(Some(Stat::Function(target, Box::new(body), line)));
        }
        if self.accept("local")? {
            if self.accept("function")? {
                let name = self.name()?;
                let body = self.func_body(false, line)?;
                return Ok(Some(Stat::LocalFunction(name, Box::new(body), line)));
            }
            let mut names = vec![self.local_name()?];
            while self.accept(",")? {
                names.push(self.local_name()?);
            }
            let exprs = if self.accept("=")? { self.expr_list()? } else { Vec::new() };
            return Ok(Some(Stat::Local(names, exprs, line)));
        }
        if self.accept("::")? {
            let name = self.name()?;
            self.expect("::")?;
            return Ok(Some(Stat::Label(name)));
        }
        if self.accept("break")? {
            return Ok(Some(Stat::Break(line)));
        }
        if self.is("goto") && matches!(self.lookahead()?, Tok::Name(_)) {
            self.advance()?;
            return Ok(Some(Stat::Goto(self.name()?, line)));
        }
        if let Tok::Name(n) = &self.tok
            && n == "goto"
        {
            // `goto` as a plain name in Lua 5.1 code.
        }
        let e = self.suffixed()?;
        if self.is("=") || self.is(",") {
            let mut targets = vec![e];
            while self.accept(",")? {
                targets.push(self.suffixed()?);
            }
            self.expect("=")?;
            for t in &targets {
                ensure!(matches!(t, Expr::Name(_) | Expr::Index(..)), "syntax error near {}", self.describe());
            }
            let exprs = self.expr_list()?;
            return Ok(Some(Stat::Assign(targets, exprs, line)));
        }
        ensure!(matches!(e, Expr::Call(..) | Expr::Method(..)), "syntax error near {}", self.describe());
        Ok(Some(Stat::Call(e, line)))
    }

    /// Lua 5.4 attributes are not accepted; plain names only.
    fn local_name(&mut self) -> Result<String> {
        self.name()
    }

    fn func_body(&mut self, method: bool, line: i32) -> Result<FuncBody> {
        self.expect("(")?;
        let mut params = Vec::new();
        if method {
            params.push("self".to_string());
        }
        let mut vararg = false;
        if !self.is(")") {
            loop {
                if self.accept("...")? {
                    vararg = true;
                    break;
                }
                params.push(self.name()?);
                if !self.accept(",")? {
                    break;
                }
            }
        }
        self.expect(")")?;
        self.vararg_stack.push(false);
        let body = self.block()?;
        let uses_vararg = self.vararg_stack.pop().unwrap_or(false);
        let end_line = self.line;
        self.expect("end")?;
        Ok(FuncBody { params, vararg, body, line, end_line, uses_vararg })
    }

    fn expr_list(&mut self) -> Result<Vec<Expr>> {
        let mut out = vec![self.expr()?];
        while self.accept(",")? {
            out.push(self.expr()?);
        }
        Ok(out)
    }

    fn primary(&mut self) -> Result<Expr> {
        if let Tok::Name(_) = self.tok {
            return Ok(Expr::Name(self.name()?));
        }
        if self.accept("(")? {
            let e = self.expr()?;
            self.expect(")")?;
            return Ok(Expr::Paren(Box::new(e)));
        }
        bail!("unexpected symbol near {}", self.describe())
    }

    fn call_args(&mut self) -> Result<Vec<Expr>> {
        match &self.tok {
            Tok::Str(s) => {
                let s = s.clone();
                self.advance()?;
                Ok(vec![Expr::Str(s)])
            }
            _ if self.is("{") => Ok(vec![self.table()?]),
            _ => {
                self.expect("(")?;
                if self.accept(")")? {
                    return Ok(Vec::new());
                }
                let args = self.expr_list()?;
                self.expect(")")?;
                Ok(args)
            }
        }
    }

    fn suffixed(&mut self) -> Result<Expr> {
        let mut e = self.primary()?;
        loop {
            let line = self.line;
            if self.accept(".")? {
                e = Expr::Index(Box::new(e), Box::new(Expr::Str(self.name()?.into_bytes())));
            } else if self.accept("[")? {
                let k = self.expr()?;
                self.expect("]")?;
                e = Expr::Index(Box::new(e), Box::new(k));
            } else if self.accept(":")? {
                let name = self.name()?.into_bytes();
                let args = self.call_args()?;
                e = Expr::Method(Box::new(e), name, args, line);
            } else if self.is("(") || self.is("{") || matches!(self.tok, Tok::Str(_)) {
                let args = self.call_args()?;
                e = Expr::Call(Box::new(e), args, line);
            } else {
                return Ok(e);
            }
        }
    }

    fn table(&mut self) -> Result<Expr> {
        self.expect("{")?;
        let mut fields = Vec::new();
        while !self.is("}") {
            if self.accept("[")? {
                let k = self.expr()?;
                self.expect("]")?;
                self.expect("=")?;
                fields.push(Field::Named(k, self.expr()?));
            } else if matches!(self.tok, Tok::Name(_)) && matches!(self.lookahead()?, Tok::Sym("=")) {
                let k = self.name()?;
                self.expect("=")?;
                fields.push(Field::Named(Expr::Str(k.into_bytes()), self.expr()?));
            } else {
                fields.push(Field::Pos(self.expr()?));
            }
            if !self.accept(",")? && !self.accept(";")? {
                break;
            }
        }
        self.expect("}")?;
        Ok(Expr::Table(fields))
    }

    fn simple(&mut self) -> Result<Expr> {
        let e = match &self.tok {
            Tok::Int(v) => Expr::Int(*v),
            Tok::Num(v) => Expr::Num(*v),
            Tok::Str(s) => Expr::Str(s.clone()),
            Tok::Sym("nil") => Expr::Nil,
            Tok::Sym("true") => Expr::True,
            Tok::Sym("false") => Expr::False,
            Tok::Sym("...") => {
                ensure!(self.vararg_allowed(), "cannot use '...' outside a vararg function");
                if let Some(top) = self.vararg_stack.last_mut() {
                    *top = true;
                }
                Expr::Vararg
            }
            Tok::Sym("{") => return self.table(),
            Tok::Sym("function") => {
                let line = self.line;
                self.advance()?;
                return Ok(Expr::Function(Box::new(self.func_body(false, line)?)));
            }
            _ => return self.suffixed(),
        };
        self.advance()?;
        Ok(e)
    }

    fn vararg_allowed(&self) -> bool {
        true
    }

    fn expr(&mut self) -> Result<Expr> {
        self.subexpr(0)
    }

    fn subexpr(&mut self, limit: u8) -> Result<Expr> {
        let unary = match &self.tok {
            Tok::Sym(s @ ("not" | "-" | "#" | "~")) => Some(*s),
            _ => None,
        };
        let mut e = if let Some(op) = unary {
            self.advance()?;
            let operand = self.subexpr(UNARY_PRIORITY)?;
            fold_unary(op, operand)
        } else {
            self.simple()?
        };
        loop {
            let op = match &self.tok {
                Tok::Sym(s) => *s,
                _ => break,
            };
            let Some((left, right)) = binary_priority(op) else { break };
            if left <= limit {
                break;
            }
            self.advance()?;
            let rhs = self.subexpr(right)?;
            e = fold_binary(op, e, rhs);
        }
        Ok(e)
    }
}

fn fold_unary(op: &'static str, e: Expr) -> Expr {
    match (op, &e) {
        ("-", Expr::Int(v)) => Expr::Int(v.wrapping_neg()),
        ("-", Expr::Num(v)) if *v != 0. => Expr::Num(-v),
        _ => Expr::Un(op, Box::new(e)),
    }
}

fn fold_binary(op: &'static str, l: Expr, r: Expr) -> Expr {
    let num = |e: &Expr| match e {
        Expr::Num(v) => Some(*v),
        Expr::Int(v) => Some(*v as f64),
        _ => None,
    };
    if let (Some(a), Some(b)) = (num(&l), num(&r)) {
        let float = matches!(l, Expr::Num(_)) || matches!(r, Expr::Num(_));
        let folded = match op {
            "+" if float => Some(a + b),
            "-" if float => Some(a - b),
            "*" if float => Some(a * b),
            "/" if b != 0. => Some(a / b),
            _ => None,
        };
        if let Some(v) = folded
            && v.is_finite()
            && v != 0.
        {
            return Expr::Num(v);
        }
    }
    Expr::Bin(op, Box::new(l), Box::new(r))
}

// ---- code generation -------------------------------------------------------

const MAXREGS: usize = 250;

struct Local {
    name: String,
    reg: u8,
    captured: bool,
}

struct BlockScope {
    nactive: usize,
    is_loop: bool,
    breaks: Vec<usize>,
    labels: Vec<(String, usize, usize)>,
    /// `goto`s waiting for a label: (name, jump pc, active locals, line).
    gotos: Vec<(String, usize, usize, i32)>,
    upvalue: bool,
}

struct FuncState {
    code: Vec<u32>,
    lines: Vec<i32>,
    constants: Vec<Constant>,
    const_index: HashMap<ConstKey, u32>,
    upvalues: Vec<(String, bool, u8)>,
    protos: Vec<Arc<Proto>>,
    locals: Vec<Local>,
    blocks: Vec<BlockScope>,
    free: usize,
    max: usize,
    params: u8,
    vararg: bool,
    line: i32,
}

#[derive(Clone, PartialEq, Eq, Hash)]
enum ConstKey {
    Nil,
    Bool(bool),
    Int(i64),
    Num(u64),
    Str(Vec<u8>),
}

struct Compiler {
    funcs: Vec<FuncState>,
    source: Bytes,
    dialect: Dialect,
    line: i32,
}

fn abc(op: u32, a: usize, b: u32, c: u32) -> u32 {
    op | (a as u32) << 6 | c << 14 | b << 23
}
fn abx(op: u32, a: usize, bx: u32) -> u32 {
    op | (a as u32) << 6 | bx << 14
}
fn asbx(op: u32, a: usize, sbx: i32) -> u32 {
    abx(op, a, (sbx + 131071) as u32)
}

const MOVE: u32 = 0;
const LOADK: u32 = 1;
const LOADKX: u32 = 2;
const LOADBOOL: u32 = 3;
const LOADNIL: u32 = 4;
const GETUPVAL: u32 = 5;
const GETTABUP: u32 = 6;
const GETTABLE: u32 = 7;
const SETTABUP: u32 = 8;
const SETUPVAL: u32 = 9;
const SETTABLE: u32 = 10;
const NEWTABLE: u32 = 11;
const SELF_: u32 = 12;
const UNM: u32 = 25;
const BNOT: u32 = 26;
const NOT: u32 = 27;
const LEN: u32 = 28;
const CONCAT: u32 = 29;
const JMP: u32 = 30;
const EQ: u32 = 31;
const LT: u32 = 32;
const LE: u32 = 33;
const TEST: u32 = 34;
const CALL: u32 = 36;
const TAILCALL: u32 = 37;
const RETURN: u32 = 38;
const FORLOOP: u32 = 39;
const FORPREP: u32 = 40;
const TFORCALL: u32 = 41;
const TFORLOOP: u32 = 42;
const SETLIST: u32 = 43;
const CLOSURE: u32 = 44;
const VARARG: u32 = 45;
const EXTRAARG: u32 = 46;

fn arith_op(op: &str) -> Option<u32> {
    Some(match op {
        "+" => 13,
        "-" => 14,
        "*" => 15,
        "%" => 16,
        "^" => 17,
        "/" => 18,
        "//" => 19,
        "&" => 20,
        "|" => 21,
        "~" => 22,
        "<<" => 23,
        ">>" => 24,
        _ => return None,
    })
}

/// Where a name resolves.
enum Var {
    Local(u8),
    Upvalue(u8),
    Global(String),
}

impl Compiler {
    fn fs(&mut self) -> &mut FuncState {
        self.funcs.last_mut().expect("function state")
    }

    fn emit(&mut self, word: u32) -> usize {
        let line = self.line;
        let fs = self.fs();
        fs.code.push(word);
        fs.lines.push(line);
        fs.code.len() - 1
    }

    fn reserve(&mut self, n: usize) -> Result<usize> {
        let fs = self.fs();
        let r = fs.free;
        fs.free += n;
        ensure!(fs.free <= MAXREGS, "function or expression needs too many registers");
        fs.max = fs.max.max(fs.free);
        Ok(r)
    }

    fn constant(&mut self, c: Constant) -> Result<u32> {
        let key = match &c {
            Constant::Nil => ConstKey::Nil,
            Constant::Bool(b) => ConstKey::Bool(*b),
            Constant::Int(i) => ConstKey::Int(*i),
            Constant::Num(n) => ConstKey::Num(n.to_bits()),
            Constant::Str(s) => ConstKey::Str(s.to_vec()),
        };
        let fs = self.fs();
        if let Some(i) = fs.const_index.get(&key) {
            return Ok(*i);
        }
        let i = fs.constants.len() as u32;
        ensure!(i < (1 << 25), "too many constants");
        fs.constants.push(c);
        fs.const_index.insert(key, i);
        Ok(i)
    }

    fn str_const(&mut self, s: &[u8]) -> Result<u32> {
        self.constant(Constant::Str(Arc::from(s)))
    }

    fn load_k(&mut self, reg: usize, k: u32) {
        if k < (1 << 18) {
            self.emit(abx(LOADK, reg, k));
        } else {
            self.emit(abx(LOADKX, reg, 0));
            self.emit(EXTRAARG | k << 6);
        }
    }

    fn jump(&mut self) -> usize {
        self.emit(asbx(JMP, 0, 0))
    }

    fn patch(&mut self, at: usize, target: usize) -> Result<()> {
        let offset = target as i64 - at as i64 - 1;
        ensure!(offset.abs() < 131071, "control structure too long");
        let fs = self.fs();
        let word = fs.code[at];
        fs.code[at] = (word & 0x3fff) | (((offset + 131071) as u32) << 14);
        Ok(())
    }

    fn here(&mut self) -> usize {
        self.fs().code.len()
    }

    // ---- scopes ----

    fn open_block(&mut self, is_loop: bool) {
        let n = self.fs().locals.len();
        self.fs().blocks.push(BlockScope { nactive: n, is_loop, breaks: Vec::new(), labels: Vec::new(), gotos: Vec::new(), upvalue: false });
    }

    fn close_block(&mut self) -> Result<()> {
        let block = self.fs().blocks.pop().context("block")?;
        let captured = self.fs().locals[block.nactive..].iter().any(|l| l.captured);
        // Resolve gotos to labels of this block; pass the rest outwards.
        let mut pending = Vec::new();
        for (name, pc, active, line) in block.gotos {
            match block.labels.iter().find(|(n, _, _)| *n == name) {
                Some((_, target, label_active)) => {
                    ensure!(*label_active <= active || *target >= self.here(),
                        "<goto {name}> at line {line} jumps into the scope of a local");
                    self.patch(pc, *target)?;
                    if *label_active < active {
                        self.set_close(pc, *label_active)?;
                    }
                }
                None => pending.push((name, pc, active.min(block.nactive), line)),
            }
        }
        let reg = self.fs().locals.get(block.nactive).map(|l| usize::from(l.reg));
        if captured && let Some(reg) = reg {
            // Close the block's captured locals on the fall-through path.
            self.emit(asbx(JMP, reg + 1, 0));
        }
        let end = self.here();
        for b in &block.breaks {
            self.patch(*b, end)?;
            if captured && let Some(reg) = reg {
                let fs = self.fs();
                fs.code[*b] = (fs.code[*b] & !(0xff << 6)) | (((reg + 1) as u32) << 6);
            }
        }
        let nactive = block.nactive;
        let fs = self.fs();
        fs.locals.truncate(nactive);
        fs.free = fs.locals.last().map_or(0, |l| usize::from(l.reg) + 1).max(usize::from(fs.params));
        if let Some(outer) = fs.blocks.last_mut() {
            outer.gotos.extend(pending);
        } else {
            ensure!(pending.is_empty(), "no visible label '{}' for goto", pending[0].0);
        }
        let _ = block.upvalue;
        Ok(())
    }

    fn set_close(&mut self, pc: usize, active: usize) -> Result<()> {
        let reg = self.fs().locals.get(active).map(|l| usize::from(l.reg));
        if let Some(reg) = reg {
            let fs = self.fs();
            fs.code[pc] = (fs.code[pc] & !(0xff << 6)) | (((reg + 1) as u32) << 6);
        }
        Ok(())
    }

    fn add_local(&mut self, name: String) -> Result<u8> {
        let reg = self.reserve(1)?;
        self.fs().locals.push(Local { name, reg: reg as u8, captured: false });
        Ok(reg as u8)
    }

    /// Declare `names` on registers already holding their values.
    fn activate(&mut self, names: Vec<String>, first: usize) {
        for (n, name) in names.into_iter().enumerate() {
            self.fs().locals.push(Local { name, reg: (first + n) as u8, captured: false });
        }
        let fs = self.fs();
        fs.free = fs.locals.last().map_or(0, |l| usize::from(l.reg) + 1);
    }

    fn resolve(&mut self, name: &str) -> Result<Var> {
        let depth = self.funcs.len() - 1;
        Ok(match self.resolve_in(depth, name)? {
            Some(v) => v,
            None => Var::Global(name.to_owned()),
        })
    }

    fn resolve_in(&mut self, level: usize, name: &str) -> Result<Option<Var>> {
        let fs = &mut self.funcs[level];
        if let Some(l) = fs.locals.iter_mut().rev().find(|l| l.name == name) {
            return Ok(Some(Var::Local(l.reg)));
        }
        if let Some(i) = fs.upvalues.iter().position(|u| u.0 == name) {
            return Ok(Some(Var::Upvalue(i as u8)));
        }
        if level == 0 {
            return Ok(None);
        }
        let (instack, index) = match self.resolve_in(level - 1, name)? {
            None => return Ok(None),
            Some(Var::Local(reg)) => {
                let parent = &mut self.funcs[level - 1];
                if let Some(l) = parent.locals.iter_mut().rev().find(|l| l.reg == reg && l.name == name) {
                    l.captured = true;
                }
                (true, reg)
            }
            Some(Var::Upvalue(i)) => (false, i),
            Some(Var::Global(_)) => unreachable!(),
        };
        let fs = &mut self.funcs[level];
        ensure!(fs.upvalues.len() < 255, "too many upvalues");
        fs.upvalues.push((name.to_owned(), instack, index));
        Ok(Some(Var::Upvalue((fs.upvalues.len() - 1) as u8)))
    }

    // ---- expressions ----

    /// An RK operand: a constant index | 256 or a register.
    fn rk(&mut self, e: &Expr) -> Result<u32> {
        let k = match e {
            Expr::Nil => Some(Constant::Nil),
            Expr::True => Some(Constant::Bool(true)),
            Expr::False => Some(Constant::Bool(false)),
            Expr::Int(v) => Some(Constant::Int(*v)),
            Expr::Num(v) => Some(Constant::Num(*v)),
            Expr::Str(s) => Some(Constant::Str(Arc::from(s.as_slice()))),
            _ => None,
        };
        if let Some(k) = k {
            let i = self.constant(k)?;
            if i < 256 {
                return Ok(i | 256);
            }
        }
        Ok(self.any_reg(e)? as u32)
    }

    /// The value of `e` in some register (its local, or a new temporary).
    fn any_reg(&mut self, e: &Expr) -> Result<usize> {
        if let Expr::Name(n) = e
            && let Var::Local(r) = self.resolve(n)?
        {
            return Ok(usize::from(r));
        }
        let r = self.reserve(1)?;
        self.to_reg(e, r)?;
        Ok(r)
    }

    fn number_const(&self, v: f64) -> Constant {
        Constant::Num(v)
    }

    /// Evaluate `e` into register `r` (one value).
    fn to_reg(&mut self, e: &Expr, r: usize) -> Result<()> {
        let free = self.fs().free;
        match e {
            Expr::Nil => {
                self.emit(abc(LOADNIL, r, 0, 0));
            }
            Expr::True => {
                self.emit(abc(LOADBOOL, r, 1, 0));
            }
            Expr::False => {
                self.emit(abc(LOADBOOL, r, 0, 0));
            }
            Expr::Int(v) => {
                let c = if self.dialect == Dialect::Lua53 { Constant::Int(*v) } else { self.number_const(*v as f64) };
                let k = self.constant(c)?;
                self.load_k(r, k);
            }
            Expr::Num(v) => {
                let k = self.constant(Constant::Num(*v))?;
                self.load_k(r, k);
            }
            Expr::Str(s) => {
                let k = self.str_const(s)?;
                self.load_k(r, k);
            }
            Expr::Vararg => {
                self.emit(abc(VARARG, r, 2, 0));
            }
            Expr::Paren(inner) => self.to_reg(inner, r)?,
            Expr::Function(body) => {
                let index = self.function(body)?;
                self.emit(abx(CLOSURE, r, index));
            }
            Expr::Table(fields) => self.table(fields, r)?,
            Expr::Name(n) => match self.resolve(n)? {
                Var::Local(l) => {
                    if usize::from(l) != r {
                        self.emit(abc(MOVE, r, u32::from(l), 0));
                    }
                }
                Var::Upvalue(u) => {
                    self.emit(abc(GETUPVAL, r, u32::from(u), 0));
                }
                Var::Global(name) => self.get_global(&name, r)?,
            },
            Expr::Index(t, k) => {
                let tr = self.any_reg(t)?;
                let kr = self.rk(k)?;
                self.emit(abc(GETTABLE, r, tr as u32, kr));
            }
            Expr::Call(..) | Expr::Method(..) => {
                self.call(e, r, 1)?;
            }
            Expr::Un(op, x) => {
                let xr = self.any_reg(x)?;
                let code = match *op {
                    "not" => NOT,
                    "-" => UNM,
                    "#" => LEN,
                    _ => BNOT,
                };
                self.emit(abc(code, r, xr as u32, 0));
            }
            Expr::Bin("and", a, b) | Expr::Bin("or", a, b) => {
                let is_and = matches!(e, Expr::Bin("and", ..));
                self.to_reg(a, r)?;
                self.fs().free = free.max(r + 1);
                self.emit(abc(TEST, r, 0, u32::from(!is_and)));
                let j = self.jump();
                self.to_reg(b, r)?;
                let end = self.here();
                self.patch(j, end)?;
            }
            Expr::Bin(op @ ("==" | "~=" | "<" | "<=" | ">" | ">="), a, b) => {
                let (code, flag, swap) = match *op {
                    "==" => (EQ, 1, false),
                    "~=" => (EQ, 0, false),
                    "<" => (LT, 1, false),
                    "<=" => (LE, 1, false),
                    ">" => (LT, 1, true),
                    _ => (LE, 1, true),
                };
                let x = self.rk(a)?;
                let y = self.rk(b)?;
                let (x, y) = if swap { (y, x) } else { (x, y) };
                self.emit(abc(code, flag, x, y));
                self.emit(asbx(JMP, 0, 1));
                self.emit(abc(LOADBOOL, r, 0, 1));
                self.emit(abc(LOADBOOL, r, 1, 0));
            }
            Expr::Bin("..", _, _) => {
                // Flatten the right-associative chain into consecutive registers.
                let mut parts = Vec::new();
                let mut cur = e;
                while let Expr::Bin("..", l, rr) = cur {
                    parts.push(&**l);
                    cur = rr;
                }
                parts.push(cur);
                let first = self.reserve(parts.len())?;
                for (n, p) in parts.iter().enumerate() {
                    self.to_reg(p, first + n)?;
                    self.fs().free = first + n + 1;
                }
                self.emit(abc(CONCAT, r, first as u32, (first + parts.len() - 1) as u32));
            }
            Expr::Bin(op, a, b) => {
                let code = arith_op(op).with_context(|| format!("unknown operator {op}"))?;
                let x = self.rk(a)?;
                let y = self.rk(b)?;
                self.emit(abc(code, r, x, y));
            }
        }
        self.fs().free = free.max(r + 1);
        Ok(())
    }

    fn env(&mut self) -> Result<Var> {
        self.resolve("_ENV")
    }

    fn get_global(&mut self, name: &str, r: usize) -> Result<()> {
        let k = self.str_const(name.as_bytes())?;
        let key = if k < 256 { k | 256 } else {
            self.load_k(r, k);
            r as u32
        };
        match self.env()? {
            Var::Upvalue(u) => {
                self.emit(abc(GETTABUP, r, u32::from(u), key));
            }
            Var::Local(l) => {
                self.emit(abc(GETTABLE, r, u32::from(l), key));
            }
            Var::Global(_) => bail!("no _ENV"),
        }
        Ok(())
    }

    fn set_global(&mut self, name: &str, value: u32) -> Result<()> {
        let k = self.str_const(name.as_bytes())?;
        let key = if k < 256 { k | 256 } else {
            let r = self.reserve(1)?;
            self.load_k(r, k);
            r as u32
        };
        match self.env()? {
            Var::Upvalue(u) => {
                self.emit(abc(SETTABUP, usize::from(u), key, value));
            }
            Var::Local(l) => {
                self.emit(abc(SETTABLE, usize::from(l), key, value));
            }
            Var::Global(_) => bail!("no _ENV"),
        }
        Ok(())
    }

    fn table(&mut self, fields: &[Field], r: usize) -> Result<()> {
        let narray = fields.iter().filter(|f| matches!(f, Field::Pos(_))).count();
        let nhash = fields.len() - narray;
        let pc = self.emit(abc(NEWTABLE, r, fb(narray), fb(nhash)));
        let _ = pc;
        self.fs().free = r + 1;
        let mut pending = 0usize;
        let mut flushed = 0usize;
        for (i, f) in fields.iter().enumerate() {
            match f {
                Field::Named(k, v) => {
                    let save = self.fs().free;
                    let kr = self.rk(k)?;
                    let vr = self.rk(v)?;
                    self.emit(abc(SETTABLE, r, kr, vr));
                    self.fs().free = save;
                }
                Field::Pos(v) => {
                    let slot = r + 1 + pending;
                    let last = i == fields.len() - 1;
                    self.reserve(1)?;
                    if last && is_multi(v) {
                        self.multi(v, slot, -1)?;
                        self.setlist(r, flushed / 50 + 1, 0)?;
                        return Ok(());
                    }
                    self.to_reg(v, slot)?;
                    self.fs().free = slot + 1;
                    pending += 1;
                    if pending == 50 {
                        self.setlist(r, flushed / 50 + 1, 50)?;
                        flushed += 50;
                        pending = 0;
                        self.fs().free = r + 1;
                    }
                }
            }
        }
        if pending > 0 {
            self.setlist(r, flushed / 50 + 1, pending as u32)?;
        }
        self.fs().free = r + 1;
        Ok(())
    }

    fn setlist(&mut self, r: usize, block: usize, count: u32) -> Result<()> {
        if block < 512 {
            self.emit(abc(SETLIST, r, count, block as u32));
        } else {
            self.emit(abc(SETLIST, r, count, 0));
            self.emit(EXTRAARG | (block as u32) << 6);
        }
        self.fs().free = r + 1;
        Ok(())
    }

    /// A call whose function and results start at register `r`; `want`
    /// results (-1 = all, leaving `top` set).
    fn call(&mut self, e: &Expr, r: usize, want: i32) -> Result<()> {
        let line = self.line;
        let (args, call_line) = match e {
            Expr::Call(f, args, l) => {
                self.fs().free = r;
                self.reserve(1)?;
                self.to_reg(f, r)?;
                (args, *l)
            }
            Expr::Method(obj, name, args, l) => {
                self.fs().free = r;
                self.reserve(2)?;
                let or = self.any_reg(obj)?;
                let k = self.str_const(name)?;
                let key = if k < 256 { k | 256 } else {
                    let t = self.reserve(1)?;
                    self.load_k(t, k);
                    t as u32
                };
                self.emit(abc(SELF_, r, or as u32, key));
                (args, *l)
            }
            _ => bail!("not a call"),
        };
        let first_arg = r + if matches!(e, Expr::Method(..)) { 2 } else { 1 };
        self.fs().free = first_arg;
        let mut nargs: i32 = if matches!(e, Expr::Method(..)) { 1 } else { 0 };
        let mut open = false;
        for (i, a) in args.iter().enumerate() {
            let slot = self.reserve(1)?;
            if i == args.len() - 1 && is_multi(a) {
                self.multi(a, slot, -1)?;
                open = true;
            } else {
                self.to_reg(a, slot)?;
                self.fs().free = slot + 1;
            }
            nargs += 1;
        }
        self.line = call_line;
        let b = if open { 0 } else { (nargs + 1) as u32 };
        self.emit(abc(CALL, r, b, (want + 1) as u32));
        self.line = line;
        self.fs().free = r + want.max(1) as usize;
        Ok(())
    }

    /// A multi-value expression (call or `...`) into `r..`.
    fn multi(&mut self, e: &Expr, r: usize, want: i32) -> Result<()> {
        match e {
            Expr::Vararg => {
                self.emit(abc(VARARG, r, (want + 1) as u32, 0));
                Ok(())
            }
            _ => self.call(e, r, want),
        }
    }

    /// Evaluate `exprs` into `n` consecutive registers starting at `first`.
    fn expr_list_to(&mut self, exprs: &[Expr], first: usize, n: usize) -> Result<()> {
        for (i, e) in exprs.iter().enumerate() {
            let slot = first + i;
            if i == exprs.len() - 1 && is_multi(e) {
                let want = n as i32 - i as i32;
                if want > 0 {
                    self.fs().free = slot;
                    self.reserve(want as usize)?;
                    self.multi(e, slot, want)?;
                } else {
                    // Evaluated for effects; results dropped.
                    self.fs().free = slot;
                    self.reserve(1)?;
                    self.multi(e, slot, 0)?;
                }
                self.fs().free = first + n;
                return Ok(());
            }
            if i < n {
                self.fs().free = slot;
                self.reserve(1)?;
                self.to_reg(e, slot)?;
            } else {
                let t = self.reserve(1)?;
                self.to_reg(e, t)?;
                self.fs().free = first + n;
            }
        }
        if exprs.len() < n {
            let from = first + exprs.len();
            self.fs().free = from;
            self.reserve(n - exprs.len())?;
            self.emit(abc(LOADNIL, from, (n - exprs.len() - 1) as u32, 0));
        }
        self.fs().free = first + n;
        Ok(())
    }

    // ---- functions ----

    fn function(&mut self, body: &FuncBody) -> Result<u32> {
        let line = self.line;
        self.funcs.push(FuncState {
            code: Vec::new(),
            lines: Vec::new(),
            constants: Vec::new(),
            const_index: HashMap::new(),
            upvalues: Vec::new(),
            protos: Vec::new(),
            locals: Vec::new(),
            blocks: Vec::new(),
            free: 0,
            max: 2,
            params: 0,
            vararg: body.vararg,
            line: body.line,
        });
        self.open_block(false);
        for p in &body.params {
            self.add_local(p.clone())?;
        }
        self.fs().params = body.params.len() as u8;
        let compat = body.vararg && !body.uses_vararg && self.dialect == Dialect::Lua51;
        if compat {
            self.add_local("arg".into())?;
        }
        self.block(&body.body)?;
        self.line = body.end_line;
        self.emit(abc(RETURN, 0, 1, 0));
        self.close_block()?;
        let fs = self.funcs.pop().context("function state")?;
        let proto = Proto {
            source: Some(self.source.clone()),
            line: fs.line,
            params: fs.params,
            vararg: fs.vararg,
            stack: fs.max.max(2) as u8,
            code: fs.code,
            constants: fs.constants,
            env_upvalue: fs.upvalues.iter().position(|u| u.0 == "_ENV").map(|i| i as u8),
            upvalues: fs.upvalues.into_iter().map(|(_, instack, idx)| (instack, idx)).collect(),
            protos: fs.protos,
            lines: fs.lines,
            compat_arg: compat,
        };
        self.line = line;
        let parent = self.fs();
        parent.protos.push(Arc::new(proto));
        Ok((parent.protos.len() - 1) as u32)
    }

    // ---- statements ----

    fn block(&mut self, block: &Block) -> Result<()> {
        for s in block {
            self.stat(s)?;
        }
        Ok(())
    }

    fn reset_free(&mut self) {
        let fs = self.fs();
        fs.free = fs.locals.last().map_or(0, |l| usize::from(l.reg) + 1).max(usize::from(fs.params));
    }

    fn stat(&mut self, s: &Stat) -> Result<()> {
        self.reset_free();
        match s {
            Stat::Local(names, exprs, line) => {
                self.line = *line;
                let first = self.fs().free;
                self.expr_list_to(exprs, first, names.len())?;
                self.activate(names.clone(), first);
            }
            Stat::LocalFunction(name, body, line) => {
                self.line = *line;
                let r = self.add_local(name.clone())?;
                let index = self.function(body)?;
                self.emit(abx(CLOSURE, usize::from(r), index));
            }
            Stat::Function(target, body, line) => {
                self.line = *line;
                let assign = Stat::Assign(vec![target.clone()], vec![Expr::Function(body.clone())], *line);
                self.stat(&assign)?;
            }
            Stat::Assign(targets, exprs, line) => {
                self.line = *line;
                self.assign(targets, exprs)?;
            }
            Stat::Call(e, line) => {
                self.line = *line;
                let r = self.fs().free;
                self.call(e, r, 0)?;
            }
            Stat::Do(block) => {
                self.open_block(false);
                self.block(block)?;
                self.close_block()?;
            }
            Stat::While(cond, block, line) => {
                self.line = *line;
                let start = self.here();
                let exit = self.cond_jump(cond)?;
                self.open_block(true);
                self.open_block(false);
                self.block(block)?;
                self.close_block()?;
                let back = self.jump();
                self.patch(back, start)?;
                let end = self.here();
                self.patch(exit, end)?;
                self.close_block()?;
            }
            Stat::Repeat(block, cond, line) => {
                self.line = *line;
                let start = self.here();
                self.open_block(true);
                self.open_block(false);
                self.block(block)?;
                // `until` sees the body's locals.
                let captured = {
                    let fs = self.funcs.last().unwrap();
                    let nactive = fs.blocks.last().unwrap().nactive;
                    fs.locals[nactive..].iter().find(|l| l.captured).map(|l| l.reg)
                };
                self.reset_free();
                let r = self.reserve(1)?;
                self.to_reg(cond, r)?;
                // A true condition skips the backward jump.
                self.emit(abc(TEST, r, 0, 0));
                let back = self.jump();
                if let Some(reg) = captured {
                    let fs = self.fs();
                    fs.code[back] = (fs.code[back] & !(0xff << 6)) | ((u32::from(reg) + 1) << 6);
                }
                self.patch(back, start)?;
                self.close_block()?;
                self.close_block()?;
            }
            Stat::If(arms, otherwise, line) => {
                self.line = *line;
                let mut ends = Vec::new();
                for (n, (cond, block)) in arms.iter().enumerate() {
                    let skip = self.cond_jump(cond)?;
                    self.open_block(false);
                    self.block(block)?;
                    self.close_block()?;
                    let last = n == arms.len() - 1 && otherwise.is_none();
                    if !last {
                        ends.push(self.jump());
                    }
                    let next = self.here();
                    self.patch(skip, next)?;
                }
                if let Some(block) = otherwise {
                    self.open_block(false);
                    self.block(block)?;
                    self.close_block()?;
                }
                let end = self.here();
                for j in ends {
                    self.patch(j, end)?;
                }
            }
            Stat::NumFor(var, start, limit, step, block, line) => {
                self.line = *line;
                self.open_block(true);
                let base = self.fs().free;
                let step = step.clone().unwrap_or(Expr::Int(1));
                self.expr_list_to(&[start.clone(), limit.clone(), step], base, 3)?;
                self.activate(vec!["(for index)".into(), "(for limit)".into(), "(for step)".into()], base);
                let prep = self.emit(asbx(FORPREP, base, 0));
                self.open_block(false);
                self.add_local(var.clone())?;
                self.block(block)?;
                self.close_block()?;
                let lp = self.here();
                self.patch(prep, lp)?;
                let word = self.emit(asbx(FORLOOP, base, 0));
                self.patch(word, prep + 1)?;
                self.close_block()?;
            }
            Stat::GenFor(names, exprs, block, line) => {
                self.line = *line;
                self.open_block(true);
                let base = self.fs().free;
                self.expr_list_to(exprs, base, 3)?;
                self.activate(vec!["(for generator)".into(), "(for state)".into(), "(for control)".into()], base);
                let prep = self.jump();
                self.open_block(false);
                for n in names {
                    self.add_local(n.clone())?;
                }
                let body = self.here();
                self.block(block)?;
                self.close_block()?;
                let call = self.here();
                self.patch(prep, call)?;
                self.line = *line;
                self.emit(abc(TFORCALL, base, 0, names.len() as u32));
                let lp = self.emit(asbx(TFORLOOP, base + 2, 0));
                self.patch(lp, body)?;
                self.close_block()?;
            }
            Stat::Return(exprs, line) => {
                self.line = *line;
                self.ret(exprs)?;
            }
            Stat::Break(line) => {
                self.line = *line;
                let j = self.jump();
                let fs = self.fs();
                let block = fs.blocks.iter_mut().rev().find(|b| b.is_loop).with_context(|| format!("break outside a loop at line {line}"))?;
                block.breaks.push(j);
            }
            Stat::Goto(name, line) => {
                self.line = *line;
                let j = self.jump();
                let active = self.fs().locals.len();
                // A backward label is visible in this or an enclosing block.
                let found = self.fs().blocks.iter().rev().find_map(|b| b.labels.iter().find(|l| &l.0 == name).map(|l| (l.1, l.2)));
                match found {
                    Some((target, label_active)) => {
                        self.patch(j, target)?;
                        if label_active < active {
                            self.set_close(j, label_active)?;
                        }
                    }
                    None => self.fs().blocks.last_mut().unwrap().gotos.push((name.clone(), j, active, *line)),
                }
            }
            Stat::Label(name) => {
                let here = self.here();
                let active = self.fs().locals.len();
                let block = self.fs().blocks.last_mut().unwrap();
                ensure!(!block.labels.iter().any(|l| &l.0 == name), "label '{name}' already defined");
                block.labels.push((name.clone(), here, active));
                // Forward gotos of this block to this label.
                let gotos = std::mem::take(&mut block.gotos);
                let mut keep = Vec::new();
                for g in gotos {
                    if &g.0 == name {
                        self.patch(g.1, here)?;
                    } else {
                        keep.push(g);
                    }
                }
                self.fs().blocks.last_mut().unwrap().gotos = keep;
            }
        }
        Ok(())
    }

    /// Jump taken when `cond` is false.
    fn cond_jump(&mut self, cond: &Expr) -> Result<usize> {
        let save = self.fs().free;
        let r = match cond {
            Expr::Name(n) => match self.resolve(n)? {
                Var::Local(l) => usize::from(l),
                _ => {
                    let r = self.reserve(1)?;
                    self.to_reg(cond, r)?;
                    r
                }
            },
            _ => {
                let r = self.reserve(1)?;
                self.to_reg(cond, r)?;
                r
            }
        };
        self.emit(abc(TEST, r, 0, 0));
        let j = self.jump();
        self.fs().free = save;
        Ok(j)
    }

    fn ret(&mut self, exprs: &[Expr]) -> Result<()> {
        if exprs.len() == 1 {
            match &exprs[0] {
                e @ (Expr::Call(..) | Expr::Method(..)) => {
                    let r = self.fs().free;
                    self.call(e, r, -1)?;
                    // CALL with C = 0 became TAILCALL.
                    let fs = self.fs();
                    let last = fs.code.len() - 1;
                    fs.code[last] = (fs.code[last] & !0x3f) | TAILCALL;
                    fs.code[last] &= !(0x1ff << 14);
                    self.emit(abc(RETURN, r, 0, 0));
                    return Ok(());
                }
                Expr::Name(n) => {
                    if let Var::Local(l) = self.resolve(n)? {
                        self.emit(abc(RETURN, usize::from(l), 2, 0));
                        return Ok(());
                    }
                }
                _ => {}
            }
        }
        let first = self.fs().free;
        let open = exprs.last().is_some_and(is_multi);
        if open {
            for (i, e) in exprs.iter().enumerate() {
                let slot = first + i;
                self.fs().free = slot;
                self.reserve(1)?;
                if i == exprs.len() - 1 {
                    self.multi(e, slot, -1)?;
                } else {
                    self.to_reg(e, slot)?;
                }
            }
            self.emit(abc(RETURN, first, 0, 0));
        } else {
            self.expr_list_to(exprs, first, exprs.len())?;
            self.emit(abc(RETURN, first, exprs.len() as u32 + 1, 0));
        }
        Ok(())
    }

    fn assign(&mut self, targets: &[Expr], exprs: &[Expr]) -> Result<()> {
        // Single local target: evaluate straight into its register.
        if targets.len() == 1 && exprs.len() == 1 {
            match &targets[0] {
                Expr::Name(n) => match self.resolve(n)? {
                    // Calls, constructors and `and`/`or` leave intermediate
                    // values in the destination register that a later operand
                    // may still read (`time = init[time] or time`), so they go
                    // through a temporary.
                    Var::Local(l)
                        if matches!(
                            &exprs[0],
                            Expr::Call(..)
                                | Expr::Method(..)
                                | Expr::Table(_)
                                | Expr::Paren(_)
                                | Expr::Bin("and", ..)
                                | Expr::Bin("or", ..)
                        ) =>
                    {
                        let t = self.reserve(1)?;
                        self.to_reg(&exprs[0], t)?;
                        self.emit(abc(MOVE, usize::from(l), t as u32, 0));
                        return Ok(());
                    }
                    Var::Local(l) => return self.to_reg(&exprs[0], usize::from(l)),
                    Var::Upvalue(u) => {
                        let r = self.any_reg(&exprs[0])?;
                        self.emit(abc(SETUPVAL, r, u32::from(u), 0));
                        return Ok(());
                    }
                    Var::Global(name) => {
                        let v = self.rk(&exprs[0])?;
                        return self.set_global(&name, v);
                    }
                },
                Expr::Index(t, k) => {
                    let tr = self.any_reg(t)?;
                    let kr = self.rk(k)?;
                    let vr = self.rk(&exprs[0])?;
                    self.emit(abc(SETTABLE, tr, kr, vr));
                    return Ok(());
                }
                _ => bail!("cannot assign"),
            }
        }
        // Table and key operands first, left to right, then the values.
        let mut places = Vec::new();
        for t in targets {
            match t {
                Expr::Index(table, key) => {
                    let tr = self.reserve(1)?;
                    self.to_reg(table, tr)?;
                    let kr = self.reserve(1)?;
                    self.to_reg(key, kr)?;
                    places.push(Some((tr, kr)));
                }
                _ => places.push(None),
            }
        }
        let first = self.fs().free;
        self.expr_list_to(exprs, first, targets.len())?;
        for (n, t) in targets.iter().enumerate().rev() {
            let v = (first + n) as u32;
            match (t, places[n]) {
                (_, Some((tr, kr))) => {
                    self.emit(abc(SETTABLE, tr, kr as u32, v));
                }
                (Expr::Name(name), None) => match self.resolve(name)? {
                    Var::Local(l) => {
                        self.emit(abc(MOVE, usize::from(l), v, 0));
                    }
                    Var::Upvalue(u) => {
                        self.emit(abc(SETUPVAL, v as usize, u32::from(u), 0));
                    }
                    Var::Global(g) => self.set_global(&g, v)?,
                },
                _ => bail!("cannot assign"),
            }
        }
        Ok(())
    }
}

fn is_multi(e: &Expr) -> bool {
    matches!(e, Expr::Call(..) | Expr::Method(..) | Expr::Vararg)
}

/// `luaO_int2fb`: the "floating point byte" table size hint.
fn fb(x: usize) -> u32 {
    let mut x = x as u32;
    let mut e = 0;
    if x < 8 {
        return x;
    }
    while x >= 0x10 {
        x = (x + 1) >> 1;
        e += 1;
    }
    ((e + 1) << 3) | (x - 8)
}

/// Compile `source` (`chunkname` like luaL_loadbuffer: `@file` or `=name`).
pub fn compile(source: &[u8], chunkname: &str, dialect: Dialect) -> Result<Arc<Proto>> {
    let mut source = source;
    if source.starts_with(b"\xef\xbb\xbf") {
        source = &source[3..];
    }
    if source.first() == Some(&b'#') {
        // Skip a shebang line, keeping the line count.
        let end = source.iter().position(|b| *b == b'\n').unwrap_or(source.len());
        let mut owned = vec![b' '; end];
        owned.extend_from_slice(&source[end..]);
        return compile(&owned, chunkname, dialect);
    }
    let name = crate::interp::short_source(Some(chunkname.as_bytes()));
    let lex = Lexer { src: source, at: 0, line: 1 };
    let mut p = Parser { lex, tok: Tok::Eof, line: 1, ahead: None, dialect, vararg_stack: vec![false] };
    let body = (|| {
        p.advance()?;
        let block = p.block()?;
        ensure!(matches!(p.tok, Tok::Eof), "'<eof>' expected near {}", p.describe());
        Ok(block)
    })()
    .map_err(|e: anyhow::Error| anyhow::Error::new(crate::interp::LuaError(crate::value::Value::str(&format!("{name}:{}: {e}", p.line)))))?;
    let mut c = Compiler { funcs: Vec::new(), source: Arc::from(chunkname.as_bytes()), dialect, line: 1 };
    c.funcs.push(FuncState {
        code: Vec::new(),
        lines: Vec::new(),
        constants: Vec::new(),
        const_index: HashMap::new(),
        upvalues: vec![("_ENV".into(), true, 0)],
        protos: Vec::new(),
        locals: Vec::new(),
        blocks: Vec::new(),
        free: 0,
        max: 2,
        params: 0,
        vararg: true,
        line: 0,
    });
    let result = (|| -> Result<()> {
        c.open_block(false);
        c.block(&body)?;
        c.emit(abc(RETURN, 0, 1, 0));
        c.close_block()
    })();
    result.map_err(|e| anyhow::Error::new(crate::interp::LuaError(crate::value::Value::str(&format!("{name}:{}: {e}", c.line)))))?;
    let fs = c.funcs.pop().context("main")?;
    Ok(Arc::new(Proto {
        source: Some(c.source.clone()),
        line: 0,
        params: 0,
        vararg: true,
        stack: fs.max.max(2) as u8,
        code: fs.code,
        constants: fs.constants,
        upvalues: vec![(true, 0)],
        protos: fs.protos,
        lines: fs.lines,
        compat_arg: false,
        env_upvalue: Some(0),
    }))
}
