// SPDX-License-Identifier: MPL-2.0
//! The event command interpreter: frames of command lists with the
//! original's control flow. A condition stores the 1-based matched case
//! (0 = none) in a register per indent; a case marker (401/420, 402/421)
//! enters when the register holds its number (then sets it to −100) and
//! otherwise skips to the next command at its indent; 499 resets the
//! register. Loops keep (indent, remaining) pairs: 170 pushes 2000000000,
//! 179 pushes N − 1 (and leaves at once when N ≤ 0); 498 counts down and
//! walks back to the loop head at its indent, or pops. (`Game.exe` 3.739:
//! dispatcher `0xA0DCF0`, cases `0xA34AC0`/`0xA34B30`/`0xA34B60`, loops
//! `0xA211B0`/`0xA21230`/`0xA214A0`/`0xA213A0`/`0xA212E0`, skip `0xA0F8E0`.)
//!
//! Variables, strings, conditions, calls, labels and database commands run
//! here; presentation and world commands go to the [`Host`].
use crate::data::command::{Command, code};
use crate::vars::{Scope, Vars, World, slot, Slot};
use std::rc::Rc;

/// Register value of a consumed or reset branch.
const NO_BRANCH: i32 = -100;
const INDENTS: usize = 256;
/// Call depth limit (the original reports runaway recursion).
const MAX_DEPTH: usize = 1000;

/// What started a frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    /// A map event page.
    Map { event: usize, page: usize },
    /// A common event, with the caller's result variable (an operand in
    /// the caller's scope, made absolute) and the event's return self index.
    Common { id: usize, result: Option<(i32, usize)> },
}

#[derive(Clone, Debug)]
pub struct Frame {
    pub list: Rc<[Command]>,
    pub pc: usize,
    pub origin: Origin,
    pub scope: Scope,
    regs: Box<[i32; INDENTS]>,
    loops: Vec<(u8, i32)>,
    /// Frames to wait before the next command.
    pub wait: u32,
}

impl Frame {
    pub fn new(list: Rc<[Command]>, origin: Origin, scope: Scope) -> Self {
        Self { list, pc: 0, origin, scope, regs: Box::new([NO_BRANCH; INDENTS]), loops: Vec::new(), wait: 0 }
    }
    fn indent(&self) -> u8 {
        self.list.get(self.pc).map_or(0, |c| c.indent)
    }
    /// To the command before the next one at the current indent.
    fn skip(&mut self) {
        let indent = self.indent();
        let mut i = self.pc + 1;
        while i < self.list.len() && self.list[i].indent != indent {
            i += 1;
        }
        self.pc = i - 1;
    }
    /// Leaves the innermost loop: to its 498 at the loop's indent.
    fn exit_loop(&mut self) {
        let Some(&(indent, _)) = self.loops.last() else { return };
        let mut i = self.pc + 1;
        while i < self.list.len() {
            let c = &self.list[i];
            if (c.code == code::LOOP_END || (498_000..499_000).contains(&c.code)) && c.indent == indent {
                self.loops.pop();
                self.pc = i;
                return;
            }
            i += 1;
        }
    }
    /// Back to the loop head (the command at the loop's indent before pc).
    fn loop_back(&mut self, indent: u8) {
        let mut i = self.pc;
        while i > 0 {
            i -= 1;
            if self.list[i].indent == indent {
                self.pc = i;
                return;
            }
        }
        self.pc = 0;
    }
}

/// Result of a host command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flow {
    /// Go on with the next command.
    Next,
    /// Run this command again next frame (it is waiting).
    Again,
    /// Go on with the next command next frame.
    Yield,
    /// End the whole interpreter (title, game end, load).
    Stop,
}

/// Presentation and world services of the commands the interpreter does not
/// implement itself. `resolve` reads operands in the frame's scope.
pub trait Host: World {
    /// A presentation or world command; `first` is false while waiting on it.
    fn command(&mut self, vars: &mut Vars, frame: &mut Frame, cmd: &Command, first: bool) -> Flow;
    /// A choice: returns the 1-based selected case once chosen (0 when
    /// none), `None` while waiting.
    fn choice(&mut self, vars: &mut Vars, frame: &Frame, cmd: &Command, first: bool) -> Option<i32>;
    /// The common event list (commands, return self index) for calls.
    fn common_event(&self, id: usize) -> Option<(Rc<[Command]>, Option<usize>)>;
    fn common_event_by_name(&self, name: &str) -> Option<usize>;
    /// A map event page for 210 calls of map events (page 0 = active page).
    fn map_event_page(&self, event: usize, page: usize) -> Option<(Rc<[Command]>, usize)>;
    /// Reserves a call to run after the current events (211).
    fn reserve(&mut self, target: i32);
}

