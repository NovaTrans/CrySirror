//! `CLua` bindings on the shared Lua 5.1 VM, the tag dispatch point and the
//! static usage census.
//!
//! The two name tables are the executable's contiguous ones
//! (`docs/native-api/artemis.md`): 44 `CLua` methods at `0x3E0308-0x3E05D1` and
//! 146 script tags at `0x3D7058-0x3D76B3`. Both are lower bounds of an
//! open-ended surface — luabind fills its class registry at run time and
//! `macroadd`/`macrodel` add tags — so the set this module registers is
//!
//!   registered = corpus usage surface ∪ 44 static method names
//!
//! and the two sides of that set answer differently, as luabind does:
//!
//! - inside the set, `e:<name>` is a real host function; a method without an
//!   implementation fails visibly and names itself (the contract is Open),
//! - outside the set, the index returns `nil` and counts the probe in
//!   [`Bindings::diagnostics`], which is what an unregistered luabind method
//!   answers. A framework guard such as `if e.foo then` therefore keeps
//!   working without this crate claiming the method exists.
//!
//! `tags.*` handlers are not rewritten here. They are Lua functions of the
//! game's own framework (`system/extend/*.lua`) and run on the shared VM
//! unchanged; this module only routes a tag to `tags[name]`, to the native
//! catalogue, or to a visible failure. The framework hands that table to the
//! engine with `e:setTagFilter(tags)` (`system/adv/var.lua`); the call belongs
//! to the later contract, so routing here reads the `tags` global the framework
//! passes in, which is the same table. Six names exist on both sides
//! ([`DUAL_TAGS`]) and their native precedence is not established, so they fail
//! instead of being guessed.
//!
//! Implemented methods carry the semantic their call sites establish:
//! `include` compiles the named pack entry on the shared VM (the framework
//! passes `system/….lua` paths), `now` is the framework's millisecond clock
//! (`system/extra/bgm.lua` adds `time * 1000`, `system/adv/vsync.lua` compares
//! a 200 ms window), `isFileExists` asks the mounted pack, and `tag` /
//! `enqueueTag` queue a native tag for the machine's queue.

use crate::pfs::Pack;
use crate::script::{self, ItemKind};
use anyhow::{bail, Context, Result};
use crysirror_lua::{Host, Lua, Value};
use crysirror_resource::Archive;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;
use std::time::Instant;

/// `CLua` bound method names from the executable's contiguous name table.
pub const CLUA_METHODS: [&str; 44] = [
    "include", "setHttpResponse", "debugSkip", "now", "getFrameNumber", "isFileExists",
    "convertEncoding", "enqueueTag", "setMagicPath", "setEventFilter", "setTagFilter",
    "getScriptStatus", "setLogFilter", "getScriptWaitReason", "setScriptStatus",
    "setScriptStack", "getScriptStack", "restoreFontCache", "getScriptBlock", "bindSurface",
    "setEventHandler", "unbindSurface", "bindSurfaceAsync", "isLoadingSurface",
    "clearSurfaceLoadQueue", "isPush", "loadPngComments", "isDownEdge", "isDown", "isDecide",
    "isUpEdge", "getTouchCount", "getMousePoint", "setUseMultiTouch", "getTouchPoint",
    "setFlickSensitivity", "setUseTouchHold", "setUseGlobalCapture", "overrideKey",
    "callShellExecute", "initNis", "dumpMemoryStatus", "writeClipboard", "callOeAPI",
];

