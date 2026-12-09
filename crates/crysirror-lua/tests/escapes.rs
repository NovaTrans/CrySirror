// SPDX-License-Identifier: MPL-2.0
//! Unknown string escapes follow the dialect: Lua 5.1 and LuaJIT keep the
//! backslash (the `luaX_lex` default arm), Lua 5.2+ rejects the sequence.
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

fn run(dialect: Dialect, source: &[u8]) -> anyhow::Result<String> {
    let mut lua = Lua::with_dialect(dialect);
    let function = lua.load_any(source, "@escapes.lua")?;
    let mut out = Capture(Vec::new());
    lua.call(&function, vec![], &mut out)?;
    Ok(String::from_utf8_lossy(&out.0).into_owned())
}

#[test]
fn lua51_keeps_unknown_escapes_literally() {
    let source = br#"print("a\!b\&c")"#;
    assert_eq!(run(Dialect::Lua51, source).unwrap(), "a\\!b\\&c\n");
    assert_eq!(run(Dialect::LuaJit, source).unwrap(), "a\\!b\\&c\n");
}

#[test]
fn lua53_rejects_unknown_escapes() {
    let error = format!("{:#}", run(Dialect::Lua53, br#"print("a\!b")"#).unwrap_err());
    assert!(error.contains("invalid escape"), "{error}");
}
