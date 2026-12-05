//! UTF-16 regular-expression interpreter. Matching and repetition use explicit
//! work stacks, retain capture histories, and charge every transition.
use super::*;

pub(super) const IGNORE_CASE: i32 = 1;
const MULTILINE: i32 = 2;
const EXPLICIT: i32 = 4;
const SINGLELINE: i32 = 16;
const WHITESPACE: i32 = 32;
pub(super) const RTL: i32 = 64;
const ECMA: i32 = 256;
pub(super) const INVARIANT: i32 = 512;
const NONBACKTRACKING: i32 = 1024;

#[derive(Clone, Debug)]
enum Node {
    Empty,
    Atom(Atom, i32),
    Sequence(Vec<Node>),
    Alternative(Vec<Node>),
    Capture(String, Option<String>, Box<Node>),
    Repeat(Box<Node>, usize, Option<usize>, bool),
    Backref(String, i32, usize),
    NumericBackref(String, i32, usize),
    Look(Box<Node>, bool, bool),
    Atomic(Box<Node>),
    Conditional(String, Box<Node>, Box<Node>),
    AssertionConditional(Box<Node>, Box<Node>, Box<Node>),
}
#[derive(Clone, Debug)]
enum Atom {
    Literal(u16),
    Any,
    Class(Class),
    Anchor(u8),
}
#[derive(Debug)]
struct Class {
    negate: bool,
    terms: Vec<Term>,
    subtract: Option<Box<Class>>,
}
#[derive(Clone, Debug)]
enum Term {
    Range(u16, u16),
    Digit(bool),
    Space(bool),
    Word(bool),
    Category(String, bool),
}
#[derive(Clone, Debug)]
enum Op {
    Atom(Atom, i32),
    Split(usize, usize),
    Jump(usize),
    CaptureStart(usize),
    CaptureEnd(usize),
    Balance(Option<usize>, usize),
    Backref(usize, i32),
    RepeatEnter(usize),
    RepeatTest {
        id: usize,
        min: usize,
        max: Option<usize>,
        lazy: bool,
        end: usize,
    },
    RepeatEnd {
        id: usize,
        test: usize,
        end: usize,
        min: usize,
    },
    Look(usize, bool, bool),
    Atomic(usize),
    Conditional(usize, usize),
    AssertionConditional(usize, usize),
    Accept,
}
#[derive(Clone, Debug)]
pub(super) struct Program {
    code: Vec<Op>,
    subprograms: Vec<Vec<Op>>,
    pub names: Vec<String>,
    pub numbers: Vec<usize>,
    pub options: i32,
    repeats: usize,
}
#[derive(Clone, Debug)]
pub(super) struct Found {
    pub start: usize,
    pub end: usize,
    pub captures: Vec<Vec<(usize, usize)>>,
    pub managed: Option<Value>,
    pub next: Option<i32>,
}

fn syntax(message: &str) -> Error {
    managed(
        "System.Text.RegularExpressions.RegexParseException",
        message,
    )
}

enum GroupKind {
    Plain,
    Capture(String, Option<String>),
    Look(bool, bool),
    Atomic,
    Conditional(String),
    ConditionTest(bool, bool),
    AssertionConditional(Box<Node>),
}

