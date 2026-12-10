# crysirror-lua

Pure-Rust Lua for engine-hosted scripts. One interpreter runs Lua 5.3
instruction words; every front end produces them:

| Input | Module | Notes |
| --- | --- | --- |
| Source text | `compile` | Lexer, parser and code generator for the union of Lua 5.1, LuaJIT 2.x and Lua 5.2/5.3 syntax (`goto`/labels, `//`, bitwise operators, `\x`/`\z`/`\u{}`). |
| Lua 5.3 chunks | `chunk` | `luac` 5.3 output; 32-bit `size_t` chunks (AdvHD Script.arc). |
| Lua 5.1 chunks | `lua51` | `luac` 5.1 output, translated (globals through an environment upvalue, `TFORLOOP`, `CLOSE`, `CLOSURE` pseudo-instructions, `SETLIST` block words). Either byte order. |
| LuaJIT bytecode | `luajit` | Dump versions 1 (LuaJIT 2.0) and 2 (2.1), one-slot and GC64 two-slot (`FR2`) frames, stripped or with debug info. FFI 64-bit literals become numbers; complex constants are rejected. |

`loader::load_any` detects the format. `Lua::with_dialect` selects
`Dialect::Lua51`, `LuaJit` or `Lua53`: number formatting (`%.14g`, integral
floats without `.0` before 5.3), float-only literals, the 5.1 implicit `arg`
table, `__len`/`__eq` rules and the library set.

Runtime: metatables throughout (index/newindex chains, arithmetic, bitwise,
concatenation, comparison, length, `__call`, `__tostring`, `__metatable`),
error values (`error` with levels and positions, `pcall`, `xpcall`),
coroutines with separate stacks (a yield may not cross a host or built-in
call, as in Lua 5.1), userdata metatables for host objects
(`Lua::set_userdata_meta`), mark-sweep collection from explicit roots and a
per-call instruction budget.

Libraries: base (with `load`, `loadstring`, `require`/`package`, `module`,
`setfenv`/`getfenv` for 5.1/LuaJIT), `string`, `table` (with the 5.1
`getn`/`maxn`/`foreach`), `math`, `coroutine`, LuaJIT `bit` and `jit`
stubs, `os` (`time`, `clock`, `date`, `difftime`), `debug.traceback`, a
minimal `debug.getinfo` and `debug.getlocal` (slot values, including the
arguments of `require` as a native frame; chunks carry no local names, so
names read "(*temporary)"). `io` is host policy and not opened. Modules not in
`package.loaded`/`preload` come from `Host::require`.

Optional module: `cjson::module` builds lua-cjson 2.1 (`encode`, `decode`,
`null`, `new`, configuration getters at their defaults; the safe variant
returns `nil, message`) for hosts that register it (quick-cocos2d-x).

Call errors name the called value as LuaJIT/Lua do from the code alone,
so stripped chunks are covered: `attempt to call global 'f' (a nil value)`,
`field`, `method` (`SELF`, or LuaJIT's `MOV` + `TGETS`) and `upvalue`; Lua
5.3 puts the name after the type.

Not implemented: `string.dump`, `debug` hooks and local names, weak tables and
finalizers (`__gc`, `__mode`), LuaJIT FFI, `os.exit`/`os.remove`, and error
messages naming locals or indexed values (`attempt to index local 't'`).

## Validation (2026-12-01)

`tests/conformance.rs`: eight scripts (`tests/lua/*.lua`) print exactly
what LuaJIT 2.1 and Lua 5.1.5 print, from source and from
`luajit -bg` (GC64), `luajit -bg -W`, a 2.0-format dump and `luac` 5.1
(fixtures in `tests/lua/fixtures`, 44 runs; `callnames.lua` has LuaJIT
fixtures only, the Lua 5.1.5 reference build was not available when it was
added). `cjson` unit tests cover encoding, sparse arrays, escapes, decoding,
surrogate pairs and safe errors. All 620 Lua files of
cocos2d-x 3.17.2 and all 69 of 2.2.6 compile; LuaJIT dumps of the 620
(GC64 and `-W`) load. The WillPlus title menu (13 Script.arc chunks) still
runs on the interpreter (`crysirror-willplus`).

`tests/assignment.rs` pins the single-target `and`/`or` assignment semantics a
destination local shares with its operands (`t = init[t] or t` keeps `t` when
the lookup misses). Its expectations come from the Lua 5.1 manual, not from a
reference run: no stock 5.1 binary is installed on this build machine, so the
fixtures directory holds none for it.
