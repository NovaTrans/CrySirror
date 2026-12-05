//! `CLua` bindings on the shared Lua 5.1 VM, the tag dispatch point and the
//! static usage census.
//!
//! The two name tables are the executable's contiguous ones
//! (`docs/native-api/artemis.md`): 44 `CLua` methods at `0x3E0308-0x3E05D1` and
//! 146 script tags at `0x3D7058-0x3D76B3`. Both are lower bounds of an
//! open-ended surface — luabind fills its class registry at run time and
//! `macroadd`/`macrodel` add tags — so the set this module registers is
//!
//!   registered = corpus usage surface ∪ 44 static methods ∪ 5 off-table names
//!
//! and the two sides of that set answer differently, as luabind does:
//!
//! - inside the set, `e:<name>` is a real host function. Each name's contract
//!   lives in [`crate::host_map`]: `Handled` rows dispatch to the
//!   implementation below, `Unsupported` and `Open` rows fail visibly with the
//!   method name and the recorded reason, and a registered name without a row
//!   fails rather than returning an invented value.
//! - outside the set, the index returns `nil` and counts the probe in
//!   [`Bindings::diagnostics`], which is what an unregistered luabind method
//!   answers. A framework guard such as `if e.foo then` therefore keeps
//!   working without this crate claiming the method exists.
//!
//! This is the crate's one `CLua` host: [`crate::vm::Machine`] drives the tag
//! stream and the tag queue, and both reach the game's Lua through this
//! binding layer. `tags.*` handlers are not rewritten here. They are Lua
//! functions of the game's own framework (`system/extend/*.lua`) and run on
//! the shared VM unchanged; this module only routes a tag to `tags[name]`, to
//! the native catalogue, or to a visible failure. Six names exist on both
//! sides ([`DUAL_TAGS`]); a stream tag runs the framework's `tags.<name>`
//! filter first and the native handler only when the filter returns `0`
//! (see [`crate::host_map::DUAL_PRECEDENCE`]).
//!
//! Implemented methods carry the semantic their call sites establish:
//! `include` loads the named pack entry as a Lua 5.1 chunk (the framework
//! passes `system/….lua` paths, bare stems resolve under `system/`, and the
//! native body has no extension test — `system/csv_windows.tbl` is source),
//! `now` is the host millisecond clock the machine samples once per step
//! (`system/extra/bgm.lua` adds `time * 1000`, `system/adv/vsync.lua`
//! compares a 200 ms window), `isFileExists` asks the mounted pack, `tag` /
//! `enqueueTag` queue a native tag for the machine's queue, `setTagFilter`
//! keeps the handler table the framework then fills (`system/adv/var.lua:31`),
//! and the input methods read the [`InputFrame`] of the running step.

use crate::host_map;
use crate::pfs::Pack;
use crate::script;
use anyhow::{bail, ensure, Context, Result};
use crysirror_core::service::{buttons, InputFrame};
use crysirror_lua::value::TableRef;
use crysirror_lua::{Host, Lua, Value};
use crysirror_resource::Archive;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;

/// Names present both in the native catalogue and as `tags.*` Lua functions.
///
/// Each of the six has a native handler entry in the engine's constructor table
/// and a `tags.<name>` function in the shipped framework, so the two tables are
/// independent and both live. The stream order is decided by the framework's
/// own executor: `scriptMainloop` rewrites a command whose name has a handler
/// into `calllua tags.<name>` (`system/adv/mainloop.lua:186-191`), and the
/// handler returns `1` to consume the command or `0` to let the native handler
/// run (`system/adv/system.lua:248-304`). [`crate::host_map::DUAL_PRECEDENCE`]
/// carries the per-name evidence.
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
    /// Native catalogue only: a Rust handler, contract decided in `host_map`.
    Native,
    /// A `tags.<name>` function of the game's Lua framework.
    Lua,
    /// Both sides define it. A stream tag runs the Lua handler as a filter
    /// first and falls through to the native entry on a `0` return; a queued
    /// tag dispatches natively (see [`DUAL_TAGS`]).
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
    /// The tag handler table installed by `e:setTagFilter`.
    ///
    /// The native method requires a table (`LUA_TTABLE`) and keeps it on the
    /// `CLua` object (member `+0x24`); the dispatcher asks that object for
    /// `tags.<name>` rather than reaching for a global. `system/adv/var.lua`
    /// installs an empty table before any handler is defined and the framework
    /// fills it afterwards, so the reference — not a snapshot — is the state.
    tag_filter: Option<TableRef>,
    /// Stage extent, for `e:var("game.width"/"game.height")`.
    canvas: [u32; 2],
    /// Input of the running step.
    input: InputFrame,
    /// Host clock sampled once per step, the framework's millisecond clock.
    now: u64,
    /// Frames advanced by the machine.
    frame: u64,
    multi_touch: bool,
    flick_sensitivity: u32,
    touch_hold: bool,
    global_capture: bool,
    /// The native variable table the `var` tag writes and `e:var` reads.
    ///
    /// The framework stores strings under dotted names (`game.os`,
    /// `init.save_system`, `t.time`) and `e:var(name)` answers with the stored
    /// value; an unset name answers `"0"`, which is what `fload_pluto` relies
    /// on (`system/adv/fileio.lua:262-267` reads the pluto payload only when
    /// `p ~= "0"`) and what `system/extend/image_sys.lua:31` seeds
    /// (`s.clickskip = "0"`). That default is an inference from the framework's
    /// own guards, recorded in `SATD.md`.
    variables: BTreeMap<String, String>,
}