/// Native script tag catalogue from the executable's contiguous name table.
pub const NATIVE_TAGS: [&str; 146] = [
    "backlog", "goto", "tag", "stop", "jump", "call", "return", "exit", "calllua",
    "callnative", "debug", "debugprint", "debugreload", "dialog", "caption", "statusbar",
    "openbrowser", "keyconfig", "mouse", "rclick", "avoid", "autosave", "save", "load",
    "unison", "reset", "slider", "uidel", "@", "wait", "rt", "scein", "sceout", "fontdefault",
    "fontinit", "/font", "scetween", "prohibit", "indent", "wordparts", "ruby", "/ruby",
    "link", "/link", "linkreset", "linkenable", "linkdisable", "chgmsg", "/chgmsg",
    "backloglayer", "writebacklog", "glyph", "ime", "automode", "alreadyread", "hide", "exec",
    "lyc", "lydel", "lyrename", "lyprop", "lyshader", "lyevent", "lydrag", "lyedit", "lysave",
    "lytween", "lytweendel", "tweenset", "/tweenset", "anime", "animedel", "setonclick",
    "delonclick", "setonrollover", "delonrollover", "setonrollout", "delonrollout",
    "setondragin", "delondragin", "setondrag", "delondrag", "setondragout", "delondragout",
    "setonpush", "delonpush", "setonautomodein", "delonautomodein", "setonautomodeout",
    "delonautomodeout", "setoncommandskipin", "deloncommandskipin", "setoncommandskipout",
    "deloncommandskipout", "setoncontrolskipin", "deloncontrolskipin", "setoncontrolskipout",
    "deloncontrolskipout", "setonhidein", "delonhidein", "setonhideout", "delonhideout",
    "setonbacklogin", "delonbacklogin", "setonbacklogout", "delonbacklogout",
    "setonwindowbutton", "delonwindowbutton", "setondirchg", "delondirchg", "setonvideofinish",
    "delonvideofinish", "setonsoundfinish", "delonsoundfinish", "flip", "trans", "takess",
    "savess", "splay", "sfadein", "sfadeout", "sstop", "sxfade", "sfade", "span", "seplay",
    "sefadein", "sefadeout", "sestop", "sefade", "sepan", "voice", "/voice", "video",
    "vibrate", "if", "elseif", "loop", "file", "httpget", "httppost", "purchase", "trophy",
    "macroadd", "macrodel", "EXIT",
];

/// Names present both in the native catalogue and as `tags.*` Lua functions.
///
/// The original dispatcher's precedence between the two is not established
/// (no execution, and the two tables are independent), so these tags stay at a
/// visible failure instead of being routed by guesswork.
pub const DUAL_TAGS: [&str; 6] = ["call", "goto", "jump", "stop", "trans", "wait"];

/// Script access shared by the bindings and the machine: the mounted pack in
/// production, a literal map in tests.
pub trait ScriptSource: Send + Sync {
    /// Bytes of one script entry by pack path (`/` separated).
    fn read_script(&self, name: &str) -> Result<Vec<u8>>;
    /// Every published entry path, used by [`Census::run`].
    fn script_names(&self) -> Vec<String>;
    /// Whether the pack publishes `name`, without decrypting the payload.
    ///
    /// `e:isFileExists` asks this: a payload that cannot be read is still a
    /// present entry, so existence is a directory question.
    fn has_script(&self, name: &str) -> bool {
        self.read_script(name).is_ok()
    }
}

impl ScriptSource for Pack {
    fn read_script(&self, name: &str) -> Result<Vec<u8>> {
        self.open(name)
    }
    fn script_names(&self) -> Vec<String> {
        self.entries().iter().map(|entry| entry.path.clone()).collect()
    }
    fn has_script(&self, name: &str) -> bool {
        self.resolve(name).is_some()
    }
}

/// One queued native tag (`e:tag` / `e:enqueueTag`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueuedTag {
    /// Tag name, the first element of the Lua table the framework passes.
    pub name: String,
    /// Named attributes in table order; the positional name is not repeated.
    pub attrs: Vec<(String, Option<String>)>,
}

/// Where the machine finds a handler for a tag name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    /// Native catalogue only: a Rust handler, `Open` outside this leaf.
    Native,
    /// A `tags.<name>` function of the game's Lua framework.
    Lua,
    /// Both sides define it; precedence is not established.
    Dual,
    /// Neither side defines it.
    Unknown,
}

/// Registered `CLua` methods on the shared Lua and the queue they feed.
pub struct Bindings {
    source: Arc<dyn ScriptSource>,
    /// Method name per host-function id; `Host::call` receives only the id.
    names: Vec<String>,
    /// Host-function id per registered method name.
    methods: BTreeMap<String, u32>,
    /// Handle of the `e` event object handed to Lua as a userdata.
    object: u32,
    /// Count of `e:<name>` probes outside the registered set, per name.
    diagnostics: BTreeMap<String, u64>,
    queue: VecDeque<QueuedTag>,
    started: Instant,
}

impl Bindings {
    /// The `e` userdata handle. Any value works; it only has to be recognisable
    /// as this adapter's object in `Host::index`.
    pub const OBJECT: u32 = 0x4152_5445;