struct Parser<'a> {
    pattern: &'a [u16],
    at: usize,
    options: i32,
    unnamed: usize,
    explicit_numbers: Vec<usize>,
    named: Vec<String>,
}
impl Parser<'_> {
    fn peek(&self) -> Option<u16> {
        self.pattern.get(self.at).copied()
    }
    fn take(&mut self) -> Option<u16> {
        let c = self.peek();
        self.at += usize::from(c.is_some());
        c
    }
    fn eat(&mut self, c: u8) -> bool {
        if self.peek() == Some(u16::from(c)) {
            self.at += 1;
            true
        } else {
            false
        }
    }
    fn require(&mut self, c: u8) -> Result<()> {
        if self.eat(c) {
            Ok(())
        } else {
            Err(syntax(
                "Unrecognized or incomplete regular-expression construct.",
            ))
        }
    }
    fn skip(&mut self) -> Result<()> {
        loop {
            if self.options & WHITESPACE != 0 {
                while self
                    .peek()
                    .is_some_and(|c| matches!(c, 9 | 10 | 12 | 13 | 32))
                {
                    self.at += 1
                }
                if self.eat(b'#') {
                    while self.peek().is_some_and(|c| c != 10) {
                        self.at += 1
                    }
                    continue;
                }
            }
            if self.pattern.get(self.at..self.at + 3) == Some(&[40, 63, 35]) {
                self.at += 3;
                while self.peek().is_some_and(|c| c != 41) {
                    self.at += 1
                }
                if !self.eat(b')') {
                    return Err(syntax("Unterminated comment."));
                }
                continue;
            }
            return Ok(());
        }
    }
    fn expression(&mut self) -> Result<Node> {
        struct Frame {
            kind: GroupKind,
            options: i32,
            sequence: Vec<Node>,
            alternatives: Vec<Node>,
        }
        fn finish(mut frame: Frame) -> Node {
            frame.alternatives.push(if frame.sequence.len() == 1 {
                frame.sequence.pop().unwrap()
            } else {
                Node::Sequence(frame.sequence)
            });
            let child = if frame.alternatives.len() == 1 {
                frame.alternatives.pop().unwrap()
            } else {
                Node::Alternative(frame.alternatives)
            };
            match frame.kind {
                GroupKind::Plain => child,
                GroupKind::Capture(name, balance) => Node::Capture(name, balance, Box::new(child)),
                GroupKind::Look(positive, behind) | GroupKind::ConditionTest(positive, behind) => {
                    Node::Look(Box::new(child), positive, behind)
                }
                GroupKind::Atomic => Node::Atomic(Box::new(child)),
                GroupKind::Conditional(name) => {
                    let (yes, no) = if let Node::Alternative(mut branches) = child {
                        let no = branches.pop().unwrap();
                        (branches.pop().unwrap_or(Node::Empty), no)
                    } else {
                        (child, Node::Empty)
                    };
                    Node::Conditional(name, Box::new(yes), Box::new(no))
                }
                GroupKind::AssertionConditional(test) => {
                    let (yes, no) = if let Node::Alternative(mut branches) = child {
                        let no = branches.pop().unwrap();
                        (branches.pop().unwrap_or(Node::Empty), no)
                    } else {
                        (child, Node::Empty)
                    };
                    Node::AssertionConditional(test, Box::new(yes), Box::new(no))
                }
            }
        }
        let mut frames = vec![Frame {
            kind: GroupKind::Plain,
            options: self.options,
            sequence: vec![],
            alternatives: vec![],
        }];
        loop {
            self.skip()?;
            let node = match self.peek() {
                None => {
                    if frames.len() != 1 {
                        return Err(syntax("Unterminated group."));
                    }
                    return Ok(finish(frames.pop().unwrap()));
                }
                Some(124) => {
                    self.at += 1;
                    let frame = frames.last_mut().unwrap();
                    if matches!(
                        frame.kind,
                        GroupKind::Conditional(_) | GroupKind::AssertionConditional(_)
                    ) && !frame.alternatives.is_empty()
                    {
                        return Err(syntax("Too many conditional branches."));
                    }
                    let mut seq = std::mem::take(&mut frame.sequence);
                    frame.alternatives.push(if seq.len() == 1 {
                        seq.pop().unwrap()
                    } else {
                        Node::Sequence(seq)
                    });
                    continue;
                }
                Some(41) => {
                    if frames.len() == 1 {
                        return Err(syntax("Too many closing parentheses."));
                    }
                    self.at += 1;
                    let frame = frames.pop().unwrap();
                    self.options = frame.options;
                    if matches!(frame.kind, GroupKind::ConditionTest(..)) {
                        let before = frame.options;
                        let condition = finish(frame);
                        frames.push(Frame {
                            kind: GroupKind::AssertionConditional(Box::new(condition)),
                            options: before,
                            sequence: vec![],
                            alternatives: vec![],
                        });
                        continue;
                    }
                    finish(frame)
                }
                Some(40) => {
                    self.at += 1;
                    let before = self.options;
                    if let Some(kind) = self.open_group()? {
                        if frames.len() >= 1024 {
                            return Err(Error::ResourceLimit(
                                "regular-expression pattern nesting exceeds the parser limit"
                                    .into(),
                            ));
                        }
                        frames.push(Frame {
                            kind,
                            options: before,
                            sequence: vec![],
                            alternatives: vec![],
                        });
                    }
                    continue;
                }
                _ => self.atom()?,
            };
            self.skip()?;
            let node = match self.peek() {
                Some(42) => {
                    self.at += 1;
                    self.quantifier(node, 0, None)?
                }
                Some(43) => {
                    self.at += 1;
                    self.quantifier(node, 1, None)?
                }
                Some(63) => {
                    self.at += 1;
                    self.quantifier(node, 0, Some(1))?
                }
                Some(123) => {
                    let old = self.at;
                    self.at += 1;
                    if let Some(min) = self.decimal()? {
                        let max = if self.eat(b',') {
                            self.decimal()?
                        } else {
                            Some(min)
                        };
                        if self.eat(b'}') {
                            if max.is_some_and(|n| n < min) {
                                return Err(syntax("Illegal repetition interval."));
                            }
                            self.quantifier(node, min, max)?
                        } else {
                            self.at = old;
                            node
                        }
                    } else {
                        self.at = old;
                        node
                    }
                }
                _ => node,
            };
            frames.last_mut().unwrap().sequence.push(node);
        }
    }
    fn decimal(&mut self) -> Result<Option<usize>> {
        let mut result = None;
        while let Some(c @ 48..=57) = self.peek() {
            self.at += 1;
            let n = result
                .unwrap_or(0usize)
                .checked_mul(10)
                .and_then(|n| n.checked_add(usize::from(c - 48)))
                .filter(|n| *n <= i32::MAX as usize)
                .ok_or_else(|| syntax("Repetition or capture number is too large."))?;
            result = Some(n);
        }
        Ok(result)
    }
    fn quantifier(&mut self, node: Node, min: usize, max: Option<usize>) -> Result<Node> {
        let lazy = self.eat(b'?');
        if self.peek().is_some_and(|c| matches!(c, 42 | 43 | 63)) {
            return Err(syntax("Nested quantifier."));
        }
        Ok(Node::Repeat(Box::new(node), min, max, lazy))
    }
    fn atom(&mut self) -> Result<Node> {
        let c = self
            .take()
            .ok_or_else(|| syntax("Incomplete expression."))?;
        let atom = match c {
            40 => return Err(invalid("Regex group escaped the explicit parser stack")),
            91 => Atom::Class(self.class()?),
            92 => return self.escape(false),
            46 => Atom::Any,
            94 => Atom::Anchor(b'^'),
            36 => Atom::Anchor(b'$'),
            42 | 43 | 63 => return Err(syntax("Quantifier follows nothing.")),
            _ => Atom::Literal(c),
        };
        Ok(Node::Atom(atom, self.options))
    }
    fn group_name(&mut self, end: u8) -> Result<String> {
        let start = self.at;
        while self.peek().is_some_and(|c| c != u16::from(end)) {
            self.at += 1;
        }
        self.require(end)?;
        let units = &self.pattern[start..self.at - 1];
        if units.is_empty() {
            return Err(syntax("Invalid group name."));
        }
        String::from_utf16(units).map_err(|_| syntax("Invalid group name."))
    }
    fn declare(&mut self, name: &str) -> Result<()> {
        if let Ok(number) = name.parse::<usize>() {
            if number == 0 || number > i32::MAX as usize {
                return Err(syntax("Invalid capture number."));
            }
            if !self.explicit_numbers.contains(&number) {
                self.explicit_numbers.push(number);
            }
        } else {
            if name.is_empty()
                || !name.encode_utf16().all(|c| word(c, false))
                || name.as_bytes()[0].is_ascii_digit()
            {
                return Err(syntax("Invalid group name."));
            }
            if !self.named.iter().any(|x| x == name) {
                self.named.push(name.to_owned());
            }
        }
        Ok(())
    }
    fn open_group(&mut self) -> Result<Option<GroupKind>> {
        let mut capture = None;
        let mut balance = None;
        let mut kind = GroupKind::Plain;
        if self.eat(b'?') {
            match self.take() {
                Some(58) => {}
                Some(61) => kind = GroupKind::Look(true, false),
                Some(33) => kind = GroupKind::Look(false, false),
                Some(62) => kind = GroupKind::Atomic,
                Some(35) => {
                    while self.peek().is_some_and(|c| c != 41) {
                        self.at += 1
                    }
                    self.require(b')')?;
                    return Ok(None);
                }
                Some(60) => {
                    if self.eat(b'=') {
                        kind = GroupKind::Look(true, true)
                    } else if self.eat(b'!') {
                        kind = GroupKind::Look(false, true)
                    } else {
                        capture = Some(self.group_name(b'>')?)
                    }
                }
                Some(39) => capture = Some(self.group_name(b'\'')?),
                Some(40) => {
                    if self.eat(b'?') {
                        let (positive, behind) = match self.take() {
                            Some(61) => (true, false),
                            Some(33) => (false, false),
                            Some(60) => match self.take() {
                                Some(61) => (true, true),
                                Some(33) => (false, true),
                                _ => return Err(syntax("Invalid assertion condition.")),
                            },
                            _ => return Err(syntax("Invalid assertion condition.")),
                        };
                        kind = GroupKind::ConditionTest(positive, behind);
                    } else {
                        kind = GroupKind::Conditional(self.group_name(b')')?)
                    }
                }
                Some(c) => {
                    self.at -= 1;
                    if !matches!(c, 105 | 109 | 110 | 115 | 120 | 45) {
                        return Err(syntax("Unrecognized grouping construct."));
                    }
                    let mut enable = true;
                    loop {
                        let bit = match self.peek() {
                            Some(105) => IGNORE_CASE,
                            Some(109) => MULTILINE,
                            Some(110) => EXPLICIT,
                            Some(115) => SINGLELINE,
                            Some(120) => WHITESPACE,
                            Some(45) => {
                                self.at += 1;
                                enable = false;
                                continue;
                            }
                            _ => break,
                        };
                        self.at += 1;
                        if enable {
                            self.options |= bit
                        } else {
                            self.options &= !bit
                        }
                    }
                    if self.eat(b')') {
                        return Ok(None);
                    }
                    self.require(b':')?;
                }
                None => return Err(syntax("Unterminated group.")),
            }
        } else if self.options & EXPLICIT == 0 {
            self.unnamed += 1;
            capture = Some(format!("#{}", self.unnamed))
        }
        if let Some(mut name) = capture {
            if let Some((left, right)) = name
                .split_once('-')
                .map(|(a, b)| (a.to_owned(), b.to_owned()))
            {
                if right.is_empty() {
                    return Err(syntax("Invalid balancing group."));
                }
                name = left;
                balance = Some(right);
            }
            if !name.starts_with('#') && !name.is_empty() {
                self.declare(&name)?
            }
            kind = GroupKind::Capture(name, balance);
        }
        Ok(Some(kind))
    }
    fn escaped_unit(&mut self, c: u16) -> Result<u16> {
        Ok(match c {
            97 => 7,
            98 => 8,
            101 => 27,
            102 => 12,
            110 => 10,
            114 => 13,
            116 => 9,
            118 => 11,
            120 | 117 => {
                let count = if c == 120 { 2 } else { 4 };
                let mut value = 0u16;
                for _ in 0..count {
                    let n = self
                        .take()
                        .and_then(|x| char::from_u32(u32::from(x)))
                        .and_then(|c| c.to_digit(16))
                        .ok_or_else(|| syntax("Insufficient or invalid hexadecimal digits."))?;
                    value = (value << 4) | n as u16;
                }
                value
            }
            99 => {
                let c = self
                    .take()
                    .ok_or_else(|| syntax("Missing control character."))?;
                let c = if (97..=122).contains(&c) { c - 32 } else { c };
                if !(64..=95).contains(&c) {
                    return Err(syntax("Unrecognized control character."));
                }
                c - 64
            }
            48..=55 => {
                let mut n = c - 48;
                for _ in 0..2 {
                    if let Some(x @ 48..=55) = self.peek() {
                        self.at += 1;
                        n = (n << 3) + (x - 48)
                    } else {
                        break;
                    }
                }
                n & 255
            }
            c if char::from_u32(u32::from(c)).is_some_and(|c| c.is_ascii_alphanumeric())
                && self.options & ECMA == 0 =>
            {
                return Err(syntax("Unrecognized escape sequence."))
            }
            c => c,
        })
    }
    fn category(&mut self) -> Result<String> {
        self.require(b'{')?;
        let name = self.group_name(b'}')?;
        if !known_category(&name) {
            return Err(syntax("Unknown Unicode property."));
        }
        Ok(name)
    }
    fn escape(&mut self, in_class: bool) -> Result<Node> {
        let c = self.take().ok_or_else(|| syntax("Trailing backslash."))?;
        let atom = match c {
            100 | 68 => Atom::Class(Class {
                negate: false,
                terms: vec![Term::Digit(c == 68)],
                subtract: None,
            }),
            115 | 83 => Atom::Class(Class {
                negate: false,
                terms: vec![Term::Space(c == 83)],
                subtract: None,
            }),
            119 | 87 => Atom::Class(Class {
                negate: false,
                terms: vec![Term::Word(c == 87)],
                subtract: None,
            }),
            112 | 80 => Atom::Class(Class {
                negate: false,
                terms: vec![Term::Category(self.category()?, c == 80)],
                subtract: None,
            }),
            65 | 90 | 122 | 71 | 98 | 66 if !in_class => Atom::Anchor(c as u8),
            107 if !in_class => {
                let end = if self.eat(b'<') {
                    b'>'
                } else if self.eat(b'\'') {
                    b'\''
                } else {
                    return Err(syntax("Malformed named backreference."));
                };
                let name = self.group_name(end)?;
                return Ok(Node::Backref(name, self.options, self.at));
            }
            49..=57 if !in_class => {
                self.at -= 1;
                let n = self.decimal()?.unwrap();
                return Ok(Node::NumericBackref(n.to_string(), self.options, self.at));
            }
            c => Atom::Literal(self.escaped_unit(c)?),
        };
        Ok(Node::Atom(atom, self.options))
    }
    fn class_item(&mut self) -> Result<Term> {
        let c = self
            .take()
            .ok_or_else(|| syntax("Unterminated character class."))?;
        if c != 92 {
            return Ok(Term::Range(c, c));
        }
        let node = self.escape(true)?;
        match node {
            Node::Atom(Atom::Literal(c), _) => Ok(Term::Range(c, c)),
            Node::Atom(Atom::Class(mut c), _) => Ok(c.terms.remove(0)),
            _ => Err(syntax("Invalid character class escape.")),
        }
    }
    fn class(&mut self) -> Result<Class> {
        let mut negate = self.eat(b'^');
        let mut terms = Vec::new();
        let mut first = true;
        let mut parents = Vec::new();
        loop {
            if !first && self.eat(b']') {
                let mut class = Class {
                    negate,
                    terms,
                    subtract: None,
                };
                while let Some((parent_negate, parent_terms)) = parents.pop() {
                    self.require(b']')?;
                    class = Class {
                        negate: parent_negate,
                        terms: parent_terms,
                        subtract: Some(Box::new(class)),
                    };
                }
                return Ok(class);
            }
            if self.peek().is_none() {
                return Err(syntax("Unterminated character class."));
            }
            if !first && self.peek() == Some(45) && self.pattern.get(self.at + 1) == Some(&91) {
                if parents.len() >= 1024 {
                    return Err(Error::ResourceLimit(
                        "regular-expression character-class nesting".into(),
                    ));
                }
                self.at += 2;
                parents.push((negate, terms));
                negate = self.eat(b'^');
                terms = Vec::new();
                first = true;
                continue;
            }
            let mut item = self.class_item()?;
            first = false;
            if self.peek() == Some(45)
                && self
                    .pattern
                    .get(self.at + 1)
                    .is_some_and(|c| *c != 93 && *c != 91)
            {
                self.at += 1;
                let right = self.class_item()?;
                if let (Term::Range(a, b), Term::Range(c, d)) = (&item, &right) {
                    if a != b || c != d || a > c {
                        return Err(syntax("Invalid character-class range."));
                    }
                    item = Term::Range(*a, *c);
                } else {
                    return Err(syntax("A character class cannot be used in a range."));
                }
            }
            terms.push(item);
        }
    }
}