#[derive(Default)]
pub struct Interp {
    pub stack: Vec<Frame>,
    /// The command being waited on (for `first`).
    waiting: bool,
    /// A call pushed a frame this step (its pc stays at 0).
    pushed: bool,
    /// Commands executed (Sys108 counts them per frame).
    pub executed: u32,
}

impl Interp {
    pub fn start(&mut self, frame: Frame) {
        self.stack.clear();
        self.stack.push(frame);
        self.waiting = false;
    }
    pub fn is_running(&self) -> bool {
        !self.stack.is_empty()
    }

    /// Runs until a wait, the end, or `budget` commands.
    pub fn run(&mut self, vars: &mut Vars, host: &mut dyn Host, mut budget: u32) -> Flow {
        loop {
            let Some(f) = self.stack.last_mut() else { return Flow::Next };
            if f.wait > 0 {
                f.wait -= 1;
                return Flow::Yield;
            }
            if f.pc >= f.list.len() {
                self.finish(vars, host);
                continue;
            }
            if budget == 0 {
                return Flow::Yield;
            }
            budget -= 1;
            self.executed = self.executed.wrapping_add(1);
            match self.step(vars, host) {
                Flow::Next => {
                    if !std::mem::take(&mut self.pushed)
                        && let Some(f) = self.stack.last_mut()
                    {
                        f.pc += 1;
                    }
                }
                Flow::Again => return Flow::Yield,
                Flow::Yield => {
                    if let Some(f) = self.stack.last_mut() {
                        f.pc += 1;
                    }
                    return Flow::Yield;
                }
                Flow::Stop => {
                    self.stack.clear();
                    return Flow::Stop;
                }
            }
        }
    }

    /// A frame ran to its end: hand the result to the caller.
    fn finish(&mut self, vars: &mut Vars, host: &mut dyn Host) {
        let f = self.stack.pop().unwrap();
        if let Origin::Common { id, result: Some((target, index)) } = f.origin {
            let value = vars.common_self.get(id).map_or(0, |s| s.ints.get(index).copied().unwrap_or(0));
            let caller = self.stack.last().map_or(Scope::default(), |c| c.scope);
            if crate::vars::common_self_is_string(index) {
                let s = vars.common_self.get(id).map(|s| s.strings[index - 5].clone()).unwrap_or_default();
                vars.set_string(target, caller, s);
            } else {
                vars.set(host, target, caller, value);
            }
        }
    }