    /// Registers the usage surface of `source` united with [`CLUA_METHODS`].
    ///
    /// The surface comes from [`Census`], i.e. from the scripts this pack
    /// actually ships, because the full native registry is not statically
    /// closable.
    pub fn new(source: Arc<dyn ScriptSource>) -> Result<Self> {
        let census = Census::run(source.as_ref())?;
        Ok(Self::with_surface(source, census.clua_used))
    }

    /// Registers `used` united with [`CLUA_METHODS`], without a census pass.
    pub fn with_surface(
        source: Arc<dyn ScriptSource>,
        used: impl IntoIterator<Item = String>,
    ) -> Self {
        let mut known: BTreeSet<String> = used.into_iter().collect();
        known.extend(CLUA_METHODS.iter().map(|name| (*name).to_string()));
        let mut names = Vec::new();
        let mut methods = BTreeMap::new();
        for name in known {
            let id = names.len() as u32;
            methods.insert(name.clone(), id);
            names.push(name);
        }
        Self {
            source,
            names,
            methods,
            object: Self::OBJECT,
            diagnostics: BTreeMap::new(),
            queue: VecDeque::new(),
            started: Instant::now(),
        }
    }

    /// The `e` event object to pass to `[calllua]` functions.
    pub fn object(&self) -> Value {
        Value::UserData(self.object)
    }

    /// The registered method names in id order.
    pub fn registered(&self) -> &[String] {
        &self.names
    }

    /// Whether `name` is registered (the known set of this leaf).
    pub fn is_known(&self, name: &str) -> bool {
        self.methods.contains_key(name)
    }

    /// Names probed through `e:<name>` that are outside the registered set.
    pub fn diagnostics(&self) -> &BTreeMap<String, u64> {
        &self.diagnostics
    }

    /// Tags queued by `e:tag` / `e:enqueueTag`, in arrival order.
    pub fn queued(&self) -> &VecDeque<QueuedTag> {
        &self.queue
    }

    pub fn queue_empty(&self) -> bool {
        self.queue.is_empty()
    }

    pub fn take_tag(&mut self) -> Option<QueuedTag> {
        self.queue.pop_front()
    }

    /// Milliseconds since this binding set was created: the framework's clock,
    /// see the module note on `now`.
    pub fn elapsed_ms(&self) -> i64 {
        i64::try_from(self.started.elapsed().as_millis()).unwrap_or(i64::MAX)
    }

    /// Resolves a tag name to its handler side.
    ///
    /// A [`DUAL_TAGS`] name is dual even when the Lua state of a synthetic
    /// fixture has not loaded the framework: in the shipped game both tables
    /// own it, which is why the name stays Open.
    pub fn route(&self, lua: &Lua, name: &str) -> Route {
        let native = NATIVE_TAGS.contains(&name);
        let lua_side = match lua.global("tags") {
            Value::Table(table) => !matches!(
                lua.get_field(table, name).unwrap_or(Value::Nil),
                Value::Nil
            ),
            _ => false,
        };
        match (native, lua_side) {
            _ if DUAL_TAGS.contains(&name) => Route::Dual,
            (true, true) => Route::Dual,
            (true, false) => Route::Native,
            (false, true) => Route::Lua,
            (false, false) => Route::Unknown,
        }
    }

    /// The `tags.<name>` function, if the framework defined one.
    pub fn lua_tag(&self, lua: &Lua, name: &str) -> Option<Value> {
        match lua.global("tags") {
            Value::Table(table) => match lua.get_field(table, name).unwrap_or(Value::Nil) {
                Value::Nil => None,
                other => Some(other),
            },
            _ => None,
        }
    }

    fn include(&mut self, lua: &mut Lua, args: &[Value]) -> Result<()> {
        let path = match args.first() {
            Some(value) => path_arg(value, "include")?,
            None => bail!("CLua `include` needs the script path as its first argument"),
        };
        let bytes = self
            .source
            .read_script(&path)
            .with_context(|| format!("CLua include `{path}`"))?;
        let script = script::parse(&path, &bytes)?;
        let chunk = script.compile_on(lua)?;
        lua.call(&chunk, Vec::new(), self)
            .with_context(|| format!("CLua include `{path}`: chunk"))?;
        Ok(())
    }