impl Bindings {
    /// The `e` userdata handle. Any value works; it only has to be recognisable
    /// as this adapter's object in `Host::index`.
    pub const OBJECT: u32 = 0x4152_5445;

    /// Registers the usage surface of `source` united with the static names.
    ///
    /// The surface comes from [`Census`], i.e. from the scripts this pack
    /// actually ships, because the full native registry is not statically
    /// closable.
    pub fn new(source: Arc<dyn ScriptSource>) -> Result<Self> {
        let census = Census::run(source.as_ref())?;
        Ok(Self::with_surface(source, census.clua_used))
    }

    /// Registers `used` united with the static `CLua` names, without a census.
    pub fn with_surface(
        source: Arc<dyn ScriptSource>,
        used: impl IntoIterator<Item = String>,
    ) -> Self {
        let mut known: BTreeSet<String> = used.into_iter().collect();
        for entry in host_map::CLUA_METHODS.iter().chain(host_map::OFF_TABLE_METHODS) {
            known.insert(entry.name.to_string());
        }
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
            tag_filter: None,
            canvas: [0, 0],
            input: InputFrame::default(),
            now: 0,
            frame: 0,
            multi_touch: false,
            flick_sensitivity: 50,
            touch_hold: false,
            global_capture: false,
            variables: BTreeMap::new(),
        }
    }

    /// Sets the stage extent read by `e:var("game.width"/"game.height")`.
    pub fn set_canvas(&mut self, canvas: [u32; 2]) {
        self.canvas = canvas;
    }

    /// Samples the running step: input, host clock and frame counter.
    pub fn advance(&mut self, input: InputFrame, now: u64, frame: u64) {
        self.input = input;
        self.now = now;
        self.frame = frame;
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

    /// Installs the tag handler table, the state `e:setTagFilter` keeps.
    pub fn install_tag_filter(&mut self, table: TableRef) {
        self.tag_filter = Some(table);
    }

    /// The installed tag handler table, if the pack installed one.
    pub fn tag_filter(&self) -> Option<TableRef> {
        self.tag_filter
    }

    /// Stores one native variable the way the `var` tag does.
    pub fn set_variable(&mut self, name: &str, value: &str) {
        self.variables.insert(name.to_string(), value.to_string());
    }

    /// Reads one native variable; an unset name answers `"0"`.
    pub fn variable(&self, name: &str) -> String {
        self.variables
            .get(name)
            .cloned()
            .unwrap_or_else(|| "0".to_string())
    }

    /// Resolves a tag name to its handler side.
    ///
    /// A [`DUAL_TAGS`] name is dual even when the Lua state of a synthetic
    /// fixture has not loaded the framework: in the shipped game both tables
    /// own it. Which side runs is decided by the machine
    /// ([`crate::host_map::DUAL_PRECEDENCE`]).
    pub fn route(&self, lua: &Lua, name: &str) -> Route {
        let native = host_map::native_tag(name).is_some();
        let lua_side = match self.tag_filter {
            Some(table) => !matches!(
                lua.get_field(table, name).unwrap_or(Value::Nil),
                Value::Nil
            ),
            None => false,
        };
        match (native, lua_side) {
            _ if DUAL_TAGS.contains(&name) => Route::Dual,
            (true, true) => Route::Dual,
            (true, false) => Route::Native,
            (false, true) => Route::Lua,
            (false, false) => Route::Unknown,
        }
    }

    /// The `tags.<name>` function, if the framework defined one in the
    /// installed handler table.
    pub fn lua_tag(&self, lua: &Lua, name: &str) -> Option<Value> {
        let table = self.tag_filter?;
        match lua.get_field(table, name).unwrap_or(Value::Nil) {
            Value::Nil => None,
            other => Some(other),
        }
    }

    /// Resolves an `include`/`require` name against the pack.
    ///
    /// The framework lists bare stems (`adv/var`), requires modules under their
    /// dotted name (`adv.var`), and the boot script names files with their
    /// extension, so the candidates are tried in that order: the name as
    /// written, then with `.lua`, then the dotted form as a path, then under
    /// the `system/` root the framework lives in.
    fn resolve(&self, name: &str) -> Option<(String, Vec<u8>)> {
        let mut candidates = vec![name.to_string()];
        if !name.contains('.') {
            candidates.push(format!("{name}.lua"));
        } else if !name.contains('/') && !name.ends_with(".lua") {
            candidates.push(format!("{}.lua", name.replace('.', "/")));
        }
        if !name.starts_with("system/") {
            candidates.push(format!("system/{name}"));
            if !name.contains('.') {
                candidates.push(format!("system/{name}.lua"));
            }
        }
        candidates.dedup();
        for candidate in candidates {
            if let Ok(bytes) = self.source.read_script(&candidate) {
                return Some((candidate, bytes));
            }
        }
        None
    }

    /// Drops the `e` receiver a colon call passes as the first argument.
    fn args<'a>(args: &'a [Value]) -> &'a [Value] {
        match args.first() {
            Some(Value::UserData(id)) if *id == Self::OBJECT => &args[1..],
            _ => args,
        }
    }

    fn flag(args: &[Value], name: &str) -> Result<bool> {
        match args.first() {
            Some(Value::Bool(value)) => Ok(*value),
            Some(Value::Int(value)) => Ok(*value != 0),
            Some(Value::Nil) | None => Ok(false),
            Some(other) => bail!("`e:{name}` expects a boolean, got a {}", other.type_name()),
        }
    }

    fn number_arg(args: &[Value], name: &str) -> Result<i64> {
        match args.first() {
            Some(value) => value
                .as_i64()
                .with_context(|| format!("`e:{name}` expects a number")),
            None => bail!("`e:{name}` expects a number"),
        }
    }

    fn include(&mut self, lua: &mut Lua, args: &[Value]) -> Result<()> {
        let path = match args.first() {
            Some(value) => path_arg(value, "include")?,
            None => bail!("CLua `include` needs the script path as its first argument"),
        };
        let (resolved, bytes) = self
            .resolve(&path)
            .with_context(|| format!("CLua include `{path}`: the pack holds no such Lua source"))?;
        // `CLua::include` (RVA 0x1be150) checks that its argument is a string,
        // reads the pack entry and hands the bytes to the Lua loader; it never
        // dispatches on the extension, which is why the framework includes
        // `system/csv_windows.tbl` as Lua source.
        let script = script::Script::Lua {
            name: resolved.clone(),
            source: bytes,
        };
        let chunk = script.compile_on(lua)?;
        lua.call(&chunk, Vec::new(), self)
            .with_context(|| format!("CLua include `{resolved}`: chunk"))?;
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
        attrs.sort();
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
        // `pluto` is not a `CLua` method: the engine registers it as its own
        // module from the static table at VA 0x89411c. Its two entries keep
        // their own ids above the method space (see `crate::pluto`), so the
        // registered `CLua` surface is unchanged.
        if id == crate::pluto::HOST_PERSIST {
            return crate::pluto::persist(lua, &args);
        }
        if id == crate::pluto::HOST_UNPERSIST {
            return crate::pluto::unpersist(lua, &args);
        }
        let name = match self.names.get(id as usize) {
            Some(name) => name.clone(),
            None => bail!("CLua host function {id} is not registered"),
        };
        // `e:include(x)` is `e.include(e, x)`: a bound method receives the
        // object as `self`, exactly as luabind passes it.
        let args = Self::args(&args);
        // The contract table decides before the dispatcher: an entry that is
        // not Handled fails by name with the reason host_map records, and a
        // Handled name the dispatcher does not implement is a table/dispatcher
        // disagreement, never a silent success.
        let row = host_map::method(&name);
        if let Some(entry) = row {
            match entry.route.state() {
                host_map::State::Handled => {}
                host_map::State::Unsupported => bail!(
                    "e:{name} is unsupported: {}",
                    entry.route.reason().unwrap_or("no reason recorded")
                ),
                host_map::State::Open => bail!(
                    "e:{name} is Open: {}",
                    entry.route.reason().unwrap_or("no reason recorded")
                ),
            }
        }
        match name.as_str() {
            "include" => {
                self.include(lua, args)?;
                Ok(Vec::new())
            }
            "now" => Ok(vec![Value::Int(i64::try_from(self.now).unwrap_or(i64::MAX))]),
            "getFrameNumber" => Ok(vec![Value::Int(
                i64::try_from(self.frame).unwrap_or(i64::MAX),
            )]),
            "isFileExists" => {
                let path = match args.first() {
                    Some(value) => path_arg(value, "isFileExists")?,
                    None => bail!("CLua `isFileExists` needs a path"),
                };
                Ok(vec![Value::Bool(self.resolve(&path).is_some())])
            }
            "var" => {
                let Some(Value::Str(bytes)) = args.first() else {
                    bail!("`e:var` expects a name");
                };
                let name =
                    std::str::from_utf8(bytes).context("`e:var` name is not UTF-8")?;
                // The `var` tag owns the table. The three keys the framework
                // reads before any `var` runs keep their established answers
                // as the fallback; every other unset name answers `"0"`, the
                // native table's default (`system/adv/fileio.lua:262-267`).
                let answer = match name {
                    _ if self.variables.contains_key(name) => self.variable(name),
                    "game.os" => "windows".to_string(),
                    "game.width" => self.canvas[0].to_string(),
                    "game.height" => self.canvas[1].to_string(),
                    _ => "0".to_string(),
                };
                Ok(vec![Value::str(&answer)])
            }
            "tag" | "enqueueTag" => {
                self.enqueue(lua, &name, args)?;
                Ok(Vec::new())
            }
            "setTagFilter" => {
                ensure!(
                    args.len() == 1,
                    "CLua `setTagFilter` takes one argument, got {}",
                    args.len()
                );
                let Some(Value::Table(table)) = args.first() else {
                    bail!(
                        "CLua `setTagFilter` needs a table: the native method rejects any other \
                         argument type"
                    );
                };
                self.install_tag_filter(*table);
                Ok(Vec::new())
            }
            "isPush" => Ok(vec![Value::Bool(self.input.buttons_pressed != 0)]),
            "isDecide" => {
                const DECIDE: u64 = buttons::ENTER | buttons::SPACE | buttons::MOUSE_LEFT;
                Ok(vec![Value::Bool(self.input.buttons_pressed & DECIDE != 0)])
            }
            "getMousePoint" => Ok(vec![
                Value::Int(i64::from(self.input.pointer_x)),
                Value::Int(i64::from(self.input.pointer_y)),
            ]),
            "getTouchPoint" => Ok(vec![
                Value::Int(i64::from(self.input.pointer_x)),
                Value::Int(i64::from(self.input.pointer_y)),
            ]),
            "getTouchCount" => {
                let down = self.input.buttons_down & buttons::MOUSE_LEFT != 0;
                Ok(vec![Value::Int(i64::from(down))])
            }
            "setUseMultiTouch" => {
                self.multi_touch = Self::flag(args, &name)?;
                Ok(Vec::new())
            }
            "setUseTouchHold" => {
                self.touch_hold = Self::flag(args, &name)?;
                Ok(Vec::new())
            }
            "setUseGlobalCapture" => {
                self.global_capture = Self::flag(args, &name)?;
                Ok(Vec::new())
            }
            "setFlickSensitivity" => {
                let value = Self::number_arg(args, &name)?;
                ensure!(
                    (0..=1000).contains(&value),
                    "`e:setFlickSensitivity({value})` is outside 0..=1000"
                );
                self.flick_sensitivity = value as u32;
                Ok(Vec::new())
            }
            other => match row {
                Some(_) => bail!(
                    "e:{other} is marked handled in the contract table but has no host \
                     implementation; the contract and the dispatcher disagree"
                ),
                None => bail!(
                    "CLua method `{other}` is registered but has no implementation in this \
                     adapter and no contract row (docs/native-api/artemis.md), so the call fails \
                     instead of returning an invented value"
                ),
            },
        }
    }

    fn require(&mut self, lua: &mut Lua, name: &str) -> Result<Option<Value>> {
        let Some((resolved, bytes)) = self.resolve(name) else {
            return Ok(None);
        };
        let script = script::parse(&resolved, &bytes)?;
        Ok(Some(script.compile_on(lua)?))
    }

    fn print(&mut self, text: &[u8]) {
        log::debug!(
            target: "crysirror_artemis",
            "script print: {}",
            String::from_utf8_lossy(text)
        );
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
                                if let script::ItemKind::Tag { name, .. } = &item.kind {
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
            .filter(|name| host_map::static_method(name).is_none())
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
            .filter(|name| host_map::native_tag(name).is_some())
            .collect()
    }

    /// Exercised tag names that are Lua-side only.
    pub fn lua_tags_used(&self) -> Vec<&str> {
        self.tag_names()
            .into_iter()
            .filter(|name| host_map::native_tag(name).is_none())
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