    fn step(&mut self, vars: &mut Vars, host: &mut dyn Host) -> Flow {
        let f = self.stack.last_mut().unwrap();
        let list = f.list.clone();
        let cmd = &list[f.pc];
        let scope = f.scope;
        let indent = cmd.indent as usize;
        let first = !std::mem::take(&mut self.waiting);
        if log::log_enabled!(target: "crysirror_wolf::trace", log::Level::Trace) && first && cmd.code != code::COMMENT {
            log::trace!(target: "crysirror_wolf::trace", "{:?} {} {} {:?} {:?}", f.origin, f.pc, cmd.code, cmd.args, cmd.strings);
        }
        match cmd.code {
            code::BLANK | code::CHECKPOINT | code::COMMENT | code::SET_LABEL => Flow::Next,
            code::CHOICES => match host.choice(vars, f, cmd, first) {
                Some(sel) => {
                    let f = self.stack.last_mut().unwrap();
                    f.regs[indent] = sel;
                    Flow::Next
                }
                None => {
                    self.waiting = true;
                    Flow::Again
                }
            },
            code::VARIABLE_CONDITION => {
                let sel = condition_number(vars, host, cmd, scope);
                self.stack.last_mut().unwrap().regs[indent] = sel;
                Flow::Next
            }
            code::STRING_CONDITION => {
                let sel = condition_string(vars, host, cmd, scope);
                self.stack.last_mut().unwrap().regs[indent] = sel;
                Flow::Next
            }
            code::CHOICE_CASE | code::ELSE_CASE | code::SPECIAL_CHOICE_CASE | code::CANCEL_CASE => {
                let f = self.stack.last_mut().unwrap();
                if f.regs[indent] == cmd.arg(0) {
                    f.regs[indent] = NO_BRANCH;
                } else {
                    f.skip();
                }
                Flow::Next
            }
            code::BRANCH_END => {
                self.stack.last_mut().unwrap().regs[indent] = NO_BRANCH;
                Flow::Next
            }
            code::START_LOOP => {
                self.stack.last_mut().unwrap().loops.push((cmd.indent, 2_000_000_000));
                Flow::Next
            }
            code::LOOP_TIMES => {
                let n = vars.get(host, cmd.arg(0), scope);
                let f = self.stack.last_mut().unwrap();
                f.loops.push((cmd.indent, n - 1));
                if n <= 0 {
                    f.exit_loop();
                }
                Flow::Next
            }
            code::LOOP_END => {
                let f = self.stack.last_mut().unwrap();
                match f.loops.last_mut() {
                    Some((head, n)) if *n > 0 => {
                        *n -= 1;
                        let head = *head;
                        f.loop_back(head);
                    }
                    Some(_) => {
                        f.loops.pop();
                    }
                    None => {}
                }
                Flow::Next
            }
            code::BREAK_LOOP => {
                self.stack.last_mut().unwrap().exit_loop();
                Flow::Next
            }
            code::START_LOOP2 => {
                // "To the loop start": continue while iterations remain.
                let f = self.stack.last_mut().unwrap();
                match f.loops.last_mut() {
                    Some((head, n)) if *n > 0 => {
                        *n -= 1;
                        let head = *head;
                        f.loop_back(head);
                    }
                    Some(_) => f.exit_loop(),
                    None => {}
                }
                Flow::Next
            }
            code::BREAK_EVENT => {
                // Ends the running event only: `Game.exe` (`0xA21570` →
                // `0xA0F6D0`) resets the executing context, and a called
                // common event has its own, so its caller resumes (the Base
                // System's menu drawing returns to the menu this way).
                let f = self.stack.last_mut().unwrap();
                f.pc = f.list.len();
                self.pushed = true;
                Flow::Next
            }
            code::WAIT => {
                let n = vars.get(host, cmd.arg(0), scope).max(0) as u32;
                let f = self.stack.last_mut().unwrap();
                f.wait = n.saturating_sub(1);
                if n == 0 { Flow::Next } else { Flow::Yield }
            }
            code::JUMP_LABEL => {
                let name = crate::text::expand_plain(vars, host, cmd.string(0), scope);
                let f = self.stack.last_mut().unwrap();
                let found = f.list.iter().position(|c| c.code == code::SET_LABEL && c.string(0) == name);
                let found = found.or_else(|| {
                    // Label names may contain codes too.
                    let list = f.list.clone();
                    list.iter().position(|c| c.code == code::SET_LABEL && crate::text::expand_plain(vars, host, c.string(0), scope) == name)
                });
                let f = self.stack.last_mut().unwrap();
                match found {
                    Some(i) => f.pc = i,
                    None => log::warn!("WOLF: label {name:?} not found"),
                }
                Flow::Next
            }
            code::SET_VARIABLE => {
                set_variable(vars, host, cmd, scope);
                if log::log_enabled!(target: "crysirror_wolf::trace", log::Level::Trace) {
                    let t = cmd.arg(0);
                    log::trace!(target: "crysirror_wolf::trace", "  = {}", if (1_100_000_000..1_200_000_000).contains(&t) { 0 } else { vars.get(host, t, scope) });
                }
                Flow::Next
            }
            code::SET_STRING => {
                let f = self.stack.last_mut().unwrap();
                let flow = host.command(vars, f, cmd, first);
                if flow == Flow::Again {
                    self.waiting = true;
                }
                flow
            }
            code::DATABASE => {
                database(vars, host, cmd, scope);
                Flow::Next
            }
            code::COMMON_EVENT | code::COMMON_EVENT_BY_NAME => {
                let depth = self.stack.len();
                self.call(vars, host, cmd, scope);
                if self.stack.len() > depth {
                    // The caller resumes after the call; the callee starts
                    // at its first command.
                    self.stack[depth - 1].pc += 1;
                    self.pushed = true;
                }
                Flow::Next
            }
            code::COMMON_EVENT_RESERVE => {
                let target = relative_common(vars.get(host, cmd.arg(0), scope), scope);
                host.reserve(target);
                Flow::Next
            }
            _ => {
                let f = self.stack.last_mut().unwrap();
                let flow = host.command(vars, f, cmd, first);
                if flow == Flow::Again {
                    self.waiting = true;
                }
                flow
            }
        }
    }

