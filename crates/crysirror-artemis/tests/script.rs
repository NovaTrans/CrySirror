//! `script.rs` behaviour: the three Lua source extensions, `.iet` tag text,
//! `.asb` binary tokens and their visible failures.
//!
//! Fixtures are hand-synthesised bytes; real game scripts are only read
//! through `ARTEMIS_SAMPLE_DIR` by the gated sample test and never enter the
//! repository.

use crysirror_artemis::script::{parse, ItemKind, Script};
use crysirror_lua::{Dialect, Host, Lua, Value};
use std::path::Path;

/// The adapter builds its Lua VM as Lua 5.1; chunks never call the host.
struct NoHost;

impl Host for NoHost {
    fn call(&mut self, _: &mut Lua, id: u32, _: Vec<Value>) -> anyhow::Result<Vec<Value>> {
        anyhow::bail!("host call {id} from a source-only chunk")
    }
}

fn lua51() -> Lua {
    Lua::with_dialect(Dialect::Lua51)
}

fn lua_source(script: &Script) -> &[u8] {
    match script {
        Script::Lua { source, .. } => source,
        other => panic!("expected Lua source, got {other:?}"),
    }
}

fn items(script: &Script) -> &[crysirror_artemis::script::Item] {
    match script {
        Script::Tags(items) | Script::Asb(items) => items,
        other => panic!("expected a tag stream, got {other:?}"),
    }
}

fn tag(item: &crysirror_artemis::script::Item) -> (&str, &[(String, Option<String>)]) {
    match &item.kind {
        ItemKind::Tag { name, attrs } => (name, attrs),
        other => panic!("expected a tag, got {other:?}"),
    }
}

fn label(item: &crysirror_artemis::script::Item) -> &str {
    match &item.kind {
        ItemKind::Label(name) => name,
        other => panic!("expected a label, got {other:?}"),
    }
}

#[test]
fn test_script_lua_sources_compile_on_shared_lua51() {
    let ast = b"ast = {\n  {\n    {\"synthetic_tag\", file=\"synthetic_bg\", id=3, lv=3},\n  },\n  label = { main = 1 },\n}\n".to_vec();
    let framework = b"function synthetic_entry()\n  return 42\nend\n".to_vec();
    let ipt = b"ipt = {\n  mode = \"cut\",\n  base = {\"synthetic_base\", x=0, y=0, w=2560, h=1440},\n}\n".to_vec();
    let mut lua = lua51();
    let cases: [(&str, &Vec<u8>, &str); 3] = [
        ("script/synthetic.ast", &ast, "ast"),
        ("system/init.lua", &framework, "synthetic_entry"),
        ("ui/synthetic.ipt", &ipt, "ipt"),
    ];
    for (name, source, global) in cases {
        let script = parse(name, source).expect("Lua source parses");
        assert_eq!(lua_source(&script), source.as_slice(), "{name}: bytes unchanged");
        let chunk = script
            .compile_on(&mut lua)
            .unwrap_or_else(|error| panic!("{name}: {error:#}"));
        lua.call(&chunk, vec![], &mut NoHost)
            .unwrap_or_else(|error| panic!("{name}: chunk runs: {error:#}"));
        assert_ne!(
            lua.global(global).type_name(),
            "nil",
            "{name}: defines the {global} global"
        );
    }
    let entry = lua.global("synthetic_entry");
    let out = lua.call(&entry, vec![], &mut NoHost).expect("call synthetic_entry");
    assert_eq!(out[0].as_i64(), Some(42), "the shared Lua 5.1 ran the chunk");
}