pub(super) fn validate_options(options: i32) -> Result<()> {
    if options < 0
        || options & !(1 | 2 | 4 | 8 | 16 | 32 | 64 | 128 | 256 | 512 | 1024) != 0
        || options & ECMA != 0 && options & !(1 | 2 | 8 | 256 | 512) != 0
        || options & NONBACKTRACKING != 0 && options & (RTL | ECMA) != 0
    {
        return Err(managed("System.ArgumentOutOfRangeException", "options"));
    }
    Ok(())
}
pub(super) fn parse(pattern: &[u16], options: i32) -> Result<Program> {
    parse_diagnostic(pattern, options, &mut None)
}
pub(super) fn parse_diagnostic(
    pattern: &[u16],
    options: i32,
    diagnostic: &mut Option<(i32, usize)>,
) -> Result<Program> {
    validate_options(options)?;
    let mut p = Parser {
        pattern,
        at: 0,
        options,
        unnamed: 0,
        explicit_numbers: Vec::new(),
        named: Vec::new(),
    };
    let node = p.expression().map_err(|error| {
        *diagnostic = parse_error_info(&error, p.at);
        error
    })?;
    if p.at != pattern.len() {
        return Err(syntax("Too many closing parentheses."));
    }
    let mut ids = std::collections::BTreeMap::new();
    for n in 0..=p.unnamed {
        ids.insert(n, n.to_string());
    }
    for n in p.explicit_numbers {
        ids.entry(n).or_insert_with(|| n.to_string());
    }
    let mut next = p.unnamed + 1;
    for name in p.named {
        while ids.contains_key(&next) {
            next += 1
        }
        ids.insert(next, name);
        next += 1;
    }
    let (numbers, names): (Vec<_>, Vec<_>) = ids.into_iter().unzip();
    let mut program = Program {
        code: Vec::new(),
        subprograms: Vec::new(),
        names,
        numbers,
        options,
        repeats: 0,
    };
    let mut error_at = p.at;
    let compiled = program
        .compile(&node, options & RTL != 0, &mut error_at)
        .map_err(|error| {
            *diagnostic = parse_error_info(&error, error_at);
            error
        });
    discard_node(node);
    program.code = compiled?;
    program.code.push(Op::Accept);
    if options & NONBACKTRACKING != 0
        && program.code.iter().any(|op| {
            matches!(
                op,
                Op::Look(..)
                    | Op::Atomic(..)
                    | Op::Balance(..)
                    | Op::Backref(..)
                    | Op::Conditional(..)
                    | Op::AssertionConditional(..)
            )
        })
    {
        return Err(managed("System.NotSupportedException",
            "NonBacktracking does not support lookarounds, atomic or balancing groups, backreferences, or conditionals."));
    }
    Ok(program)
}
fn parse_error_info(error: &Error, at: usize) -> Option<(i32, usize)> {
    let Error::Managed {
        type_name, message, ..
    } = error
    else {
        return None;
    };
    if type_name != "System.Text.RegularExpressions.RegexParseException" {
        return None;
    }
    let (kind, offset) = match message.as_str() {
        "Too many conditional branches." => (1, at),
        "Invalid assertion condition." => (2, at),
        "Unknown Unicode property." => (31, at),
        "Unrecognized escape sequence." => (5, at),
        "Unrecognized control character." => (6, at),
        "Missing control character." => (7, at),
        "Insufficient or invalid hexadecimal digits." => (8, at),
        "Repetition or capture number is too large." => (9, at),
        "Reference to undefined group name." => (10, at),
        "Reference to undefined group number." => (11, at),
        "Malformed named backreference." => (12, at),
        "Trailing backslash." => (13, at),
        "Unterminated comment." => (14, at),
        "Unrecognized grouping construct." => (15, at),
        "Invalid group name." | "Empty capture name." => (20, at.saturating_sub(1)),
        "Invalid capture number." => (21, at.saturating_sub(1)),
        "Unterminated character class." => (22, at),
        "Invalid character-class range." => (24, at),
        "A character class cannot be used in a range." => (25, at),
        "Unterminated group." => (26, at),
        "Illegal repetition interval." => (27, at),
        "Nested quantifier." => (28, at + 1),
        "Quantifier follows nothing." => (29, at),
        "Too many closing parentheses." => (30, at + 1),
        _ => (15, at),
    };
    Some((kind, offset))
}
impl Program {
    fn group(&self, name: &str) -> Result<usize> {
        if let Some(number) = name.strip_prefix('#').unwrap_or(name).parse::<usize>().ok() {
            self.numbers
                .iter()
                .position(|n| *n == number)
                .ok_or_else(|| syntax("Reference to undefined group number."))
        } else {
            self.names
                .iter()
                .position(|n| n == name)
                .ok_or_else(|| syntax("Reference to undefined group name."))
        }
    }
    fn compile(&mut self, node: &Node, rtl: bool, error_at: &mut usize) -> Result<Vec<Op>> {
        enum Work<'a> {
            Visit(&'a Node, bool),
            Join(&'a Node, bool),
        }
        let mut work = vec![Work::Visit(node, rtl)];
        let mut fragments = Vec::<Vec<Op>>::new();
        while let Some(job) = work.pop() {
            let (node, rtl) = match job {
                Work::Visit(node, rtl) => {
                    work.push(Work::Join(node, rtl));
                    match node {
                        Node::Sequence(items) | Node::Alternative(items) => {
                            for child in items.iter().rev() {
                                work.push(Work::Visit(child, rtl))
                            }
                        }
                        Node::Capture(_, _, child)
                        | Node::Repeat(child, ..)
                        | Node::Atomic(child) => work.push(Work::Visit(child, rtl)),
                        Node::Look(child, _, behind) => work.push(Work::Visit(child, *behind)),
                        Node::Conditional(_, yes, no) => {
                            work.push(Work::Visit(no, rtl));
                            work.push(Work::Visit(yes, rtl));
                        }
                        Node::AssertionConditional(test, yes, no) => {
                            work.push(Work::Visit(no, rtl));
                            work.push(Work::Visit(yes, rtl));
                            work.push(Work::Visit(test, rtl));
                        }
                        _ => {}
                    }
                    continue;
                }
                Work::Join(node, rtl) => (node, rtl),
            };
            let children = match node {
                Node::Sequence(items) | Node::Alternative(items) => items.len(),
                Node::Capture(..) | Node::Repeat(..) | Node::Look(..) | Node::Atomic(..) => 1,
                Node::Conditional(..) => 2,
                Node::AssertionConditional(..) => 3,
                _ => 0,
            };
            let mut parts = fragments.split_off(fragments.len() - children);
            let mut out = Vec::new();
            match node {
                Node::Empty => {}
                Node::Atom(atom, options) => out.push(Op::Atom(atom.clone(), *options)),
                Node::Sequence(_) => {
                    if rtl {
                        parts.reverse()
                    }
                    for child in parts {
                        append_code(&mut out, child)
                    }
                }
                Node::Alternative(_) => {
                    let total = parts.len();
                    let mut jumps = Vec::new();
                    for (i, child) in parts.into_iter().enumerate() {
                        let split = out.len();
                        if i + 1 < total {
                            out.push(Op::Split(split + 1, 0))
                        }
                        append_code(&mut out, child);
                        if i + 1 < total {
                            jumps.push(out.len());
                            out.push(Op::Jump(0));
                            out[split] = Op::Split(split + 1, out.len());
                        }
                    }
                    let end = out.len();
                    for pc in jumps {
                        out[pc] = Op::Jump(end)
                    }
                }
                Node::Capture(name, balance, _) => {
                    let group = if name.is_empty() {
                        None
                    } else {
                        Some(self.group(name)?)
                    };
                    if let Some(source) = balance {
                        out.push(Op::Balance(group, self.group(source)?));
                        append_code(&mut out, parts.pop().unwrap());
                    } else {
                        let group = group.ok_or_else(|| syntax("Empty capture name."))?;
                        out.push(Op::CaptureStart(group));
                        append_code(&mut out, parts.pop().unwrap());
                        out.push(Op::CaptureEnd(group));
                    }
                }
                Node::Repeat(_, min, max, lazy) => {
                    let id = self.repeats;
                    self.repeats += 1;
                    out.push(Op::RepeatEnter(id));
                    out.push(Op::Accept);
                    append_code(&mut out, parts.pop().unwrap());
                    let finish = out.len();
                    out.push(Op::Accept);
                    let end = out.len();
                    out[1] = Op::RepeatTest {
                        id,
                        min: *min,
                        max: *max,
                        lazy: *lazy,
                        end,
                    };
                    out[finish] = Op::RepeatEnd {
                        id,
                        test: 1,
                        end,
                        min: *min,
                    };
                }
                Node::Backref(name, options, at) => {
                    *error_at = *at;
                    out.push(Op::Backref(self.group(name)?, *options))
                }
                Node::NumericBackref(name, options, at) => {
                    *error_at = *at;
                    if let Ok(group) = self.group(name) {
                        out.push(Op::Backref(group, *options))
                    } else if *options & ECMA != 0 {
                        let prefix = (1..name.len())
                            .rev()
                            .find_map(|n| self.group(&name[..n]).ok().map(|g| (n, g)));
                        if let Some((length, group)) = prefix {
                            out.push(Op::Backref(group, *options));
                            for c in name[length..].encode_utf16() {
                                out.push(Op::Atom(Atom::Literal(c), *options))
                            }
                        } else {
                            numeric_octal(&mut out, name, *options)?
                        }
                    } else if name.len() >= 2 {
                        numeric_octal(&mut out, name, *options)?
                    } else {
                        return Err(syntax("Reference to undefined group number."));
                    }
                    if rtl {
                        out.reverse()
                    }
                }
                Node::Look(_, positive, behind) => {
                    let mut child = parts.pop().unwrap();
                    child.push(Op::Accept);
                    let index = self.subprograms.len();
                    self.subprograms.push(child);
                    out.push(Op::Look(index, *positive, *behind));
                }
                Node::Atomic(_) => {
                    let mut child = parts.pop().unwrap();
                    child.push(Op::Accept);
                    let index = self.subprograms.len();
                    self.subprograms.push(child);
                    out.push(Op::Atomic(index));
                }
                Node::Conditional(name, _, _) => {
                    let no = parts.pop().unwrap();
                    let yes = parts.pop().unwrap();
                    out.push(Op::Accept);
                    append_code(&mut out, yes);
                    let jump = out.len();
                    out.push(Op::Accept);
                    let negative = out.len();
                    append_code(&mut out, no);
                    let end = out.len();
                    out[0] = Op::Conditional(self.group(name)?, negative);
                    out[jump] = Op::Jump(end);
                }
                Node::AssertionConditional(..) => {
                    let no = parts.pop().unwrap();
                    let yes = parts.pop().unwrap();
                    let mut test = parts.pop().unwrap();
                    test.push(Op::Accept);
                    let index = self.subprograms.len();
                    self.subprograms.push(test);
                    out.push(Op::Accept);
                    append_code(&mut out, yes);
                    let jump = out.len();
                    out.push(Op::Accept);
                    let negative = out.len();
                    append_code(&mut out, no);
                    let end = out.len();
                    out[0] = Op::AssertionConditional(index, negative);
                    out[jump] = Op::Jump(end);
                }
            }
            fragments.push(out);
        }
        fragments
            .pop()
            .ok_or_else(|| invalid("Regex compiler work stack"))
    }
}
fn append_code(out: &mut Vec<Op>, mut child: Vec<Op>) {
    let offset = out.len();
    for op in &mut child {
        match op {
            Op::Split(first, second) => {
                *first += offset;
                *second += offset
            }
            Op::Jump(target) | Op::Conditional(_, target) | Op::AssertionConditional(_, target) => {
                *target += offset
            }
            Op::RepeatTest { end, .. } => *end += offset,
            Op::RepeatEnd { test, end, .. } => {
                *test += offset;
                *end += offset
            }
            _ => {}
        }
    }
    out.extend(child);
}
fn numeric_octal(out: &mut Vec<Op>, name: &str, options: i32) -> Result<()> {
    let mut value = 0u16;
    let mut length = 0;
    for c in name.bytes().take(3) {
        if !(b'0'..=b'7').contains(&c) {
            break;
        }
        value = (value << 3) | u16::from(c - b'0');
        length += 1;
    }
    if length == 0 && options & ECMA == 0 {
        return Err(syntax("Unrecognized escape sequence."));
    }
    if length > 0 {
        out.push(Op::Atom(Atom::Literal(value & 255), options))
    }
    for c in name[length..].encode_utf16() {
        out.push(Op::Atom(Atom::Literal(c), options))
    }
    Ok(())
}
fn discard_node(node: Node) {
    let mut nodes = vec![node];
    while let Some(node) = nodes.pop() {
        match node {
            Node::Sequence(children) | Node::Alternative(children) => nodes.extend(children),
            Node::Capture(_, _, child)
            | Node::Repeat(child, ..)
            | Node::Look(child, ..)
            | Node::Atomic(child) => nodes.push(*child),
            Node::Conditional(_, yes, no) => {
                nodes.push(*yes);
                nodes.push(*no)
            }
            Node::AssertionConditional(test, yes, no) => {
                nodes.push(*test);
                nodes.push(*yes);
                nodes.push(*no)
            }
            _ => {}
        }
    }
}

#[derive(Clone)]
struct Repeat {
    count: usize,
    before: usize,
}
#[derive(Clone)]
struct State {
    pc: usize,
    pos: usize,
    captures: Vec<Vec<(usize, usize)>>,
    starts: Vec<Vec<usize>>,
    repeats: Vec<Repeat>,
}
pub(super) struct Budget<'a> {
    pub vm: &'a mut Runtime,
    pub deadline: Option<std::time::Instant>,
    pub turkish: bool,
    pub attempts: usize,
}
impl Budget<'_> {
    fn tick(&mut self) -> Result<()> {
        charge(self.vm, 1)?;
        self.attempts = self.attempts.wrapping_add(1);
        if self.attempts & 255 == 0
            && self
                .deadline
                .is_some_and(|d| std::time::Instant::now() >= d)
        {
            return Err(managed(
                "System.Text.RegularExpressions.RegexMatchTimeoutException",
                "The regular expression exceeded its match timeout.",
            ));
        }
        Ok(())
    }
}
impl Program {
    #[cfg(test)]
    pub fn find(
        &self,
        input: &[u16],
        begin: usize,
        end: usize,
        start: usize,
        budget: &mut Budget<'_>,
    ) -> Result<Option<Found>> {
        self.find_start(input, begin, end, start, start, budget)
    }
    pub fn find_start(
        &self,
        input: &[u16],
        begin: usize,
        end: usize,
        start: usize,
        scan_start: usize,
        budget: &mut Budget<'_>,
    ) -> Result<Option<Found>> {
        if self.options & NONBACKTRACKING != 0 {
            return self.find_linear(input, begin, end, start, scan_start, budget);
        }
        let rtl = self.options & RTL != 0;
        let mut candidate = start;
        loop {
            budget.tick()?;
            let state = State {
                pc: 0,
                pos: candidate,
                captures: vec![Vec::new(); self.names.len()],
                starts: vec![Vec::new(); self.names.len()],
                repeats: vec![
                    Repeat {
                        count: 0,
                        before: 0
                    };
                    self.repeats
                ],
            };
            if let Some(mut state) =
                execute(self, input, begin, end, scan_start, rtl, state, budget)?
            {
                let (a, b) = (candidate.min(state.pos), candidate.max(state.pos));
                state.captures[0].push((a, b));
                return Ok(Some(Found {
                    start: a,
                    end: b,
                    captures: state.captures,
                    managed: None,
                    next: None,
                }));
            }
            if rtl {
                if candidate == begin {
                    break;
                }
                candidate -= 1
            } else {
                if candidate == end {
                    break;
                }
                candidate += 1
            }
        }
        Ok(None)
    }
}