    /// 210/300: calls a common event (target ≥ 500000) or a map event page.
    /// Flags (int 1): bits 0–3 int arguments (to self 0…), 4–7 string
    /// arguments (to self 5…), 12–15 string arguments given as variables,
    /// 24 a result variable after the arguments.
    fn call(&mut self, vars: &mut Vars, host: &mut dyn Host, cmd: &Command, scope: Scope) {
        if self.stack.len() >= MAX_DEPTH {
            log::error!("WOLF: event call depth over {MAX_DEPTH}");
            return;
        }
        let mut target = if cmd.code == code::COMMON_EVENT_BY_NAME {
            let name = crate::text::expand_plain(vars, host, cmd.string(0), scope);
            match host.common_event_by_name(&name) {
                Some(id) => 500_000 + id as i32,
                None => {
                    log::warn!("WOLF: common event {name:?} not found");
                    return;
                }
            }
        } else {
            relative_common(vars.get(host, cmd.arg(0), scope), scope)
        };
        let flags = cmd.arg(1);
        if target < 500_000 {
            if target == -1 {
                target = scope.map_event.map_or(-1, |e| e as i32);
            }
            let page = vars.get(host, cmd.arg(2), scope).max(0) as usize;
            if target < 0 {
                return;
            }
            if let Some((list, page)) = host.map_event_page(target as usize, page) {
                let s = Scope { map_event: Some(target as usize), common_event: None };
                self.stack.push(Frame::new(list, Origin::Map { event: target as usize, page }, s));
            }
            return;
        }
        let id = (target % 500_000) as usize;
        let Some((list, ret)) = host.common_event(id) else {
            log::warn!("WOLF: common event {id} not found");
            return;
        };
        let ints = (flags & 0xf) as usize;
        let strs = ((flags >> 4) & 0xf) as usize;
        let mut values = Vec::with_capacity(ints);
        for i in 0..ints {
            values.push(vars.get(host, cmd.arg(2 + i), scope));
        }
        let mut texts = Vec::with_capacity(strs);
        for k in 0..strs {
            let by_var = (flags >> 12) & (1 << k) != 0;
            texts.push(if by_var {
                vars.get_string(host, cmd.arg(2 + ints + k), scope)
            } else {
                crate::text::expand_plain(vars, host, cmd.string(k + usize::from(cmd.code == code::COMMON_EVENT_BY_NAME)), scope)
            });
        }
        if id >= vars.common_self.len() {
            vars.common_self.resize_with(id + 1, Default::default);
        }
        let s = &mut vars.common_self[id];
        for (i, v) in values.into_iter().enumerate() {
            s.ints[i] = v;
        }
        for (k, t) in texts.into_iter().enumerate().take(5) {
            s.strings[k] = t;
        }
        let result = if flags & 0x0100_0000 != 0 {
            let at = 2 + ints + strs.min(cmd.args.len());
            let at = if cmd.code == code::COMMON_EVENT_BY_NAME { 1 + ints + 1 } else { at };
            let target = crate::vars::absolute(cmd.arg(at.min(cmd.args.len().saturating_sub(1))), scope);
            ret.map(|r| (target, r))
        } else {
            None
        };
        let s = Scope { map_event: scope.map_event, common_event: Some(id) };
        self.stack.push(Frame::new(list, Origin::Common { id, result }, s));
    }
}

