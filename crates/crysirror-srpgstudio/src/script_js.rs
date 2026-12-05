//! The script side: the 255 UTF-16LE units, the engine's prelude and `root`.
//!
//! `data.dts` carries the scripts as text, not bytecode: one plaintext store of
//! 255 UTF-16LE JavaScript units (`store:script` in
//! `docs/native-api/srpgstudio.md`). The engine hands them to the Windows script
//! engine in store order, after installing four `sys_*` helpers and publishing
//! the type library as the host object `root`; scripts define event-command
//! classes with `defineObject` and re-assign the `ScriptCall_*` hooks the native
//! side looks up by name at call time.
//!
//! This host is the adapter's own Boa context (the owner's ruling on ADR 0105's
//! registration surface): `crysirror-script-js` keeps its `Context` private and
//! fixes its hook set, so `root`/`ScriptCall_*` cannot be expressed through it.
//! The workspace pins one engine version (`boa_engine = "=0.20.0"`, a single
//! `Cargo.lock` entry) and `crysirror-tyrano`/`crysirror-cocos2d` follow the same
//! pattern, so this is not a second interpreter.
//!
//! `root` members are Rust native functions: the load-time minimal set is
//! registered from a lexical scan of the units themselves, and every call is
//! answered by a [`RootDispatch`] implementation over [`HostServices`] — the
//! adapter never fabricates an answer in script text. An unregistered member
//! fails by name instead of reading as `undefined`.

use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::io::{Read, Seek};
use std::marker::PhantomData;
use std::path::Path;

use anyhow::{Context as _, Result, anyhow, bail};
use boa_engine::object::builtins::JsProxy;
use boa_engine::object::{FunctionObjectBuilder, JsObject};
use boa_engine::property::Attribute;
use boa_engine::{Context, JsNativeError, JsResult, NativeFunction, Source};
/// The script value type, re-exported so the port names it through this module
/// instead of reaching for the interpreter: one module owns the engine
/// (`srpg_js_single_interpreter_only`).
pub(crate) use boa_engine::{JsString, JsValue};
/// The interpreter context, re-exported under a port-side name so the adapter
/// can pass it to [`event_command_object`] without naming the engine crate.
pub(crate) use boa_engine::Context as ScriptContext;
use crysirror_core::service::HostServices;

use crate::archive::sdts::{Store, read_record};
use crate::event::{AccessorAnswer, CommandObject};

/// Name of the global host object.
pub const ROOT: &str = "root";

/// One measured difference between the engine's script dialect and this host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DialectItem {
    /// Language feature or engine extension.
    pub feature: &'static str,
    /// What the original engine (JScript 5.8 plus the embedded prelude) does.
    pub native: &'static str,
    /// What `boa_engine` 0.20 does.
    pub boa: &'static str,
    /// What this host does about the difference.
    pub handling: &'static str,
    /// Corpus census behind the row (`0 uses`, a call count, ...).
    pub measured: &'static str,
}

/// A script dialect profile: the engine generation plus its measured differences.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JsProfile {
    /// Profile id, recorded in the adapter README.
    pub id: &'static str,
    /// One row per difference; see [`DialectItem`].
    pub dialect: &'static [DialectItem],
}