    fn enqueue(&mut self, lua: &Lua, method: &str, args: &[Value]) -> Result<()> {
        let table = match args.first() {
            Some(Value::Table(table)) => *table,
            Some(other) => bail!(
                "CLua `{method}` takes a tag table, not a {} value",
                other.type_name()
            ),
            None => bail!("CLua `{method}` takes a tag table as its first argument"),
        };
        let name = match lua.table(table)?.get(&Value::Int(1)) {
            Value::Str(name) => String::from_utf8_lossy(&name).into_owned(),
            other => bail!(
                "CLua `{method}`: the first table element is {}, not the tag name",
                other.type_name()
            ),
        };
        let mut attrs = Vec::new();
        let mut key = Value::Nil;
        while let Some((next, value)) = lua.table(table)?.next(&key)? {
            key = next.clone();
            let name = match &key {
                // `e:tag{"bg", "first"}`: element 1 is the tag name, later
                // integers are positional arguments, which the native readers
                // key "0", "1", … (`.asb` stores those very keys).
                Value::Int(1) => continue,
                Value::Int(index) if *index >= 2 => (index - 2).to_string(),
                other => match other.as_bytes() {
                    Some(bytes) => String::from_utf8_lossy(bytes).into_owned(),
                    None => bail!(
                        "CLua `{method}` tag `{name}`: attribute name {} is not a string or a positional index",
                        other.type_name()
                    ),
                },
            };
            attrs.push((name, attr_value(&value)?));
        }
        self.queue.push_back(QueuedTag { name, attrs });
        Ok(())
    }
}

impl Host for Bindings {
    fn index(&mut self, lua: &mut Lua, object: u32, key: &Value) -> Result<Value> {
        if object != self.object {
            bail!("userdata {object} is not the Artemis event object");
        }
        let Some(bytes) = key.as_bytes() else {
            bail!(
                "the Artemis event object is indexed by method name, not a {} value",
                key.type_name()
            );
        };
        let name = String::from_utf8_lossy(bytes).into_owned();
        match self.methods.get(&name) {
            Some(id) => Ok(lua.host_function(*id)),
            // luabind answers `nil` for a method it never registered; the
            // framework uses that in existence probes, so it is recorded
            // instead of being turned into an error.
            None => {
                *self.diagnostics.entry(name).or_insert(0) += 1;
                Ok(Value::Nil)
            }
        }
    }

    fn call(&mut self, lua: &mut Lua, id: u32, args: Vec<Value>) -> Result<Vec<Value>> {
        let name = match self.names.get(id as usize) {
            Some(name) => name.clone(),
            None => bail!("CLua host function {id} is not registered"),
        };
        // `e:include(x)` is `e.include(e, x)`: a bound method receives the
        // object as `self`, exactly as luabind passes it.
        let args = match args.first() {
            Some(Value::UserData(object)) if *object == self.object => &args[1..],
            _ => &args[..],
        };
        match name.as_str() {
            "include" => {
                self.include(lua, args)?;
                Ok(Vec::new())
            }
            "now" => Ok(vec![Value::Int(self.elapsed_ms())]),
            "isFileExists" => {
                let path = match args.first() {
                    Some(value) => path_arg(value, "isFileExists")?,
                    None => bail!("CLua `isFileExists` needs a path"),
                };
                Ok(vec![Value::Bool(self.source.has_script(&path))])
            }
            "tag" | "enqueueTag" => {
                self.enqueue(lua, &name, args)?;
                Ok(Vec::new())
            }
            other => bail!(
                "CLua method `{other}` is registered but has no implementation in this adapter: \
                 its native contract is still Open (docs/native-api/artemis.md), so the call fails \
                 instead of returning an invented value"
            ),
        }
    }

    fn require(&mut self, lua: &mut Lua, name: &str) -> Result<Option<Value>> {
        let candidate = if name.ends_with(".lua") {
            name.to_string()
        } else {
            format!("{}.lua", name.replace('.', "/"))
        };
        let bytes = match self.source.read_script(&candidate) {
            Ok(bytes) => bytes,
            Err(_) => return Ok(None),
        };
        let script = script::parse(&candidate, &bytes)?;
        Ok(Some(script.compile_on(lua)?))
    }

    fn print(&mut self, text: &[u8]) {
        log::info!("artemis lua: {}", String::from_utf8_lossy(text));
    }
}

fn path_arg(value: &Value, method: &str) -> Result<String> {
    match value.as_bytes() {
        Some(bytes) => Ok(String::from_utf8_lossy(bytes).into_owned()),
        None => bail!(
            "CLua `{method}` takes a path string, not a {} value",
            value.type_name()
        ),
    }
}