/// Common event targets ≥ 600000 are relative to the running common event
/// (600100 = itself; `Game.exe` 3.739 `0xA23160` and the 210 handler).
fn relative_common(target: i32, scope: Scope) -> i32 {
    if target < 600_000 {
        return target;
    }
    let current = scope.common_event.map_or(0, |c| c as i32);
    500_000 + (target - 600_100 + current).max(0)
}

/// 111: up to four (variable, value, operator) cases; operator bits 0–3
/// compare (0 >, 1 ≥, 2 =, 3 ≤, 4 <, 5 ≠, 6 bit AND covers), bit 4 the
/// value is a constant. Returns the first matching case (1-based) or 0.
pub fn condition_number(vars: &Vars, w: &mut dyn World, cmd: &Command, scope: Scope) -> i32 {
    let n = (cmd.arg(0) & 0xf) as usize;
    for i in 0..n {
        let a = vars.get(w, cmd.arg(1 + 3 * i), scope);
        let raw = cmd.arg(2 + 3 * i);
        let op = cmd.arg(3 + 3 * i);
        let b = if op & 0x10 != 0 { raw } else { vars.get(w, raw, scope) };
        let hit = match op & 0xf {
            0 => a > b,
            1 => a >= b,
            2 => a == b,
            3 => a <= b,
            4 => a < b,
            5 => a != b,
            6 => a & b == b,
            _ => false,
        };
        if hit {
            return i as i32 + 1;
        }
    }
    0
}

/// 112: string cases; per case int bits 0–23 the string operand, 24–27
/// compare with a variable (the int after the cases) instead of the case's
/// literal, 28–31 the operator (0 =, 1 ≠, 2 contains, 3 starts with,
/// 4 does not contain, 5 ends with).
pub fn condition_string(vars: &Vars, w: &mut dyn World, cmd: &Command, scope: Scope) -> i32 {
    // Case i compares with string i, or with variable int 1 + n + i
    // (`Game.exe` 3.739 `0xA12850`); operator 6 is a regular-expression
    // match whose pattern expands only `<<…>>` parts.
    let n = (cmd.arg(0) & 0xf) as usize;
    for i in 0..n {
        let packed = cmd.arg(1 + i) as u32;
        let left = vars.get_string(w, (packed & 0x00ff_ffff) as i32, scope);
        let regex = packed >> 28 == 6;
        let right = if packed & 0x0f00_0000 != 0 {
            vars.get_string(w, cmd.arg(1 + n + i), scope)
        } else if regex {
            crate::host_string::expand_marked(vars, w, cmd.string(i), scope)
        } else {
            crate::text::expand_plain(vars, w, cmd.string(i), scope)
        };
        let hit = match packed >> 28 {
            0 => left == right,
            1 => left != right,
            2 => left.contains(&right),
            3 => left.starts_with(&right),
            4 => !left.contains(&right),
            5 => left.ends_with(&right),
            6 => match regex::Regex::new(&right) {
                Ok(re) => re.is_match(&left),
                Err(e) => {
                    log::warn!("WOLF: invalid regular expression {right:?}: {e}");
                    false
                }
            },
            op => {
                log::warn!("WOLF: string condition operator {op}");
                false
            }
        };
        if hit {
            return i as i32 + 1;
        }
    }
    0
}