/// The JScript/ES3 dialect of `game.exe` 1.316, one row per difference.
pub const DIALECT: &[DialectItem] = &[
    DialectItem {
        feature: "Array.prototype.indexOf",
        native: "Absent from the ES3 core; `base\\base-top.js` installs a `for in` shim behind `if (!Array.indexOf)`",
        boa: "Present as an ES5 builtin, so the store's guard skips its own shim",
        handling: "None: both branches agree, so the shim is inert either way",
        measured: "8 call sites, 1 guard",
    },
    DialectItem {
        feature: "ES5 array/object helpers (`forEach`, `map`, `filter`, `Object.keys`, `JSON`, `String.prototype.trim`)",
        native: "Absent; the scripts predate them",
        boa: "Present",
        handling: "None needed: the corpus never calls them",
        measured: "0 uses each",
    },
    DialectItem {
        feature: "`parseInt` radix",
        native: "ES3: a leading zero means octal, so `parseInt('08')` is 0",
        boa: "ES5: decimal, so `parseInt('08')` is 8",
        handling: "The host keeps Boa's decimal reading; only a leading-zero string argument would disagree and none occurs",
        measured: "38 calls, 0 leading-zero literals",
    },
    DialectItem {
        feature: "Script mode",
        native: "ES3 grammar; no strict mode, and `class`/`let` are usable as names",
        boa: "Sloppy script by default, but `class`/`let` are reserved words",
        handling: "Units run as sloppy scripts; the store never uses either word as a name",
        measured: "0 directives, 51/2 occurrences inside comments or strings",
    },
    DialectItem {
        feature: "Regular expression literals",
        native: "ES3 regular expressions (no named groups, no lookbehind)",
        boa: "ES2015+ expressions",
        handling: "None: the corpus's literals use ES3 syntax only",
        measured: "61 literals",
    },
    DialectItem {
        feature: "`try`/`catch`",
        native: "JScript 5 supports it",
        boa: "Supported",
        handling: "None",
        measured: "6 blocks",
    },
    DialectItem {
        feature: "`switch` and labelled `break`",
        native: "Supported",
        boa: "Supported",
        handling: "None",
        measured: "47 switches, 96 labels",
    },
    DialectItem {
        feature: "Getter/setter object-literal syntax",
        native: "Absent",
        boa: "Present",
        handling: "None needed: the corpus uses plain `function` members",
        measured: "0 uses",
    },
    DialectItem {
        feature: "Trailing comma in an object or array literal",
        native: "The ES3 grammar disallows it; JScript tolerated it",
        boa: "Tolerated",
        handling: "None",
        measured: "0 in code (8 textual matches sit in comments)",
    },
    DialectItem {
        feature: "JScript conditional compilation (`@cc_on`)",
        native: "JScript extension the engine accepted",
        boa: "Absent",
        handling: "Not installed; a unit using it fails at load with its unit name",
        measured: "0 uses",
    },
    DialectItem {
        feature: "`ActiveXObject`, `WScript`, `uneval`",
        native: "The embedded prelude installs `WScript = {}` and replaces `ActiveXObject` with a shim that only constructs XMLHTTP objects; `uneval` is named next to the `sys_*` table",
        boa: "Absent",
        handling: "Not installed: these are platform escapes, not script semantics, and the corpus never reaches them",
        measured: "0 uses",
    },
    DialectItem {
        feature: "`eval` and `new Function`",
        native: "Used by the engine prelude only (`sys_executeCode`, `sys_isCondition`, `sys_getObjectFromString`)",
        boa: "Supported",
        handling: "The prelude keeps the engine contract; [`Js::eval_code`] is the event-code entry",
        measured: "0 uses inside the 255 units",
    },
    DialectItem {
        feature: "Line endings",
        native: "CRLF",
        boa: "CRLF and LF both accepted",
        handling: "None: units are decoded verbatim, never re-encoded",
        measured: "107,416 CRLF pairs",
    },
];

/// The profile of this engine build.
pub const SRPG_STUDIO_JS: JsProfile = JsProfile {
    id: "srpg-js-1",
    dialect: DIALECT,
};

/// What [`Js::load_store`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadReport {
    /// `.js` records in the store, in definition order.
    pub units: usize,
    /// Units that evaluated without an error.
    pub evaluated: usize,
    /// `(unit, error)` for each unit that failed, in definition order.
    pub failed: Vec<(String, String)>,
    /// The load-time minimal `root.*` set registered before the first unit ran.
    pub root_members: Vec<String>,
}

/// Answers a `root.<member>` call.
///
/// The adapter implements this over [`HostServices`] (`host_api::call_root` in
/// the sibling leaf); the script host only routes the call and never invents a
/// result.
pub trait RootDispatch {
    /// Answer one member call. `args` are the values the script passed.
    fn call_root(
        &mut self,
        host: &mut dyn HostServices,
        member: &str,
        args: &[JsValue],
    ) -> Result<JsValue>;

    /// Answer one member call whose result is an object built on the script
    /// side, or `None` when the member is answered as a value.
    ///
    /// The engine's `root.getEventCommandObject()` answers an `IDispatch` whose
    /// members are the running command's accessors, so the adapter has to build
    /// a JavaScript object, which needs the context. Every other member keeps
    /// the value path above.
    fn call_root_object(
        &mut self,
        _host: &mut dyn HostServices,
        _member: &str,
        _args: &[JsValue],
        _ctx: &mut Context,
    ) -> Option<Result<JsValue>> {
        None
    }
}