impl Program {
    // Ordered Thompson simulation merges equivalent machine configurations at
    // each UTF-16 position. Earlier alternatives retain capture priority.
    fn find_linear(
        &self,
        input: &[u16],
        begin: usize,
        end: usize,
        start: usize,
        scan_start: usize,
        budget: &mut Budget<'_>,
    ) -> Result<Option<Found>> {
        let unbounded = (0..self.repeats)
            .map(|id| {
                self.code.iter().find_map(|op| match op {
                    Op::RepeatTest {
                        id: n,
                        min,
                        max: None,
                        ..
                    } if *n == id => Some(*min),
                    _ => None,
                })
            })
            .collect::<Vec<_>>();
        let mut active = Vec::<State>::new();
        let mut best = None;
        for position in start..=end {
            if best.is_none() {
                let mut captures = vec![Vec::new(); self.names.len()];
                captures[0].push((position, position));
                active.push(State {
                    pc: 0,
                    pos: position,
                    captures,
                    starts: vec![Vec::new(); self.names.len()],
                    repeats: vec![
                        Repeat {
                            count: 0,
                            before: position
                        };
                        self.repeats
                    ],
                });
            }
            let mut pending = active;
            pending.reverse();
            let mut next = Vec::new();
            let mut seen = HashSet::default();
            'closure: while let Some(mut state) = pending.pop() {
                loop {
                    budget.tick()?;
                    let key = (
                        state.pc,
                        state
                            .repeats
                            .iter()
                            .map(|r| (r.count, r.before == position))
                            .collect::<Vec<_>>(),
                    );
                    if !seen.insert(key) {
                        break;
                    }
                    let op = &self.code[state.pc];
                    state.pc += 1;
                    match op {
                        Op::Accept => {
                            let first = state.captures[0][0].0;
                            state.captures[0] = vec![(first, position)];
                            best = Some(Found {
                                start: first,
                                end: position,
                                captures: state.captures,
                                managed: None,
                                next: None,
                            });
                            break 'closure;
                        }
                        Op::Atom(Atom::Anchor(anchor), options) => {
                            if !anchor_matches(
                                *anchor, *options, input, position, begin, end, scan_start,
                            ) {
                                break;
                            }
                        }
                        Op::Atom(atom, options) => {
                            if position == end {
                                break;
                            }
                            let c = input[position];
                            let matches = match atom {
                                Atom::Literal(x) => equal(c, *x, *options, budget.turkish),
                                Atom::Any => c != 10 || options & SINGLELINE != 0,
                                Atom::Class(class) => class.matches(c, *options, budget.turkish),
                                _ => unreachable!(),
                            };
                            if matches {
                                state.pos = position + 1;
                                next.push(state)
                            }
                            break;
                        }
                        Op::Jump(pc) => state.pc = *pc,
                        Op::Split(first, second) => {
                            let mut alternate = state.clone();
                            alternate.pc = *second;
                            pending.push(alternate);
                            state.pc = *first;
                        }
                        Op::CaptureStart(group) => state.starts[*group].push(position),
                        Op::CaptureEnd(group) => {
                            let from = state.starts[*group]
                                .pop()
                                .ok_or_else(|| invalid("Regex NFA capture state"))?;
                            state.captures[*group].clear();
                            state.captures[*group].push((from, position));
                        }
                        Op::RepeatEnter(id) => {
                            state.repeats[*id] = Repeat {
                                count: 0,
                                before: position,
                            }
                        }
                        Op::RepeatTest {
                            id,
                            min,
                            max,
                            lazy,
                            end,
                        } => {
                            if max.is_some_and(|max| state.repeats[*id].count >= max) {
                                state.pc = *end;
                                continue;
                            }
                            state.repeats[*id].before = position;
                            if state.repeats[*id].count >= *min {
                                let mut other = state.clone();
                                if *lazy {
                                    state.pc = *end
                                } else {
                                    other.pc = *end
                                }
                                pending.push(other);
                            }
                        }
                        Op::RepeatEnd { id, test, end, min } => {
                            let empty = state.repeats[*id].before == position;
                            state.repeats[*id].count += 1;
                            if let Some(min) = unbounded[*id] {
                                state.repeats[*id].count = state.repeats[*id].count.min(min)
                            }
                            state.pc = if empty && state.repeats[*id].count >= *min {
                                *end
                            } else {
                                *test
                            };
                        }
                        _ => {
                            return Err(invalid("Unsupported operation admitted to the Regex NFA"))
                        }
                    }
                }
            }
            if next.is_empty() && best.is_some() {
                return Ok(best);
            }
            active = next;
        }
        Ok(best)
    }
}
fn execute(
    program: &Program,
    input: &[u16],
    begin: usize,
    end: usize,
    search_start: usize,
    rtl: bool,
    initial: State,
    budget: &mut Budget<'_>,
) -> Result<Option<State>> {
    enum Resume {
        Look(State, bool),
        Atomic(usize),
        Conditional(State, usize),
    }
    struct Frame<'a> {
        code: &'a [Op],
        rtl: bool,
        pending: Vec<State>,
        resume: Option<Resume>,
    }
    let mut frames = vec![Frame {
        code: &program.code,
        rtl,
        pending: vec![initial],
        resume: None,
    }];
    let mut completed: Option<Option<State>> = None;
    loop {
        if let Some(result) = completed.take() {
            let finished = frames.pop().unwrap();
            let Some(parent) = frames.last_mut() else {
                return Ok(result);
            };
            match finished.resume.unwrap() {
                Resume::Look(mut origin, positive) => {
                    if result.is_some() == positive {
                        if let Some(result) = result {
                            origin.captures = result.captures;
                            origin.starts = result.starts
                        }
                        parent.pending.push(origin);
                    }
                }
                Resume::Atomic(pc) => {
                    if let Some(mut result) = result {
                        result.pc = pc;
                        parent.pending.push(result)
                    }
                }
                Resume::Conditional(mut origin, negative) => {
                    if let Some(result) = result {
                        origin.captures = result.captures;
                        origin.starts = result.starts
                    } else {
                        origin.pc = negative
                    }
                    parent.pending.push(origin);
                }
            }
            continue;
        }
        let frame = frames.last_mut().unwrap();
        let Some(mut state) = frame.pending.pop() else {
            completed = Some(None);
            continue;
        };
        let rtl = frame.rtl;
        let code = frame.code;
        loop {
            budget.tick()?;
            let Some(op) = code.get(state.pc) else {
                return Err(invalid("regular-expression program counter"));
            };
            state.pc += 1;
            match op {
                Op::Accept => {
                    completed = Some(Some(state));
                    break;
                }
                Op::Atom(Atom::Anchor(anchor), options) => {
                    if !anchor_matches(
                        *anchor,
                        *options,
                        input,
                        state.pos,
                        begin,
                        end,
                        search_start,
                    ) {
                        break;
                    }
                }
                Op::Atom(atom, options) => {
                    let index = if rtl {
                        state.pos.checked_sub(1).filter(|p| *p >= begin)
                    } else {
                        (state.pos < end).then_some(state.pos)
                    };
                    let Some(index) = index else { break };
                    let c = input[index];
                    let matched = match atom {
                        Atom::Literal(x) => equal(c, *x, *options, budget.turkish),
                        Atom::Any => c != 10 || options & SINGLELINE != 0,
                        Atom::Class(class) => class.matches(c, *options, budget.turkish),
                        _ => unreachable!(),
                    };
                    if !matched {
                        break;
                    }
                    state.pos = if rtl { index } else { index + 1 };
                }
                Op::Split(first, second) => {
                    frame.pending.try_reserve(1).map_err(|_| {
                        managed("System.OutOfMemoryException", "Regex backtracking stack")
                    })?;
                    let mut next = state.clone();
                    next.pc = *second;
                    frame.pending.push(next);
                    state.pc = *first;
                }
                Op::Jump(target) => state.pc = *target,
                Op::CaptureStart(group) => state.starts[*group].push(state.pos),
                Op::CaptureEnd(group) => {
                    let start = state.starts[*group]
                        .pop()
                        .ok_or_else(|| invalid("Regex capture stack"))?;
                    state.captures[*group].push((start.min(state.pos), start.max(state.pos)));
                }
                Op::Balance(dest, source) => {
                    let Some((a, b)) = state.captures[*source].pop() else {
                        break;
                    };
                    if let Some(dest) = dest {
                        let interval = if state.pos >= b {
                            (b, state.pos)
                        } else if state.pos <= a {
                            (state.pos, a)
                        } else {
                            (state.pos, state.pos)
                        };
                        state.captures[*dest].push(interval);
                    }
                }
                Op::Backref(group, options) => {
                    let Some(&(a, b)) = state.captures[*group].last() else {
                        if options & ECMA != 0 {
                            continue;
                        } else {
                            break;
                        }
                    };
                    let length = b - a;
                    let at = if rtl {
                        state.pos.checked_sub(length).filter(|p| *p >= begin)
                    } else {
                        state
                            .pos
                            .checked_add(length)
                            .filter(|p| *p <= end)
                            .map(|_| state.pos)
                    };
                    let Some(at) = at else { break };
                    charge(budget.vm, length)?;
                    if !input[a..b]
                        .iter()
                        .zip(&input[at..at + length])
                        .all(|(a, b)| equal(*a, *b, *options, budget.turkish))
                    {
                        break;
                    }
                    state.pos = if rtl { at } else { at + length };
                }
                Op::RepeatEnter(id) => {
                    state.repeats[*id] = Repeat {
                        count: 0,
                        before: state.pos,
                    }
                }
                Op::RepeatTest {
                    id,
                    min,
                    max,
                    lazy,
                    end,
                } => {
                    let count = state.repeats[*id].count;
                    if max.is_some_and(|max| count >= max) {
                        state.pc = *end;
                        continue;
                    }
                    state.repeats[*id].before = state.pos;
                    if count >= *min {
                        let mut other = state.clone();
                        if *lazy {
                            state.pc = *end
                        } else {
                            other.pc = *end
                        }
                        frame.pending.try_reserve(1).map_err(|_| {
                            managed("System.OutOfMemoryException", "Regex repetition stack")
                        })?;
                        frame.pending.push(other);
                    }
                }
                Op::RepeatEnd { id, test, end, min } => {
                    state.repeats[*id].count += 1;
                    state.pc = if state.pos == state.repeats[*id].before
                        && state.repeats[*id].count >= *min
                    {
                        *end
                    } else {
                        *test
                    };
                }
                Op::Look(index, positive, behind) => {
                    let mut trial = state.clone();
                    trial.pc = 0;
                    let child = Frame {
                        code: &program.subprograms[*index],
                        rtl: *behind,
                        pending: vec![trial],
                        resume: Some(Resume::Look(state, *positive)),
                    };
                    frames.try_reserve(1).map_err(|_| {
                        managed("System.OutOfMemoryException", "Regex assertion stack")
                    })?;
                    frames.push(child);
                    break;
                }
                Op::Atomic(index) => {
                    let pc = state.pc;
                    state.pc = 0;
                    let child = Frame {
                        code: &program.subprograms[*index],
                        rtl,
                        pending: vec![state],
                        resume: Some(Resume::Atomic(pc)),
                    };
                    frames.try_reserve(1).map_err(|_| {
                        managed("System.OutOfMemoryException", "Regex atomic stack")
                    })?;
                    frames.push(child);
                    break;
                }
                Op::Conditional(group, negative) => {
                    if state.captures[*group].is_empty() {
                        state.pc = *negative
                    }
                }
                Op::AssertionConditional(index, negative) => {
                    let mut trial = state.clone();
                    trial.pc = 0;
                    let child = Frame {
                        code: &program.subprograms[*index],
                        rtl,
                        pending: vec![trial],
                        resume: Some(Resume::Conditional(state, *negative)),
                    };
                    frames.try_reserve(1).map_err(|_| {
                        managed("System.OutOfMemoryException", "Regex conditional stack")
                    })?;
                    frames.push(child);
                    break;
                }
            }
        }
    }
}