/// 121: target, left, right, flags (bit 2/3 left/right constant, 4 target
/// indirect, 5/6 left/right indirect, 8–11 assignment, 12–15 calculation,
/// 16 range up to target + int 4). Target 1100000000 with ints 5–7 is a
/// changeable database cell given by type/datum/field operands.
pub fn set_variable(vars: &mut Vars, w: &mut dyn World, cmd: &Command, scope: Scope) {
    let flags = cmd.arg(3);
    let mut target = cmd.arg(0);
    if target == 1_100_000_000 && cmd.args.len() >= 8 {
        let t = vars.get(w, cmd.arg(5), scope);
        let d = vars.get(w, cmd.arg(6), scope);
        let f = vars.get(w, cmd.arg(7), scope);
        target = 1_100_000_000 + t * 1_000_000 + d * 100 + f;
    }
    if flags & 0x10 != 0 {
        target = vars.get(w, target, scope);
    }
    let operand = |vars: &Vars, w: &mut dyn World, raw: i32, constant: bool, indirect: bool| -> i32 {
        let mut v = if constant { raw } else { vars.get(w, raw, scope) };
        if indirect {
            v = vars.get(w, v, scope);
        }
        v
    };
    let left = operand(vars, w, cmd.arg(1), flags & 4 != 0, flags & 0x20 != 0);
    let right = operand(vars, w, cmd.arg(2), flags & 8 != 0, flags & 0x40 != 0);
    let calc = (flags >> 12) & 0xf;
    let sat = |v: i64| v.clamp(-2_000_000_000, 2_000_000_000) as i32;
    // Flag 2: real-number calculation (`loc_A130B0`): both stages run in
    // double and the result is truncated and clamped to ±2000000000.
    if flags & 2 != 0 {
        let (l, r) = (f64::from(left), f64::from(right));
        let value = match calc {
            0 => l + r,
            1 => l - r,
            2 => l * r,
            3 => l / if right == 0 { 1. } else { r },
            4 => f64::from(left % if right == 0 { 1 } else { right }),
            5 => f64::from(left & right),
            6 => {
                let (lo, hi) = if left <= right { (left, right) } else { (right, left) };
                f64::from(lo + w.random(hi - lo))
            }
            7 => f64::from(left | right),
            8 => f64::from(left ^ right),
            9 => f64::from(if right >= 0 { left.wrapping_shl(right as u32 & 31) } else { left.wrapping_shr(right.unsigned_abs() % 32) }),
            _ => l,
        };
        let count = if flags & 0x1_0000 != 0 { vars.get(w, cmd.arg(4), scope).max(0) + 1 } else { 1 };
        let to_int = |v: f64| if v.is_nan() { 0 } else { v.clamp(-2e9, 2e9) as i32 };
        for k in 0..count {
            let t = target + k;
            let cur = f64::from(vars.get(w, t, scope));
            let new = match (flags >> 8) & 0xf {
                0 => value,
                1 => cur + value,
                2 => cur - value,
                3 => cur * value,
                4 => cur / if value == 0. { 1. } else { value },
                5 => {
                    let d = to_int(value);
                    f64::from(to_int(cur) % if d == 0 { 1 } else { d })
                }
                6 => cur.max(value),
                7 => cur.min(value),
                8 => value.abs(),
                9 => {
                    let a = r.atan2(l) / -std::f64::consts::PI * 1800.;
                    f64::from((3600 - a as i32).rem_euclid(3600))
                }
                10 => (value * std::f64::consts::PI / 1800.).sin() * 1000.,
                11 => (value * std::f64::consts::PI / 1800.).cos() * 1000.,
                12 => if value >= 0. { value.sqrt() * 1000. } else { 0. },
                _ => cur,
            };
            vars.set(w, t, scope, to_int(new));
        }
        return;
    }
    let value = match calc {
        0 => sat(i64::from(left) + i64::from(right)),
        1 => sat(i64::from(left) - i64::from(right)),
        2 => sat(i64::from(left) * i64::from(right)),
        3 => if right != 0 { left.wrapping_div(right) } else { left },
        4 => if right != 0 { left.wrapping_rem(right) } else { 0 },
        5 => left & right,
        6 => {
            let (lo, hi) = if left <= right { (left, right) } else { (right, left) };
            lo + w.random(hi - lo)
        }
        7 => left | right,
        8 => left ^ right,
        9 => if right >= 0 { left.wrapping_shl(right as u32 & 31) } else { left.wrapping_shr(right.unsigned_abs() % 32) },
        _ => left,
    };
    // A range covers the target and the next int-4 variables (the sample's
    // ranges scale 58…65 with 7).
    let count = if flags & 0x1_0000 != 0 { vars.get(w, cmd.arg(4), scope).max(0) + 1 } else { 1 };
    let assign = (flags >> 8) & 0xf;
    // Results saturate at ±2000000000 (`Game.exe` computes the assignment
    // in double and clamps).
    for k in 0..count {
        let t = target + k;
        let cur = vars.get(w, t, scope);
        let new = match assign {
            0 => value,
            1 => sat(i64::from(cur) + i64::from(value)),
            2 => sat(i64::from(cur) - i64::from(value)),
            3 => sat(i64::from(cur) * i64::from(value)),
            4 => if value != 0 { cur.wrapping_div(value) } else { cur },
            5 => if value != 0 { cur.wrapping_rem(value) } else { 0 },
            6 => cur.max(value),
            7 => cur.min(value),
            8 => value.wrapping_abs(),
            // Angle of (left, right) in tenths of a degree, as the editor's
            // "angle" operator: atan2 measured clockwise, 0–3599.
            9 => {
                let a = (right as f64).atan2(left as f64) / -std::f64::consts::PI * 1800.;
                (3600 - a as i32).rem_euclid(3600)
            }
            10 => ((value as f64 * std::f64::consts::PI / 1800.).sin() * 1000.) as i32,
            11 => ((value as f64 * std::f64::consts::PI / 1800.).cos() * 1000.) as i32,
            12 => if value >= 0 { ((value as f64).sqrt() * 1000.) as i32 } else { 0 },
            _ => cur,
        };
        vars.set(w, t, scope, new);
    }
}


