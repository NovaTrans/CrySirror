// SPDX-License-Identifier: MPL-2.0
//! A single-target assignment evaluates its right side before storing it
//! (`lparser.c` `restassign` / `luaK_storevar` store into the target only after
//! the whole expression produced a value), so a destination local that also
//! appears as an operand still reads its pre-assignment value. The retail
//! Artemis idiom `time = init[time] or time` depends on that: when the lookup
//! misses, `time` keeps the value it had on entry.
//!
//! Expectations follow the Lua 5.1 reference manual (2.5.3 `and`/`or` return one
//! of their operands; 2.4.2 assignment) rather than a differential fixture: no
//! stock 5.1 interpreter binary is installed on this build machine, so the
//! fixtures directory carries none for these scripts.

use crysirror_lua::{Dialect, Host, Lua, Value};

struct Capture(Vec<u8>);

impl Host for Capture {
    fn call(&mut self, _: &mut Lua, id: u32, _: Vec<Value>) -> anyhow::Result<Vec<Value>> {
        anyhow::bail!("no host function {id}")
    }
    fn print(&mut self, text: &[u8]) {
        self.0.extend_from_slice(text);
        self.0.push(b'\n');
    }
}

fn run(dialect: Dialect, source: &str) -> String {
    let mut lua = Lua::with_dialect(dialect);
    let function = lua.load_any(source.as_bytes(), "@assignment.lua").unwrap_or_else(|e| panic!("{e:#}"));
    let mut out = Capture(Vec::new());
    lua.call(&function, vec![], &mut out).unwrap_or_else(|e| panic!("{e:#}"));
    String::from_utf8_lossy(&out.0).into_owned()
}

/// Both 5.1 dialects share the compiler, so both must answer the same way.
fn both(source: &str) -> String {
    let lua51 = run(Dialect::Lua51, source);
    let luajit = run(Dialect::LuaJit, source);
    assert_eq!(lua51, luajit, "Lua 5.1 and LuaJIT disagree on\n{source}");
    lua51
}

/// `time = init[time] or time`: the failing retail site. The fallback operand is
/// the destination itself and the lookup misses, so `time` must survive.
#[test]
fn or_fallback_keeps_the_destination_local_when_the_lookup_misses() {
    let out = both("\
local init = { bg_fade = 'v1000' }
local time = '1000'
time = init[time] or time
print('miss=' .. tostring(time))
local hit = 'bg_fade'
hit = init[hit] or hit
print('hit=' .. tostring(hit))
");
    assert_eq!(out, "miss=1000\nhit=v1000\n");
}

/// The `and` twin: a truthy left operand leaves the destination untouched.
#[test]
fn and_fallback_keeps_the_destination_local_when_the_left_operand_is_truthy() {
    let out = both("\
local keep = 'keep'
keep = true and keep
print('and_truthy=' .. tostring(keep))
local miss = 'keep'
local none = nil
miss = none and miss
print('and_falsey=' .. tostring(miss))
local table_key = 'kept'
local row = { flag = true }
table_key = row.flag and table_key
print('and_lookup=' .. tostring(table_key))
");
    assert_eq!(out, "and_truthy=keep\nand_falsey=nil\nand_lookup=kept\n");
}

/// A literal `nil` (or `false`) left operand is the smallest shape of the same
/// defect: the `LOADNIL` writes the destination before the fallback reads it.
#[test]
fn nil_and_false_left_operands_do_not_erase_the_destination() {
    let out = both("\
local a = 'old'
a = nil or a
print('nil_or=' .. tostring(a))
local b = 'old'
b = false or b
print('false_or=' .. tostring(b))
local c = 'old'
c = nil and c
print('nil_and=' .. tostring(c))
");
    assert_eq!(out, "nil_or=old\nfalse_or=old\nnil_and=nil\n");
}

/// Chains and mixes: only the operand that names the destination is at risk, and
/// the result is whatever the chain yields, not the last register written.
#[test]
fn or_and_chains_keep_the_destination_local() {
    let out = both("\
local a, b = nil, nil
local chain = 'old'
chain = a or b or chain
print('chain_or=' .. tostring(chain))
local left, right, pick = 'L', nil, 'old'
pick = left and right or pick
print('mixed=' .. tostring(pick))
local first, second, target = 'x', nil, 'old'
target = (first or second) and target
print('parenthesised=' .. tostring(target))
local other = 'other'
local solo = 'old'
solo = nil or other
print('other=' .. tostring(solo))
");
    assert_eq!(
        out,
        "chain_or=old\nmixed=old\nparenthesised=old\nother=other\n",
    );
}

/// A global destination never aliases a register operand, and the multi-target
/// path already evaluates into fresh registers; both must not change.
#[test]
fn global_and_multi_target_assignments_do_not_change() {
    let out = both("\
gt = 'keepg'
local none = nil
gt = none or gt
print('global_or=' .. tostring(gt))
gt = true and gt
print('global_and=' .. tostring(gt))
local p, q, missing = 'P', 'Q', nil
p, q = missing or p, missing or q
print('multi=' .. tostring(p) .. ',' .. tostring(q))
local r, s = 'R', 'S'
r, s = s, r
print('swap=' .. tostring(r) .. ',' .. tostring(s))
");
    assert_eq!(out, "global_or=keepg\nglobal_and=keepg\nmulti=P,Q\nswap=S,R\n");
}

/// Short circuit still wins: the fallback operand is not evaluated when the left
/// operand decides the result.
#[test]
fn or_and_short_circuit_is_preserved() {
    let out = both("\
local calls = 0
local function bump()
  calls = calls + 1
  return 'fallback'
end
local a = 'left'
a = a or bump()
print('or_short=' .. tostring(a) .. ',' .. tostring(calls))
local b = nil
b = b or bump()
print('or_evaluates=' .. tostring(b) .. ',' .. tostring(calls))
local c = 'left'
c = c and bump()
print('and_evaluates=' .. tostring(c) .. ',' .. tostring(calls))
local d = nil
d = d and bump()
print('and_short=' .. tostring(d) .. ',' .. calls)
");
    assert_eq!(
        out,
        "or_short=left,0\nor_evaluates=fallback,1\nand_evaluates=fallback,2\nand_short=nil,2\n",
    );
}