#[test]
fn test_script_lua_sources_pass_through_unchanged() {
    // CRLF terminators and CP932 bytes inside a comment (two real `.ipt`
    // samples are like this): the layer must hand the bytes on untouched.
    let source: &[u8] = b"ast = {\r\n\t-- \x92\xca\x8f\xed\r\n\t{ {\"msgoff\"} },\r\n}\r\n";
    let script = parse("script/synthetic.ast", source).expect("parses");
    match &script {
        Script::Lua { name, source: kept } => {
            assert_eq!(name, "script/synthetic.ast");
            assert_eq!(kept.as_slice(), source, "no byte, terminator or encoding touched");
        }
        other => panic!("expected Lua source, got {other:?}"),
    }
    // The untouched bytes still compile on the shared Lua 5.1.
    let mut lua = lua51();
    script.compile_on(&mut lua).expect("CP932 comments compile");

    // A bare name without source is still a Lua chunk.
    let empty = parse("system/init.lua", b"").expect("empty source parses");
    assert!(lua_source(&empty).is_empty());
}

#[test]
fn test_script_parses_iet_labels_tags_and_lua_blocks() {
    let text = "\
// boot script
*top
[lua]
function go(e)
  e:tag{\"x\"} -- keeps // out of Lua
end
[/lua]
[calllua function=\"go\"][wt]
[loading off logo]
[if estimate=\"$t.flag != 0\"][load file=\"$t.flag\"][/if]
[text key='single quoted']
// [synthetic mode=\"1\" level=\"2\"]
";
    let script = parse("system/first.iet", text.as_bytes()).expect("parses");
    let items = items(&script);
    assert_eq!(items.len(), 9, "{items:#?}");
    assert_eq!(label(&items[0]), "top");
    assert_eq!(items[0].line, Some(2));
    assert_eq!(items[0].source, "system/first.iet");
    match &items[1].kind {
        ItemKind::Lua(block) => {
            let block = std::str::from_utf8(block).expect("UTF-8 block");
            assert_eq!(
                block, "function go(e)\n  e:tag{\"x\"} -- keeps // out of Lua\nend\n",
                "block interior verbatim, including the Lua comment"
            );
        }
        other => panic!("expected a Lua block, got {other:?}"),
    }
    assert_eq!(items[1].line, Some(3));
    let (name, attrs) = tag(&items[2]);
    assert_eq!((name, items[2].line), ("calllua", Some(8)));
    assert_eq!(attrs, [("function".to_string(), Some("go".to_string()))]);
    let (name, attrs) = tag(&items[3]);
    assert_eq!(name, "wt");
    assert!(attrs.is_empty());
    let (name, attrs) = tag(&items[4]);
    assert_eq!(name, "loading");
    assert_eq!(attrs, [("off".to_string(), None), ("logo".to_string(), None)]);
    let (name, attrs) = tag(&items[5]);
    assert_eq!((name, items[5].line), ("if", Some(10)));
    assert_eq!(attrs, [("estimate".to_string(), Some("$t.flag != 0".to_string()))]);
    let (name, attrs) = tag(&items[6]);
    assert_eq!(name, "load");
    assert_eq!(attrs, [("file".to_string(), Some("$t.flag".to_string()))]);
    assert_eq!(tag(&items[7]).0, "/if");
    let (name, attrs) = tag(&items[8]);
    assert_eq!(name, "text");
    assert_eq!(attrs, [("key".to_string(), Some("single quoted".to_string()))]);
}

#[test]
fn test_script_iet_parses_labels_tags_and_lua_blocks() {
    // The shape of the real `system/first.iet`: CRLF, comment banners, several
    // groups on one line, flag attributes, a quoted comparison, `[stop]`.
    let text = "/////////////////////////////////////////////////////\r\n\
// synthetic banner\r\n\
*top\r\n\
//\t[synthetic mode=\"1\" level=\"2\"]\r\n\
[lua]\r\n\
function synthetic_boot(engine)\r\n\
\te = engine\r\n\
end\r\n\
[/lua]\r\n\
[calllua function=\"synthetic_loading\"][wt]\r\n\
[loading off][wt]\r\n\
[if estimate=\"$t.flag != 0\"][load file=\"$t.flag\"][/if]\r\n\
[stop]\r\n\
[jump label=\"top\"]\r\n";
    let script = parse("system/first.iet", text.as_bytes()).expect("parses");
    let items = items(&script);
    assert_eq!(items.len(), 11, "{items:#?}");
    assert_eq!(label(&items[0]), "top");
    assert_eq!(items[0].line, Some(3));
    match &items[1].kind {
        ItemKind::Lua(block) => {
            let block = std::str::from_utf8(block).expect("UTF-8 block");
            assert!(block.contains("\r\n\t"), "CRLF and indentation preserved: {block:?}");
            assert!(block.starts_with("function synthetic_boot(engine)\r\n"));
            assert!(block.ends_with("end\r\n"));
        }
        other => panic!("expected a Lua block, got {other:?}"),
    }
    // Two groups on one line stay two items on the same line.
    assert_eq!(tag(&items[2]).0, "calllua");
    assert_eq!(tag(&items[3]).0, "wt");
    assert_eq!((items[2].line, items[3].line), (Some(10), Some(10)));
    let (name, attrs) = tag(&items[4]);
    assert_eq!((name, items[4].line), ("loading", Some(11)));
    assert_eq!(attrs, [("off".to_string(), None)]);
    assert_eq!(tag(&items[5]).0, "wt");
    assert_eq!(tag(&items[6]).0, "if");
    assert_eq!(tag(&items[7]).0, "load");
    assert_eq!(tag(&items[8]).0, "/if");
    assert_eq!(tag(&items[9]).0, "stop");
    assert_eq!(tag(&items[10]).0, "jump");
    assert_eq!(tag(&items[10]).1, [("label".to_string(), Some("top".to_string()))]);
    // The comment line holding `[debug …]` produced no item.
    assert!(items.iter().all(|item| item.line != Some(4)));
}

/// A hand-built `.asb` image.
enum Asb<'a> {
    Label(&'a str),
    Command(&'a str, i32, &'a [(&'a str, &'a str)]),
}

fn asb(entries: &[Asb<'_>], tail: &[u8]) -> Vec<u8> {
    let mut out = b"ASB\0\0".to_vec();
    out.extend_from_slice(&(entries.len() as i32).to_le_bytes());
    fn text(out: &mut Vec<u8>, value: &str) {
        out.extend_from_slice(&(value.len() as i32).to_le_bytes());
        out.extend_from_slice(value.as_bytes());
        out.push(0);
    }
    for entry in entries {
        match entry {
            Asb::Label(name) => {
                out.extend_from_slice(&1i32.to_le_bytes());
                text(&mut out, name);
            }
            Asb::Command(name, line, attrs) => {
                out.extend_from_slice(&0i32.to_le_bytes());
                text(&mut out, name);
                out.extend_from_slice(&line.to_le_bytes());
                out.extend_from_slice(&(attrs.len() as i32).to_le_bytes());
                for (key, value) in *attrs {
                    text(&mut out, key);
                    text(&mut out, value);
                }
            }
        }
    }
    out.extend_from_slice(tail);
    out
}

#[test]
fn test_script_parses_asb_commands_and_labels() {
    let bytes = asb(
        &[
            Asb::Label("main"),
            Asb::Command(
                "jump",
                7,
                &[("file", "system/script.asb"), ("label", "main")],
            ),
            Asb::Label("end"),
        ],
        &[],
    );
    let script = parse("system/script.asb", &bytes).expect("parses to the last byte");
    let items = items(&script);
    assert_eq!(items.len(), 3, "{items:#?}");
    assert_eq!(label(&items[0]), "main");
    assert_eq!(items[0].line, None, "labels carry no line number");
    assert_eq!(items[0].source, "system/script.asb");
    let (name, attrs) = tag(&items[1]);
    assert_eq!((name, items[1].line), ("jump", Some(7)));
    assert_eq!(
        attrs,
        [
            ("file".to_string(), Some("system/script.asb".to_string())),
            ("label".to_string(), Some("main".to_string()))
        ]
    );
    assert_eq!(label(&items[2]), "end");

    // Three bytes after the last item are a named failure, not silent data.
    let mut trailing = bytes.clone();
    trailing.extend_from_slice(&[0, 1, 2]);
    let error = parse("system/script.asb", &trailing)
        .expect_err("trailing bytes fail")
        .to_string();
    assert!(error.contains("3 trailing byte"), "{error}");
    assert!(error.contains("system/script.asb"), "{error}");
}

#[test]
fn test_script_asb_parses_commands_and_tags() {
    // A command with no attributes, and attribute strings whose length prefix
    // counts UTF-8 bytes rather than characters.
    let bytes = asb(
        &[
            Asb::Command("save", 0, &[]),
            Asb::Command("print", 12, &[("data", "…synthetic ünïcode…")]),
        ],
        &[],
    );
    let script = parse("system/save.asb", &bytes).expect("parses");
    let items = items(&script);
    assert_eq!(items.len(), 2);
    let (name, attrs) = tag(&items[0]);
    assert_eq!(name, "save");
    assert!(attrs.is_empty(), "a command may carry no attributes");
    let (name, attrs) = tag(&items[1]);
    assert_eq!((name, items[1].line), ("print", Some(12)));
    assert_eq!(attrs.len(), 1);
    assert_eq!(attrs[0].0, "data");
    assert_eq!(attrs[0].1.as_deref(), Some("…synthetic ünïcode…"));
}

#[test]
fn test_script_asb_unknown_type_fails_visibly() {
    let mut bytes = b"ASB\0\0".to_vec();
    bytes.extend_from_slice(&1i32.to_le_bytes());
    bytes.extend_from_slice(&2i32.to_le_bytes()); // type 2 is neither command nor label
    let error = parse("system/ui.asb", &bytes)
        .expect_err("unknown type fails")
        .to_string();
    assert!(error.contains("unknown ASB item type 2"), "{error}");
    assert!(error.contains("item 0"), "{error}");
    assert!(error.contains("system/ui.asb"), "{error}");

    // The index names the offending item, after a valid one.
    let mut bytes = b"ASB\0\0".to_vec();
    bytes.extend_from_slice(&2i32.to_le_bytes());
    bytes.extend_from_slice(&1i32.to_le_bytes());
    bytes.extend_from_slice(&1i32.to_le_bytes());
    bytes.extend_from_slice(b"l\0");
    bytes.extend_from_slice(&3i32.to_le_bytes());
    let error = parse("system/ui.asb", &bytes)
        .expect_err("unknown type fails")
        .to_string();
    assert!(error.contains("unknown ASB item type 3"), "{error}");
    assert!(error.contains("item 1"), "{error}");
}

#[test]
fn test_script_rejects_lua51_foreign_syntax() {
    // The adapter compiles in the VM's dialect and surfaces the shared
    // compiler's verdict; it never retries another dialect.
    let source: &[u8] = b"local x <const> = 1\n";
    let script = parse("script/bad.ast", source).expect("source passes through");
    let mut lua = lua51();
    let error = script
        .compile_on(&mut lua)
        .expect_err("the shared Lua 5.1 profile rejects 5.4 attributes");
    let error = format!("{error:#}");
    assert!(error.contains("unexpected symbol near '<'"), "{error}");
    assert_eq!(lua_source(&script), source, "a rejected chunk is not rewritten");

    // The VM keeps its dialect: 5.1 source still compiles and runs.
    let ok = parse("system/init.lua", b"return 5").expect("parses");
    let chunk = ok.compile_on(&mut lua).expect("5.1 source still compiles");
    let out = lua.call(&chunk, vec![], &mut NoHost).expect("runs");
    assert_eq!(out[0].as_i64(), Some(5));
}

#[test]
fn test_script_unknown_container_fails_with_name() {
    // Unknown extension.
    let error = parse("root.pfs", b"pf8").expect_err("unknown extension fails").to_string();
    assert!(error.contains("'.pfs'"), "{error}");
    assert!(error.contains("root.pfs"), "{error}");

    // Wrong magic.
    let error = parse("system/script.asb", b"ASBX\0\0")
        .expect_err("bad header fails")
        .to_string();
    assert!(error.contains("not an ASB container"), "{error}");

    // A string length that does not reach its NUL terminator.
    let mut bytes = b"ASB\0\0".to_vec();
    bytes.extend_from_slice(&1i32.to_le_bytes());
    bytes.extend_from_slice(&1i32.to_le_bytes());
    bytes.extend_from_slice(&2i32.to_le_bytes()); // claims two bytes
    bytes.extend_from_slice(b"l\0"); // but only one before the NUL
    let error = parse("system/ui.asb", &bytes)
        .expect_err("length mismatch fails")
        .to_string();
    assert!(error.contains("string length 2"), "{error}");
    assert!(error.contains("system/ui.asb"), "{error}");

    // A NUL inside the declared length: upstream reads up to the first NUL and
    // rejects the mismatch, so it is never a silent nameless string.
    let mut bytes = b"ASB\0\0".to_vec();
    bytes.extend_from_slice(&1i32.to_le_bytes());
    bytes.extend_from_slice(&1i32.to_le_bytes());
    bytes.extend_from_slice(&3i32.to_le_bytes());
    bytes.extend_from_slice(b"l\0l\0");
    let error = parse("system/ui.asb", &bytes)
        .expect_err("interior NUL fails")
        .to_string();
    assert!(error.contains("interior NUL"), "{error}");

    // `.iet` that is not UTF-8.
    let error = parse("system/first.iet", b"*top\n\x92\xca\n")
        .expect_err("non-UTF-8 fails")
        .to_string();
    assert!(error.contains("not UTF-8"), "{error}");
    assert!(error.contains("system/first.iet"), "{error}");
}

#[test]
fn test_script_unknown_extension_fails_with_name() {
    let error = parse("savedata/saveg", b"").expect_err("no extension fails").to_string();
    assert!(error.contains("without an extension"), "{error}");
    assert!(error.contains("savedata/saveg"), "{error}");

    let error = parse("launcher.exe", b"MZ").expect_err("unknown extension fails").to_string();
    assert!(error.contains("'.exe'"), "{error}");

    // Extensions are matched case-insensitively; the same bytes parse.
    let bytes = asb(&[Asb::Label("main")], &[]);
    let lower = parse("system/ui.asb", &bytes).expect("lower case parses");
    let upper = parse("system/UI.ASB", &bytes).expect("upper case parses");
    assert_eq!(items(&lower).len(), 1);
    assert_eq!(items(&upper).len(), 1);
    assert_eq!(label(&items(&upper)[0]), "main");
    assert_eq!(items(&upper)[0].source, "system/UI.ASB");
    assert_eq!(items(&lower)[0].source, "system/ui.asb");
}

#[test]
fn test_script_reload_is_deterministic() {
    let iet = b"*top\n[lua]\nreturn 1\n[/lua]\n[wt]\n";
    let first = parse("system/first.iet", iet).expect("parses");
    let second = parse("system/first.iet", iet).expect("parses again");
    assert_eq!(first, second, "re-parsing yields the same stream");

    let bytes = asb(&[Asb::Label("main"), Asb::Command("wt", 1, &[])], &[]);
    let first = parse("system/ui.asb", &bytes).expect("parses");
    let second = parse("system/ui.asb", &bytes).expect("parses again");
    assert_eq!(first, second, "re-parsing yields the same stream");

    let source = b"ipt = { base = {\"x\"} }\r\n";
    assert_eq!(
        parse("pa/ui/dialog.ipt", source).expect("parses"),
        parse("pa/ui/dialog.ipt", source).expect("parses again")
    );
}

#[test]
fn test_script_real_samples_compile_on_shared_lua() {
    // `ARTEMIS_SAMPLE_DIR` points at a directory holding the script entries of
    // the sample game (the pack itself is mounted by leaf 07.2; this leaf reads
    // whatever it is handed). Unset: the test is not runnable here.
    let dir = match std::env::var_os("ARTEMIS_SAMPLE_DIR") {
        Some(dir) => dir,
        None => {
            eprintln!("skip: ARTEMIS_SAMPLE_DIR is not set");
            return;
        }
    };
    let dir = Path::new(&dir);
    let listing = std::fs::read_dir(dir)
        .unwrap_or_else(|error| panic!("ARTEMIS_SAMPLE_DIR {}: {error}", dir.display()));
    let mut lua = lua51();
    let mut paths: Vec<_> = listing.map(|entry| entry.expect("entry").path()).collect();
    paths.sort();
    // A complete census: every entry is counted exactly once, and a rejected
    // chunk is reported with the shared compiler's own message instead of
    // stopping the run. The counts, not this test alone, are the evidence.
    let (mut ast, mut ipt, mut lua_files) = (0, 0, 0);
    let (mut compiled, mut asb, mut iet) = (0, 0, 0);
    let mut rejected: Vec<String> = Vec::new();
    for path in paths {
        if !path.is_file() {
            continue;
        }
        let name = path.to_string_lossy().into_owned();
        let bytes = std::fs::read(&path).unwrap_or_else(|error| panic!("{name}: {error}"));
        match path.extension().and_then(|ext| ext.to_str()).map(str::to_ascii_lowercase).as_deref() {
            Some("ast" | "ipt" | "lua") => {
                let script = parse(&name, &bytes).unwrap_or_else(|error| panic!("{name}: {error:#}"));
                assert_eq!(
                    lua_source(&script),
                    bytes.as_slice(),
                    "{name}: source bytes reach the VM unchanged"
                );
                if name.ends_with(".ast") {
                    ast += 1;
                } else if name.ends_with(".ipt") {
                    ipt += 1;
                } else {
                    lua_files += 1;
                }
                match script.compile_on(&mut lua) {
                    Ok(_) => compiled += 1,
                    Err(error) => rejected.push(format!("{error:#}")),
                }
            }
            Some("asb" | "iet") => {
                let script = parse(&name, &bytes).unwrap_or_else(|error| panic!("{name}: {error:#}"));
                let stream = items(&script);
                assert!(!stream.is_empty(), "{name}: parsed to an empty stream");
                let labels = stream.iter().filter(|item| matches!(item.kind, ItemKind::Label(_))).count();
                let blocks = stream.iter().filter(|item| matches!(item.kind, ItemKind::Lua(_))).count();
                eprintln!(
                    "container {name}: items={} labels={labels} tags={} lua_blocks={blocks}",
                    stream.len(),
                    stream.len() - labels - blocks
                );
                if name.ends_with(".asb") {
                    asb += 1;
                } else {
                    iet += 1;
                }
            }
            other => panic!("{}: unexpected sample kind {other:?}", path.display()),
        }
    }
    let lua_total = ast + ipt + lua_files;
    eprintln!(
        "real samples: lua_total={lua_total} (ast={ast} ipt={ipt} lua={lua_files}) \
         lua_compiled={compiled} lua_rejected={} containers_parsed={} (asb={asb} iet={iet}) \
         dir={}",
        rejected.len(),
        asb + iet,
        dir.display()
    );
    for error in &rejected {
        eprintln!("rejected: {error}");
    }
    assert_eq!(
        compiled + rejected.len(),
        lua_total,
        "every Lua source is either compiled or reported"
    );
    assert!(lua_total > 0 && asb + iet > 0, "sample directory holds no scripts");
}

#[test]
fn test_script_binary_chunk_header_goes_to_shared_loader() {
    // Every real `.ast`/`.lua`/`.ipt` in the sample is source text, so the
    // binary route is pinned synthetically: a 0x1b first byte must reach the
    // shared `load_any`, whose format loaders name the header. The source
    // compiler would instead report a syntax error on the same bytes.
    let cases: [(&[u8], &str); 3] = [
        (&b"\x1bLua\x53\x00\x19\x93"[..], "LUAC_DATA"),
        (&b"\x1bLua\x51\x00"[..], "not a Lua 5.1 binary chunk"),
        (&b"\x1bLJ\x02"[..], "truncated LuaJIT dump"),
    ];
    for (bytes, message) in cases {
        let script = parse("system/init.lua", bytes).expect("bytes pass through");
        assert_eq!(lua_source(&script), bytes, "bytecode reaches the loader unchanged");
        let error = format!(
            "{:#}",
            script
                .compile_on(&mut lua51())
                .expect_err("a truncated binary chunk is rejected")
        );
        assert!(error.contains(message), "{error}");
        assert!(!error.contains("unexpected symbol"), "{error}: took the source compiler");
    }
}