/// 250: ints type, datum, field, flags, variable; strings: a value, then
/// the type, datum and field names. Flags (`Game.exe` 3.739 `0xA267E0`):
/// bits 4–7 the assignment (=, +, −, ×, ÷, %, max, min), 8–11 the
/// database (0 changeable, 0x100 system, 0x200 user), 12–15 the direction
/// (0 variable → cell, 0x1000 cell → variable), 16/17/18 type/datum/field
/// given by name (names are not expanded). Reading, datum −1 gives the data
/// count and field −1 the field count; −3 reads a name (both −3 the type
/// name, field −3 the datum name, datum −3 the field name). Writing, datum
/// −2 resets the type's data and field −2 one datum to initial values.
pub fn database(vars: &mut Vars, w: &mut dyn World, cmd: &Command, scope: Scope) {
    use crate::vars::DbKind;
    let flags = cmd.arg(3);
    let kind = match flags & 0xf00 {
        0x100 => DbKind::System,
        0x200 => DbKind::User,
        _ => DbKind::Changeable,
    };
    let name = |i: usize| cmd.strings.get(i).cloned().unwrap_or_default();
    let ty = if flags & 0x1_0000 != 0 {
        vars.db(kind).type_index(&name(1)).map_or(-1000, |v| v as i32)
    } else {
        vars.get(w, cmd.arg(0), scope)
    };
    if ty < 0 {
        log::warn!("WOLF: database type {:?} not found", if flags & 0x1_0000 != 0 { name(1) } else { ty.to_string() });
        return;
    }
    let t = ty as usize;
    let datum = if flags & 0x2_0000 != 0 {
        vars.db(kind).datum_index(t, &name(2)).map_or(-1000, |v| v as i32)
    } else {
        vars.get(w, cmd.arg(1), scope)
    };
    let field = if flags & 0x4_0000 != 0 {
        vars.db(kind).field_index(t, &name(3)).map_or(-1000, |v| v as i32)
    } else {
        vars.get(w, cmd.arg(2), scope)
    };
    let variable = cmd.arg(4);
    let assign = (flags >> 4) & 0xf;
    let read = flags & 0xf000 == 0x1000;
    if read {
        let text = match (datum, field) {
            (-3, -3) => Some(vars.db(kind).type_name(t)),
            (d, -3) if d >= 0 => Some(vars.db(kind).datum_name(t, d as usize)),
            (-3, f) if f >= 0 => Some(vars.db(kind).field_name(t, f as usize)),
            _ => None,
        };
        if let Some(text) = text {
            let text = if assign == 1 { vars.get_string(w, variable, scope) + &text } else { text };
            vars.set_string(variable, scope, text);
            return;
        }
        let value = match (datum, field) {
            (-1, _) => Some(vars.db(kind).data_count(t) as i32),
            (_, -1) => Some(vars.db(kind).field_count(t) as i32),
            _ => None,
        };
        if let Some(v) = value {
            let cur = vars.get(w, variable, scope);
            vars.set(w, variable, scope, apply(assign, cur, v));
            return;
        }
    } else if flags & 0xf000 == 0 {
        if datum == -2 {
            for d in 0..vars.db(kind).data_count(t) {
                vars.db_mut(kind).reset_datum(t, d);
            }
            return;
        }
        if field == -2 && datum >= 0 {
            vars.db_mut(kind).reset_datum(t, datum as usize);
            return;
        }
    }
    if datum < 0 || field < 0 {
        log::warn!("WOLF: database cell {ty}/{datum}/{field} ({flags:#x}) out of range");
        return;
    }
    let (d, f) = (datum as usize, field as usize);
    match flags & 0xf000 {
        0x1000 => {
            if vars.db(kind).is_string(t, f) && vars.is_string(variable, scope) {
                // A string read assigns (0) or appends (1).
                let s = vars.db(kind).string(t, d, f);
                let s = if assign == 1 { vars.get_string(w, variable, scope) + &s } else { s };
                vars.set_string(variable, scope, s);
            } else {
                let v = vars.db(kind).int(t, d, f);
                let cur = vars.get(w, variable, scope);
                vars.set(w, variable, scope, apply(assign, cur, v));
            }
        }
        0 => {
            if vars.db(kind).is_string(t, f) {
                let text = if vars.is_string(variable, scope) {
                    vars.get_string(w, variable, scope)
                } else {
                    crate::text::expand_plain(vars, w, &name(0), scope)
                };
                let text = if assign == 1 { vars.db(kind).string(t, d, f) + &text } else { text };
                vars.db_mut(kind).set_string(t, d, f, text);
            } else {
                let v = vars.get(w, variable, scope);
                let cur = vars.db(kind).int(t, d, f);
                vars.db_mut(kind).set_int(t, d, f, apply(assign, cur, v));
            }
        }
        m => log::warn!("WOLF: database mode {m:#x}"),
    }
}