/// Attribute values keep their native string form; a number is written the way
/// the native parser receives it, and anything else is a named failure because
/// the tag grammar has no such value kind.
fn attr_value(value: &Value) -> Result<Option<String>> {
    Ok(match value {
        Value::Nil => None,
        Value::Str(bytes) => Some(String::from_utf8_lossy(bytes).into_owned()),
        Value::Int(number) => Some(number.to_string()),
        Value::Num(number) => Some(number.to_string()),
        other => bail!("tag attribute value {} has no script form", other.type_name()),
    })
}

// ---- census ----------------------------------------------------------------

/// What the shipped scripts exercise, counted by one implementation shared by
/// the example and the tests.
///
/// The scan is lexical on purpose: it reads the same bytes the VM receives and
/// never executes game code. Rules:
///
/// - `e:<name>` immediately followed by `(` or `{` is a `CLua` call. The
///   receiver must be the identifier `e`, so `file:sub(` does not count.
/// - `tags.<name>` preceded by `function` defines a Lua tag; every other
///   occurrence calls one.
/// - a `.ast` table whose first element is a string is a command entry; the
///   string is the command name (`{"bg", file=…}`).
/// - `.iet` and `.asb` are parsed by [`crate::script`] and every tag record
///   contributes its name.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Census {
    /// `.ast`, `.ipt`, `.lua` and `.iet` entries read.
    pub scripts: usize,
    pub by_extension: BTreeMap<String, usize>,
    /// `.asb` containers parsed to their last byte.
    pub asb_parsed: usize,
    pub clua_used: BTreeSet<String>,
    /// The subset called with `(`, which is the rule the 07.1 probe used. The
    /// difference is methods the framework only calls with a table literal
    /// (`e:debugSkip{…}`); both forms are calls, so both register.
    pub clua_paren: BTreeSet<String>,
    pub tags_defined: BTreeSet<String>,
    pub tags_called: BTreeSet<String>,
    pub ast_commands: BTreeMap<String, u64>,
    /// Tag names appearing in `.iet`/`.asb` records.
    pub container_tags: BTreeSet<String>,
}

impl Census {
    pub fn run(source: &dyn ScriptSource) -> Result<Self> {
        let mut names = source.script_names();
        names.sort();
        let mut census = Census::default();
        for name in names {
            let Some(extension) = extension(&name) else {
                continue;
            };
            match extension.as_str() {
                "ast" | "ipt" | "lua" => {
                    let bytes = source.read_script(&name)?;
                    *census.by_extension.entry(extension.clone()).or_insert(0) += 1;
                    census.scripts += 1;
                    scan_lua(&bytes, &extension, &mut census);
                }
                "iet" | "asb" => {
                    let bytes = source.read_script(&name)?;
                    let script = script::parse(&name, &bytes)?;
                    *census.by_extension.entry(extension.clone()).or_insert(0) += 1;
                    if extension == "asb" {
                        census.asb_parsed += 1;
                    } else {
                        census.scripts += 1;
                    }
                    match &script {
                        script::Script::Tags(items) | script::Script::Asb(items) => {
                            for item in items {
                                if let ItemKind::Tag { name, .. } = &item.kind {
                                    census.container_tags.insert(name.clone());
                                }
                            }
                        }
                        script::Script::Lua { .. } => {}
                    }
                }
                _ => continue,
            }
        }
        Ok(census)
    }

    /// Used `CLua` names outside the 44-name static table.
    pub fn clua_used_off_static_table(&self) -> Vec<&str> {
        self.clua_used
            .iter()
            .map(String::as_str)
            .filter(|name| !CLUA_METHODS.contains(name))
            .collect()
    }

    /// Every tag name the corpus exercises, from `.ast` commands and containers.
    pub fn tag_names(&self) -> BTreeSet<&str> {
        self.ast_commands
            .keys()
            .map(String::as_str)
            .chain(self.container_tags.iter().map(String::as_str))
            .collect()
    }

    /// Exercised tag names that are in the native catalogue.
    pub fn native_tags_used(&self) -> Vec<&str> {
        self.tag_names()
            .into_iter()
            .filter(|name| NATIVE_TAGS.contains(name))
            .collect()
    }