thread_local! {
    /// The host lent for the current script call on this thread.
    ///
    /// Only [`Lent`] writes it, and a `Js` holds a `!Send` Boa context, so a
    /// lend is never visible to another thread.
    static HOST: Cell<Option<*mut (dyn HostServices + 'static)>> = const { Cell::new(None) };
    /// The dispatch of the `Js` that is evaluating right now.
    static DISPATCH: RefCell<Option<Box<dyn RootDispatch>>> = const { RefCell::new(None) };
}

/// Lends one host to the script engine until it is dropped.
///
/// Nesting is allowed: the previous lend is restored on drop.
struct Lent<'a> {
    previous: Option<*mut (dyn HostServices + 'static)>,
    _host: PhantomData<&'a mut dyn HostServices>,
    _thread: PhantomData<*mut ()>,
}

impl<'a> Lent<'a> {
    /// Lend a host already borrowed exclusively by a [`HostScope`].
    fn from_scope(host: *mut (dyn HostServices + 'a)) -> Self {
        // SAFETY: the pointer comes from `Js::host`, which borrows the host for
        // `'a`; `Lent<'a>` is dropped before that borrow can end.
        Self::install(unsafe { std::mem::transmute::<_, *mut (dyn HostServices + 'static)>(host) })
    }

    fn install(pointer: *mut (dyn HostServices + 'static)) -> Self {
        let previous = HOST.with(|slot| slot.replace(Some(pointer)));
        Self {
            previous,
            _host: PhantomData,
            _thread: PhantomData,
        }
    }
}

impl Drop for Lent<'_> {
    fn drop(&mut self) {
        HOST.with(|slot| slot.set(self.previous));
    }
}

/// Runs `f` with the lent host, or `None` when no host is lent.
fn with_lent_host<R>(f: impl FnOnce(&mut dyn HostServices) -> R) -> Option<R> {
    let pointer = HOST.with(Cell::get)?;
    // SAFETY: the pointer is written only by `Lent`, which borrows the host
    // exclusively for its own lifetime, on this thread. Boa's `Context` is
    // `!Send`, so no evaluation can observe the lend from another thread, and
    // the reborrow below lives only for the call. `Lent` restores the previous
    // value on drop, including during unwinding.
    Some(unsafe { f(&mut *pointer) })
}

/// Moves one `Js` dispatch into the thread-local slot until dropped.
struct Dispatching<'a> {
    slot: &'a mut Option<Box<dyn RootDispatch>>,
}

impl<'a> Dispatching<'a> {
    fn new(slot: &'a mut Option<Box<dyn RootDispatch>>) -> Self {
        let taken = slot.take();
        DISPATCH.with(|current| *current.borrow_mut() = taken);
        Self { slot }
    }
}

impl Drop for Dispatching<'_> {
    fn drop(&mut self) {
        let restored = DISPATCH.with(|current| current.borrow_mut().take());
        *self.slot = restored;
    }
}

/// Takes the active dispatch for the duration of one member call.
struct Calling(Option<Box<dyn RootDispatch>>);

impl Calling {
    fn take() -> Option<Self> {
        DISPATCH
            .with(|slot| slot.borrow_mut().take())
            .map(|dispatch| Calling(Some(dispatch)))
    }

    fn dispatch(&mut self) -> &mut dyn RootDispatch {
        self.0
            .as_mut()
            .expect("calling guard owns a dispatch")
            .as_mut()
    }
}

impl Drop for Calling {
    fn drop(&mut self) {
        let restored = self.0.take();
        DISPATCH.with(|slot| *slot.borrow_mut() = restored);
    }
}

/// One `.js` record, decoded verbatim.
struct Unit {
    name: String,
    source: String,
}

/// A JavaScript host for one game.
pub struct Js {
    ctx: Context,
    profile: JsProfile,
    /// Target object of the `root` proxy; members are registered on it.
    root: JsObject,
    members: BTreeSet<String>,
    dispatch: Option<Box<dyn RootDispatch>>,
}

impl Js {
    /// Build the context, install the prelude and publish `root`.
    pub fn new(profile: &JsProfile) -> Result<Self> {
        let mut ctx = Context::default();
        ctx.eval(Source::from_bytes(PRELUDE.as_bytes()))
            .map_err(|error| anyhow!("srpg: script prelude: {error}"))?;
        let root = JsObject::with_object_proto(ctx.intrinsics());
        let proxy = JsProxy::builder(root.clone()).get(root_get).build(&mut ctx);
        ctx.register_global_property(JsString::from(ROOT), JsValue::from(proxy), Attribute::all())
            .map_err(|error| anyhow!("srpg: {ROOT}: {error}"))?;
        Ok(Self {
            ctx,
            profile: *profile,
            root,
            members: BTreeSet::new(),
            dispatch: None,
        })
    }

    /// The dialect profile this host runs.
    pub fn profile(&self) -> &JsProfile {
        &self.profile
    }

    /// Install the answerer for `root.*` calls.
    pub fn set_dispatch(&mut self, dispatch: Box<dyn RootDispatch>) {
        self.dispatch = Some(dispatch);
    }

    /// The `root.*` members registered so far.
    pub fn root_members(&self) -> &BTreeSet<String> {
        &self.members
    }

    /// Register one `root` member as a Rust native function.
    ///
    /// Registering a name twice keeps the first function, so a caller can seed
    /// the surface without tracking what the loader already added.
    pub fn register_root(&mut self, member: &str) -> Result<()> {
        if self.members.contains(member) {
            return Ok(());
        }
        validate_member(member)?;
        let name = JsString::from(member);
        let function = FunctionObjectBuilder::new(
            self.ctx.realm(),
            NativeFunction::from_copy_closure_with_captures(
                call_member,
                JsValue::from(name.clone()),
            ),
        )
        .name(name.clone())
        .length(0)
        .build();
        self.root
            .set(name, function, false, &mut self.ctx)
            .map_err(|error| anyhow!("srpg: {ROOT}.{member}: {error}"))?;
        self.members.insert(member.to_string());
        Ok(())
    }

    /// Decode every `.js` record and evaluate it in definition order.
    ///
    /// The load-time minimal `root.*` set (members reached outside function
    /// bodies) is registered before the first unit runs. A unit that fails does
    /// not stop the run: its error is reported with the unit name.
    pub fn load_store<R: Read + Seek>(
        &mut self,
        store: &Store,
        reader: &mut R,
    ) -> Result<LoadReport> {
        let units = decode_units(store, reader)?;
        let mut minimal = BTreeSet::new();
        for unit in &units {
            minimal.extend(scan_unit(&unit.source).root_load);
        }
        for member in &minimal {
            self.register_root(member)?;
        }
        let mut report = LoadReport {
            units: units.len(),
            evaluated: 0,
            failed: Vec::new(),
            root_members: minimal.into_iter().collect(),
        };
        let _dispatching = Dispatching::new(&mut self.dispatch);
        for unit in &units {
            let source =
                Source::from_bytes(unit.source.as_bytes()).with_path(Path::new(&unit.name));
            match self.ctx.eval(source) {
                Ok(_) => report.evaluated += 1,
                Err(error) => report.failed.push((unit.name.clone(), error.to_string())),
            }
        }
        let _ = self.ctx.run_jobs();
        Ok(report)
    }

    /// Evaluate script text as a script (the engine's `sys_executeCode` path).
    pub fn eval_code(&mut self, text: &str) -> Result<JsValue> {
        let _dispatching = Dispatching::new(&mut self.dispatch);
        let result = self.ctx.eval(Source::from_bytes(text.as_bytes()));
        let _ = self.ctx.run_jobs();
        result.map_err(|error| anyhow!("srpg: eval: {error}"))
    }

    /// One script value as text (`String(value)`), for callers that want a name
    /// or a message rather than the value itself.
    pub fn text(&mut self, value: &JsValue) -> Result<String> {
        value
            .to_string(&mut self.ctx)
            .map(|text| text.to_std_string_escaped())
            .map_err(|error| anyhow!("srpg: {error}"))
    }

    /// Call one engine→script hook by its current global.
    ///
    /// The lookup is late-bound: `OT_*` units re-assign `ScriptCall_*` globals,
    /// so the name is resolved on every call. A hook the game does not define is
    /// skipped (this copy defines 26 of the engine's 27 names), because the
    /// engine treats a missing hook body as "nothing to do"; a defined name that
    /// is not a function is a named error.
    pub fn call_hook(&mut self, name: &str, args: &[JsValue]) -> Result<JsValue> {
        let _dispatching = Dispatching::new(&mut self.dispatch);
        let global = hook_global(name);
        let object = self.ctx.global_object();
        let value = object
            .get(JsString::from(global.as_str()), &mut self.ctx)
            .map_err(|error| anyhow!("srpg: {global}: {error}"))?;
        if value.is_undefined() {
            log::debug!("srpg: {global} is not defined by this game");
            return Ok(JsValue::undefined());
        }
        let function = value
            .as_object()
            .ok_or_else(|| anyhow!("srpg: {global} is not a function"))?;
        function
            .call(&JsValue::undefined(), args, &mut self.ctx)
            .map_err(|error| anyhow!("srpg: {global}: {error}"))
    }

    /// Lend `host` for the following calls, so `root.*` members can answer.
    pub fn host<'a>(&'a mut self, host: &'a mut dyn HostServices) -> HostScope<'a> {
        HostScope {
            js: self,
            host: host as *mut (dyn HostServices + 'a),
            _borrow: PhantomData,
            _thread: PhantomData,
        }
    }
}

/// Host-aware view of a [`Js`]: `root.*` calls answer through [`HostServices`].
///
/// The borrow of the host is exclusive for the scope's lifetime, and the scope
/// is `!Send`, so the lent pointer can only be read by the evaluating thread.
pub struct HostScope<'a> {
    js: &'a mut Js,
    host: *mut (dyn HostServices + 'a),
    _borrow: PhantomData<&'a mut dyn HostServices>,
    _thread: PhantomData<*mut ()>,
}

impl<'a> HostScope<'a> {
    /// See [`Js::load_store`]; the load-time `root.*` calls answer through the host.
    pub fn load_store<R: Read + Seek>(
        &mut self,
        store: &Store,
        reader: &mut R,
    ) -> Result<LoadReport> {
        let _lent = self.lend();
        self.js.load_store(store, reader)
    }

    /// See [`Js::eval_code`].
    pub fn eval_code(&mut self, text: &str) -> Result<JsValue> {
        let _lent = self.lend();
        self.js.eval_code(text)
    }

    /// See [`Js::call_hook`].
    pub fn call_hook(&mut self, name: &str, args: &[JsValue]) -> Result<JsValue> {
        let _lent = self.lend();
        self.js.call_hook(name, args)
    }

    /// Lend the scope's host for the calling method's duration.
    ///
    /// Takes `&self` because the pointer, not the scope, is what the lend needs;
    /// the exclusive borrow lives in [`Js::host`]'s signature.
    fn lend(&self) -> Lent<'a> {
        Lent::from_scope(self.host)
    }
}

/// Counts and name sets of a script store, for the read-only census.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScriptInventory {
    /// `.js` records in the store.
    pub units: usize,
    /// Distinct `root.<name>` strings in the decoded text, comments included.
    pub root_members_literal: usize,
    /// Distinct `root.<name>` accesses outside comments and string literals.
    pub root_members_code: usize,
    /// Members reached outside function bodies: the load-time minimal set.
    pub root_members_load: usize,
    /// Distinct `ScriptCall_*` names the units mention.
    pub hooks_in_store: usize,
}

/// Scan a script store without evaluating it.
pub fn inventory<R: Read + Seek>(store: &Store, reader: &mut R) -> Result<ScriptInventory> {
    let units = decode_units(store, reader)?;
    let mut literal = BTreeSet::new();
    let mut code = BTreeSet::new();
    let mut load = BTreeSet::new();
    let mut hooks = BTreeSet::new();
    for unit in &units {
        literal.extend(literal_root_members(&unit.source));
        let scan = scan_unit(&unit.source);
        code.extend(scan.root_any);
        load.extend(scan.root_load);
        hooks.extend(scan.hooks);
    }
    Ok(ScriptInventory {
        units: units.len(),
        root_members_literal: literal.len(),
        root_members_code: code.len(),
        root_members_load: load.len(),
        hooks_in_store: hooks.len(),
    })
}

/// Distinct `ScriptCall_*` names stored as UTF-16LE literals in a PE image.
///
/// The hook namespace is native, not data: this copy's units define 26 of the
/// 27 names the engine looks up, and `ScriptCall_Save` exists only in `game.exe`.
pub fn engine_hooks(image: &[u8]) -> BTreeSet<String> {
    const MARKER: &[u8] = b"S\x00c\x00r\x00i\x00p\x00t\x00C\x00a\x00l\x00l\x00_\x00";
    let mut names = BTreeSet::new();
    let mut at = 0;
    while let Some(found) = find(image, MARKER, at) {
        let mut end = found;
        while end + 1 < image.len() && image[end + 1] == 0 && is_unit(image[end]) {
            end += 2;
        }
        if let Some(name) = utf16_name(&image[found..end]) {
            names.insert(name);
        }
        at = found + MARKER.len();
    }
    names
}

fn find(haystack: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    if needle.is_empty() || from >= haystack.len() {
        return None;
    }
    haystack[from..]
        .windows(needle.len())
        .position(|window| window == needle)
        .map(|offset| from + offset)
}

fn is_unit(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

fn utf16_name(bytes: &[u8]) -> Option<String> {
    if bytes.is_empty() || bytes.len() % 2 != 0 {
        return None;
    }
    let units: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .collect();
    String::from_utf16(&units).ok()
}

/// Decode the `.js` records of a store, in stored order.
fn decode_units<R: Read + Seek>(store: &Store, reader: &mut R) -> Result<Vec<Unit>> {
    let mut units = Vec::new();
    for record in &store.records {
        if !record.name.to_ascii_lowercase().ends_with(".js") {
            continue;
        }
        let bytes = read_record(reader, record, None)?;
        if bytes.len() % 2 != 0 {
            return Err(anyhow!(
                "srpg: script unit {} is not UTF-16LE ({} bytes)",
                record.name,
                bytes.len()
            ));
        }
        let units16: Vec<u16> = bytes
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        let mut source = String::from_utf16(&units16)
            .with_context(|| format!("srpg: script unit {} is not valid UTF-16LE", record.name))?;
        // Every record carries one terminator unit inside its declared length.
        while source.ends_with('\0') {
            source.pop();
        }
        units.push(Unit {
            name: record.name.clone(),
            source,
        });
    }
    Ok(units)
}

/// What a lexical scan of one unit finds.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Scan {
    /// `root.<name>` accesses outside comments and string literals.
    pub root_any: BTreeSet<String>,
    /// Those of them outside function bodies: the load-time minimal set.
    pub root_load: BTreeSet<String>,
    /// `ScriptCall_*` names the unit mentions.
    pub hooks: BTreeSet<String>,
}

/// Tokens that may precede a regular expression literal.
const REGEX_PREFIX: &[char] = &[
    '(', ',', '=', ':', '[', '!', '&', '|', '?', '{', '}', ';', '+', '-', '*', '%', '<', '>', '~',
    '^',
];

/// Words after which a `/` starts a regular expression, not a division.
const REGEX_WORDS: &[&str] = &[
    "return",
    "typeof",
    "case",
    "in",
    "of",
    "new",
    "delete",
    "void",
    "instanceof",
    "do",
    "else",
];

/// Scan one unit for host reach: member accesses and hook names.
///
/// Comments, string literals and regular expression literals are skipped, so a
/// name that only appears in prose is not reported as reached. `function`
/// bodies are tracked to separate the load-time set from runtime calls.
pub fn scan_unit(source: &str) -> Scan {
    let chars: Vec<char> = source.chars().collect();
    let mut scan = Scan::default();
    let mut bodies: Vec<usize> = Vec::new();
    let mut depth = 0usize;
    let mut pending_function = false;
    let mut previous = '\0';
    let mut previous_word = String::new();
    let mut at = 0;

    while at < chars.len() {
        let current = chars[at];
        if current == '/' && chars.get(at + 1) == Some(&'/') {
            while at < chars.len() && chars[at] != '\n' {
                at += 1;
            }
            continue;
        }
        if current == '/' && chars.get(at + 1) == Some(&'*') {
            at += 2;
            while at < chars.len() && !(chars[at] == '*' && chars.get(at + 1) == Some(&'/')) {
                at += 1;
            }
            at += 2;
            continue;
        }
        if current == '"' || current == '\'' {
            at = skip_quoted(&chars, at, current);
            previous = current;
            previous_word.clear();
            continue;
        }
        if current == '/' && starts_regex(previous, &previous_word) {
            at = skip_regex(&chars, at);
            previous = '/';
            previous_word.clear();
            continue;
        }
        if is_ident_start(current) {
            let start = at;
            at += 1;
            while at < chars.len() && is_ident_continue(chars[at]) {
                at += 1;
            }
            let word: String = chars[start..at].iter().collect();
            if word == "root"
                && previous != '.'
                && let Some((member, next)) = member_access(&chars, at)
            {
                scan.root_any.insert(member.clone());
                if bodies.is_empty() {
                    scan.root_load.insert(member);
                }
                at = next;
            } else if word.starts_with("ScriptCall_") {
                scan.hooks.insert(word.clone());
            }
            if word == "function" {
                pending_function = true;
            }
            previous = word.chars().next_back().unwrap_or(' ');
            previous_word = word;
            continue;
        }
        match current {
            '{' => {
                depth += 1;
                if pending_function {
                    bodies.push(depth);
                    pending_function = false;
                }
            }
            '}' => {
                if bodies.last() == Some(&depth) {
                    bodies.pop();
                }
                depth = depth.saturating_sub(1);
            }
            _ => {}
        }
        if !current.is_whitespace() {
            previous = current;
            previous_word.clear();
        }
        at += 1;
    }
    scan
}

/// Distinct `root.<name>` strings in the decoded text, comments included.
///
/// This is the instrument behind the recorded 101-member figure of one retail
/// copy: it also sees names written in comments. [`scan_unit`] is the executable
/// reading.
pub fn literal_root_members(source: &str) -> BTreeSet<String> {
    let chars: Vec<char> = source.chars().collect();
    let mut names = BTreeSet::new();
    let mut at = 0;
    while at + 4 < chars.len() {
        if chars[at] == 'r'
            && chars[at + 1] == 'o'
            && chars[at + 2] == 'o'
            && chars[at + 3] == 't'
            && chars[at + 4] == '.'
        {
            let mut end = at + 5;
            if chars.get(end).is_some_and(|unit| is_ident_start(*unit)) {
                let start = end;
                end += 1;
                while chars.get(end).is_some_and(|unit| is_ident_continue(*unit)) {
                    end += 1;
                }
                names.insert(chars[start..end].iter().collect());
            }
            at = end.max(at + 5);
            continue;
        }
        at += 1;
    }
    names
}

/// `root` followed by `.` and an identifier: the member and the offset after it.
fn member_access(chars: &[char], from: usize) -> Option<(String, usize)> {
    let mut at = from;
    while chars.get(at).is_some_and(|unit| unit.is_whitespace()) {
        at += 1;
    }
    if chars.get(at) != Some(&'.') {
        return None;
    }
    at += 1;
    while chars.get(at).is_some_and(|unit| unit.is_whitespace()) {
        at += 1;
    }
    if !chars.get(at).is_some_and(|unit| is_ident_start(*unit)) {
        return None;
    }
    let start = at;
    at += 1;
    while chars.get(at).is_some_and(|unit| is_ident_continue(*unit)) {
        at += 1;
    }
    Some((chars[start..at].iter().collect(), at))
}

fn starts_regex(previous: char, previous_word: &str) -> bool {
    previous == '\0' || REGEX_PREFIX.contains(&previous) || REGEX_WORDS.contains(&previous_word)
}

fn skip_quoted(chars: &[char], at: usize, quote: char) -> usize {
    let mut at = at + 1;
    while at < chars.len() {
        if chars[at] == '\\' {
            at += 2;
            continue;
        }
        if chars[at] == quote {
            return at + 1;
        }
        at += 1;
    }
    at
}

fn skip_regex(chars: &[char], at: usize) -> usize {
    let mut at = at + 1;
    let mut class = false;
    while at < chars.len() {
        match chars[at] {
            '\\' => {
                at += 2;
                continue;
            }
            '[' => class = true,
            ']' => class = false,
            '/' if !class => {
                at += 1;
                while chars.get(at).is_some_and(|unit| unit.is_ascii_alphabetic()) {
                    at += 1;
                }
                return at;
            }
            '\n' => return at,
            _ => {}
        }
        at += 1;
    }
    at
}

fn is_ident_start(unit: char) -> bool {
    unit.is_alphabetic() || unit == '_' || unit == '$'
}

fn is_ident_continue(unit: char) -> bool {
    unit.is_alphanumeric() || unit == '_' || unit == '$'
}

/// `ScriptCall_Initialize` for `Initialize`, and a full name unchanged.
fn hook_global(name: &str) -> String {
    if name.starts_with("ScriptCall_") {
        name.to_string()
    } else {
        format!("ScriptCall_{name}")
    }
}

/// A `root` member name is a plain identifier; anything else cannot be one.
fn validate_member(member: &str) -> Result<()> {
    let mut units = member.chars();
    match units.next() {
        Some(first) if is_ident_start(first) => {}
        _ => return Err(anyhow!("srpg: {ROOT}.{member} is not a member name")),
    }
    if units.all(is_ident_continue) {
        Ok(())
    } else {
        Err(anyhow!("srpg: {ROOT}.{member} is not a member name"))
    }
}

/// The `root` proxy's `get` trap: an unknown member fails with its own name.
///
/// A proxy trap receives `this` = the handler and `[target, key, receiver]` as
/// arguments. Properties the target has (registered members, and what it
/// inherits from `Object.prototype`) resolve normally; anything else is a
/// TypeError naming the member, so a typo or an unimplemented member cannot be
/// mistaken for `undefined`.
fn root_get(_handler: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let target = args
        .first()
        .and_then(JsValue::as_object)
        .ok_or_else(|| JsNativeError::typ().with_message("srpg: root target is not an object"))?;
    let key = args.get(1).cloned().unwrap_or_else(JsValue::undefined);
    if let Some(symbol) = key.as_symbol() {
        return target.get(symbol.clone(), ctx);
    }
    let string = key.to_string(ctx)?;
    let name = string.to_std_string_escaped();
    if target.has_property(string.clone(), ctx)? {
        return target.get(string, ctx);
    }
    Err(JsNativeError::typ()
        .with_message(format!(
            "srpg: {ROOT}.{name} is not part of this game's exercised host surface"
        ))
        .into())
}

/// One registered member: route the call to the dispatch with the lent host.
fn call_member(
    _this: &JsValue,
    args: &[JsValue],
    member: &JsValue,
    ctx: &mut Context,
) -> JsResult<JsValue> {
    let name = member.to_string(ctx)?.to_std_string_escaped();
    let Some(mut calling) = Calling::take() else {
        return Err(JsNativeError::error()
            .with_message(format!(
                "srpg: {ROOT}.{name} was called with no host dispatch installed"
            ))
            .into());
    };
    let dispatched = with_lent_host(|host| {
        calling
            .dispatch()
            .call_root_object(host, &name, args, ctx)
            .unwrap_or_else(|| calling.dispatch().call_root(host, &name, args))
    });
    let Some(answer) = dispatched else {
        return Err(JsNativeError::error()
            .with_message(format!(
                "srpg: {ROOT}.{name} needs a lent host; evaluate through Js::host(host)"
            ))
            .into());
    };
    answer.map_err(|error| {
        JsNativeError::error()
            .with_message(format!("srpg: {ROOT}.{name}: {error:#}"))
            .into()
    })
}

/// The object `root.getEventCommandObject()` answers for `command`.
///
/// The native handler (`0x427900`) answers the running command's wrapper from
/// the table at `[0x503234]+0xC`; the wrapper's members are the accessors of the
/// type's `ICommand*` interface (`0x4E012C` for `MessageShow`, whose six
/// accessors read the command object at `+0xC`..`+0x1C`). This builds the same
/// surface natively: every established accessor is a zero-argument method that
/// answers its value, and one whose value source is not established throws with
/// its own name and reason instead of answering a guess. A class whose wrapper
/// interface was not read has no established object at all, so the caller gets a
/// named error rather than an empty wrapper.
pub fn event_command_object(command: &CommandObject, ctx: &mut Context) -> Result<JsValue> {
    if command.accessors().is_empty() {
        bail!(
            "srpgstudio: the wrapper of command type {} ({}) is not established: the table at \
             [0x503234]+0xC has an entry per type, but only the MessageShow wrapper (0x4E012C) \
             was read",
            command.type_id,
            command.class.class
        );
    }
    let object = JsObject::with_object_proto(ctx.intrinsics());
    for accessor in command.accessors() {
        let method = match command.answer(accessor) {
            AccessorAnswer::Number(number) => answering(accessor, f64::from(number).into(), ctx),
            AccessorAnswer::Boolean(flag) => answering(accessor, flag.into(), ctx),
            AccessorAnswer::Text(text) => answering(accessor, JsString::from(text).into(), ctx),
            AccessorAnswer::Null => answering(accessor, JsValue::null(), ctx),
            AccessorAnswer::Refused(reason) => refusing(accessor, reason, ctx),
        };
        object
            .set(JsString::from(*accessor), method, false, ctx)
            .map_err(|error| anyhow!("srpgstudio: event command object .{accessor}: {error}"))?;
    }
    Ok(object.into())
}

/// One command-object method that answers `value`.
fn answering(name: &'static str, value: JsValue, ctx: &mut Context) -> JsValue {
    FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_copy_closure_with_captures(
            |_this, _args, value, _ctx| Ok(value.clone()),
            value,
        ),
    )
    .name(JsString::from(name))
    .length(0)
    .build()
    .into()
}

/// One command-object method that throws `reason` together with its name.
fn refusing(name: &'static str, reason: &'static str, ctx: &mut Context) -> JsValue {
    let message = JsValue::from(JsString::from(format!(
        "srpgstudio: event command object .{name}: {reason}"
    )));
    FunctionObjectBuilder::new(
        ctx.realm(),
        NativeFunction::from_copy_closure_with_captures(
            |_this, _args, message, ctx| {
                let text = message.to_string(ctx)?.to_std_string_escaped();
                Err(JsNativeError::error().with_message(text).into())
            },
            message,
        ),
    )
    .name(JsString::from(name))
    .length(0)
    .build()
    .into()
}

/// The engine's script prelude, as this host provides it.
///
/// The four `sys_*` helpers keep the contracts the embedded prelude of
/// `game.exe` implements (evaluate text; fill string leaves of a parameter
/// object from a value array). `defineObject` is the ES3 prototypal derive the
/// store itself installs in `base\base-top.js`; providing it up front keeps an
/// evaluation that runs before that unit (event code) equivalent.
const PRELUDE: &str = r#"
function sys_getObjectFromString(text) {
    return (new Function("return " + text))();
}

function sys_isCondition(text) {
    return eval(text);
}

function sys_executeCode(text) {
    return eval(text);
}

function sys_inputArray(target, values) {
    if (typeof values.index === 'undefined') {
        values.index = 0;
    }
    for (var key in target) {
        if (typeof target[key] === 'string') {
            target[key] = values[values.index];
            values.index++;
        } else if (typeof target[key] === 'object') {
            sys_inputArray(target[key], values);
        }
    }
}

function defineObject(base) {
    // `F.prototype = base; new F()` gives `Object.prototype` when `base` is not
    // an object or function, so a missing base still derives a normal object.
    var usable = typeof base === 'object' && base !== null || typeof base === 'function';
    var derived = Object.create(usable ? base : Object.prototype);
    for (var i = 1; i < arguments.length; i++) {
        for (var key in arguments[i]) {
            derived[key] = arguments[i][key];
        }
    }
    return derived;
}
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scan_separates_load_time_reach_from_function_bodies() {
        let scan = scan_unit(
            "var w = root.getGameAreaWidth();\n\
             // root.inComment();\n\
             var s = \"root.inString\";\n\
             function later() { return root.getMouseX(); }\n",
        );
        assert_eq!(
            scan.root_load,
            BTreeSet::from(["getGameAreaWidth".to_string()])
        );
        assert_eq!(
            scan.root_any,
            BTreeSet::from(["getGameAreaWidth".to_string(), "getMouseX".to_string()])
        );
    }

    #[test]
    fn literal_scan_also_sees_names_in_comments() {
        let names = literal_root_members("// root.resetConsole();\nvar a = root.getMouseX();");
        assert_eq!(
            names,
            BTreeSet::from(["getMouseX".to_string(), "resetConsole".to_string()])
        );
    }
}