fn anchor_matches(
    anchor: u8,
    options: i32,
    input: &[u16],
    pos: usize,
    begin: usize,
    end: usize,
    start: usize,
) -> bool {
    match anchor {
        b'A' => pos == begin,
        b'z' => pos == end,
        b'Z' => pos == end || pos + 1 == end && input[pos] == 10,
        b'G' => pos == start,
        b'^' => pos == begin || options & MULTILINE != 0 && pos > begin && input[pos - 1] == 10,
        b'$' => {
            pos == end
                || pos < end && input[pos] == 10 && (options & MULTILINE != 0 || pos + 1 == end)
        }
        b'b' | b'B' => {
            let ecma = options & ECMA != 0;
            let left = pos > begin && boundary_word(input[pos - 1], ecma);
            let right = pos < end && boundary_word(input[pos], ecma);
            (left != right) == (anchor == b'b')
        }
        _ => false,
    }
}
fn equal(a: u16, b: u16, options: i32, turkish: bool) -> bool {
    a == b
        || options & IGNORE_CASE != 0
            && super::case_data::equivalent(a, b, turkish, options & INVARIANT != 0)
}
fn word(c: u16, ecma: bool) -> bool {
    if ecma {
        matches!(c,48..=57|65..=90|95|97..=122|304)
    } else {
        matches!(
            text_primitives::unicode_category(u32::from(c)),
            0..=5 | 8 | 18
        )
    }
}
fn boundary_word(c: u16, ecma: bool) -> bool {
    word(c, ecma) || !ecma && matches!(c, 0x200c | 0x200d)
}
fn space(c: u16, ecma: bool) -> bool {
    if ecma {
        matches!(c, 9..=13 | 32)
    } else {
        matches!(c, 9..=13 | 0x85)
            || matches!(text_primitives::unicode_category(u32::from(c)), 11..=13)
    }
}
impl Clone for Class {
    fn clone(&self) -> Self {
        let mut chain = Vec::new();
        let mut at = Some(self);
        while let Some(class) = at {
            chain.push((class.negate, class.terms.clone()));
            at = class.subtract.as_deref()
        }
        let mut subtract = None;
        for (negate, terms) in chain.into_iter().rev() {
            subtract = Some(Box::new(Class {
                negate,
                terms,
                subtract,
            }))
        }
        *subtract.unwrap()
    }
}
impl Drop for Class {
    fn drop(&mut self) {
        let mut child = self.subtract.take();
        while let Some(mut next) = child {
            child = next.subtract.take()
        }
    }
}
impl Class {
    fn matches(&self, c: u16, options: i32, turkish: bool) -> bool {
        let ecma = options & ECMA != 0;
        let mut class = self;
        let mut inverted = false;
        loop {
            let hit = class.terms.iter().any(|term| match term {
                Term::Range(a, b) => {
                    (c >= *a && c <= *b)
                        || options & IGNORE_CASE != 0
                            && super::case_data::alternatives(c, turkish, options & INVARIANT != 0)
                                .iter()
                                .any(|x| *x >= *a && *x <= *b)
                }
                Term::Digit(negative) => {
                    (if ecma {
                        (48..=57).contains(&c)
                    } else {
                        text_primitives::unicode_category(u32::from(c)) == 8
                    }) != *negative
                }
                Term::Space(negative) => space(c, ecma) != *negative,
                Term::Word(negative) => word(c, ecma) != *negative,
                Term::Category(name, negative) => category_matches(c, name) != *negative,
            });
            if hit == class.negate {
                return inverted;
            }
            let Some(next) = class.subtract.as_deref() else {
                return !inverted;
            };
            class = next;
            inverted = !inverted;
        }
    }
}

const CATEGORIES: &[&str] = &[
    "Lu", "Ll", "Lt", "Lm", "Lo", "Mn", "Mc", "Me", "Nd", "Nl", "No", "Zs", "Zl", "Zp", "Cc", "Cf",
    "Cs", "Co", "Pc", "Pd", "Ps", "Pe", "Pi", "Pf", "Po", "Sm", "Sc", "Sk", "So", "Cn",
];
fn known_category(name: &str) -> bool {
    CATEGORIES.contains(&name)
        || matches!(name, "L" | "M" | "N" | "Z" | "C" | "P" | "S")
        || block(name).is_some()
}
fn block(name: &str) -> Option<(u16, u16)> {
    super::block_data::block(name)
}
fn category_matches(c: u16, name: &str) -> bool {
    if let Some((start, end)) = block(name) {
        return c >= start && c <= end;
    }
    let category = usize::from(text_primitives::unicode_category(u32::from(c)));
    let short = CATEGORIES[category];
    short == name || name.len() == 1 && short.starts_with(name)
}