/// Assignment operators shared by 121 (0–8), 124 and 250.
pub fn apply(op: i32, cur: i32, v: i32) -> i32 {
    match op {
        0 => v,
        1 => cur.wrapping_add(v),
        2 => cur.wrapping_sub(v),
        3 => cur.wrapping_mul(v),
        4 => if v != 0 { cur.wrapping_div(v) } else { cur },
        5 => if v != 0 { cur.wrapping_rem(v) } else { 0 },
        6 => cur.max(v),
        7 => cur.min(v),
        8 => v.wrapping_abs(),
        _ => v,
    }
}

/// Whether an operand is a variable (≥ 1000000) or a constant.
pub fn is_variable(v: i32) -> bool {
    !matches!(slot(v, Scope::default()), Slot::Constant(_))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vars::EventRef;

    struct W;
    impl World for W {
        fn event_info(&self, _: EventRef, _: u32) -> i32 {
            0
        }
        fn set_event_info(&mut self, _: EventRef, _: u32, _: i32) {}
        fn event_graphic(&self, _: EventRef) -> String {
            String::new()
        }
        fn random(&mut self, _: i32) -> i32 {
            0
        }
    }

    fn run(v: &mut Vars, args: &[i32]) -> i32 {
        let cmd = Command { code: code::SET_VARIABLE, args: args.to_vec(), strings: Vec::new(), indent: 0, movement: None, extra: Vec::new() };
        set_variable(v, &mut W, &cmd, Scope::default());
        v.get(&mut W, args[0], Scope::default())
    }

    #[test]
    fn variable_operations_follow_game_exe() {
        let mut v = Vars::default();
        v.normal = vec![vec![0; 10]; 10];
        v.normal[0][1] = 100;
        v.normal[0][2] = 5000;
        // Base System defence: X *= V2 / 10000 in real numbers (flag 2).
        assert_eq!(run(&mut v, &[2_000_001, 2_000_002, 10_000, 0x3302]), 50);
        // The same in integers truncates the quotient first.
        v.normal[0][1] = 100;
        assert_eq!(run(&mut v, &[2_000_001, 2_000_002, 10_000, 0x3308]), 0);
        // Saturation at ±2000000000; x % 0 is 0.
        assert_eq!(run(&mut v, &[2_000_003, 1_500_000_000, 1_500_000_000, 0x000c]), 2_000_000_000);
        assert_eq!(run(&mut v, &[2_000_004, 7, 0, 0x400c]), 0);
        v.normal[0][5] = 1_900_000_000;
        assert_eq!(run(&mut v, &[2_000_005, 500_000_000, 0, 0x010c]), 2_000_000_000);
    }
}