    /// Exercised tag names that are Lua-side only.
    pub fn lua_tags_used(&self) -> Vec<&str> {
        self.tag_names()
            .into_iter()
            .filter(|name| !NATIVE_TAGS.contains(name))
            .collect()
    }
}

fn extension(name: &str) -> Option<String> {
    name.rsplit_once('.')
        .map(|(_, extension)| extension.to_ascii_lowercase())
}

fn scan_lua(bytes: &[u8], extension: &str, census: &mut Census) {
    scan_clua(bytes, &mut census.clua_used, &mut census.clua_paren);
    scan_tags(bytes, census);
    // Only `.ast` files hold the framework's command tables; a `.lua` table
    // whose first element is a string is ordinary data.
    if extension == "ast" {
        scan_ast_commands(bytes, &mut census.ast_commands);
    }
}

fn is_ident_start(byte: u8) -> bool {
    byte.is_ascii_alphabetic() || byte == b'_'
}

fn is_ident(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

/// `e:<name>` followed by `(` or `{`, with the receiver being the identifier
/// `e` (so `file:sub(` is a string method, not a `CLua` call).
fn scan_clua(bytes: &[u8], out: &mut BTreeSet<String>, paren: &mut BTreeSet<String>) {
    let mut at = 0;
    while at + 2 < bytes.len() {
        if bytes[at] == b'e'
            && bytes[at + 1] == b':'
            && (at == 0 || !is_ident(bytes[at - 1]))
            && is_ident_start(bytes[at + 2])
        {
            let mut end = at + 2;
            while end < bytes.len() && is_ident(bytes[end]) {
                end += 1;
            }
            let mut after = end;
            while after < bytes.len() && matches!(bytes[after], b' ' | b'\t') {
                after += 1;
            }
            if after < bytes.len() && matches!(bytes[after], b'(' | b'{') {
                let name = String::from_utf8_lossy(&bytes[at + 2..end]).into_owned();
                if bytes[after] == b'(' {
                    paren.insert(name.clone());
                }
                out.insert(name);
            }
            at = end;
        } else {
            at += 1;
        }
    }
}

/// `function tags.<name>` defines, any other `tags.<name>` calls.
fn scan_tags(bytes: &[u8], census: &mut Census) {
    let mut at = 0;
    while at + 5 < bytes.len() {
        if bytes[at..].starts_with(b"tags.")
            && (at == 0 || !matches!(bytes[at - 1], b'.' | b'_') && !bytes[at - 1].is_ascii_alphanumeric())
            && is_ident_start(bytes[at + 5])
        {
            let mut end = at + 5;
            while end < bytes.len() && is_ident(bytes[end]) {
                end += 1;
            }
            let name = String::from_utf8_lossy(&bytes[at + 5..end]).into_owned();
            let mut before = at;
            while before > 0 && matches!(bytes[before - 1], b' ' | b'\t' | b'\r' | b'\n') {
                before -= 1;
            }
            let defines = before >= 8
                && &bytes[before - 8..before] == b"function"
                && (before == 8 || !is_ident(bytes[before - 9]));
            if defines {
                census.tags_defined.insert(name);
            } else {
                census.tags_called.insert(name);
            }
            at = end;
        } else {
            at += 1;
        }
    }
}

/// `.ast` command entries: a table whose first element is a string.
fn scan_ast_commands(bytes: &[u8], out: &mut BTreeMap<String, u64>) {
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] == b'{' {
            let mut cursor = at + 1;
            while cursor < bytes.len() && matches!(bytes[cursor], b' ' | b'\t' | b'\r' | b'\n') {
                cursor += 1;
            }
            if cursor < bytes.len() && bytes[cursor] == b'"' {
                let start = cursor + 1;
                let mut end = start;
                while end < bytes.len() && bytes[end] != b'"' && bytes[end] != b'\n' {
                    end += 1;
                }
                let mut after = end + 1;
                while after < bytes.len() && matches!(bytes[after], b' ' | b'\t' | b'\r' | b'\n') {
                    after += 1;
                }
                let closes = end < bytes.len()
                    && bytes[end] == b'"'
                    && after < bytes.len()
                    && matches!(bytes[after], b',' | b'}');
                if closes {
                    let name = String::from_utf8_lossy(&bytes[start..end]).into_owned();
                    if !name.is_empty() && name.bytes().all(|b| is_ident(b) || b == b'/') {
                        *out.entry(name).or_insert(0) += 1;
                    }
                }
            }
        }
        at += 1;
    }
}
