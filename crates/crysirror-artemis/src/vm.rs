//! The Artemis native VM: the `.iet`/`.asb` tag stream, the tag queue and the
//! Lua 5.1 framework, executed through shared `crysirror-lua`.
//!
//! Two layers run under one dispatcher, as the native engine does:
//!
//! * the native tag stream: labels, `[calllua]`, `[jump]`/`[call]`/`[return]`,
//!   `[stop]` and the capability tags; `[lua]` blocks and `[calllua]` run the
//!   game's own Lua 5.1 source unchanged on the shared VM;
//! * the tag queue: `e:tag`/`e:enqueueTag` push command tables from Lua, and
//!   every queued tag is dispatched exactly like a stream tag.
//!
//! `[wt]` is the frame boundary. The queue drains first, then the step yields
//! `WaitUntil(now)`. A tag that needs the player (`wait`) yields
//! `WaitForInput`. Dispatched native names carry the contract in
//! [`crate::host_map`]: an entry that is `Open` or deliberately `Unsupported`
//! fails visibly with its source file, label and item index, and a name that is
//! neither native, nor a macro, nor a `tags.<name>` function fails the same way.

use crate::host_map::{self, Entry, Route, State};
use crate::pfs::Pack;
use crate::script::{self, Item, ItemKind, Script};
use anyhow::{bail, ensure, Context, Result};
use crysirror_core::service::{
    buttons, AudioParameters, AudioPreparePhase, AudioRequest, EncodedAudio, FontJob,
    FontLoadSource, FontLoadSpec, HostServices, InputFrame,
};
use crysirror_core::state::{ClientId, Color, Command, Rect, Sprite, Visual, VisualNode};
use crysirror_core::vm::VmYield;
use crysirror_lua::value::Key;
use crysirror_lua::{Dialect, Host, Lua, Value};
use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;

/// Music channel.
pub const BGM_CHANNEL: u32 = 0;
/// Sound-effect channel.
pub const SFX_CHANNEL: u32 = 1;
/// Voice channel.
pub const VOICE_CHANNEL: u32 = 2;
/// Handle of the `e` userdata, the luabind event object.
const E_OBJECT: u32 = 1;

/// Boot configuration read from the pack's `system.ini`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Boot {
    /// `BOOT` start-up script, pack-relative.
    pub script: String,
    /// `WIDTH`/`HEIGHT` stage extent.
    pub canvas: [u32; 2],
    /// `SAVEPATH` write scope.
    pub save_path: String,
}

impl Boot {
    /// Reads `system.ini` from the mounted pack.
    pub fn read(pack: &Pack) -> Result<Self> {
        let bytes = pack
            .open("system.ini")
            .context("pack has no `system.ini` start-up contract")?;
        let text = std::str::from_utf8(&bytes).context("system.ini is not UTF-8")?;
        let mut width = None;
        let mut height = None;
        let mut boot = None;
        let mut save_path = None;
        let mut section = String::new();
        for line in text.split('\n') {
            let line = line.strip_suffix('\r').unwrap_or(line).trim();
            if line.is_empty() || line.starts_with(';') || line.starts_with("//") {
                continue;
            }
            if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
                section = name.trim().to_ascii_uppercase();
                continue;
            }
            // The `[ANDROID]` override section keeps its own stage and boot key;
            // this build is the desktop profile, so only the base section counts.
            if section == "ANDROID" {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                bail!("system.ini: line `{line}` is not `KEY = VALUE`");
            };
            let value = value.trim().trim_matches('"').to_string();
            match key.trim().to_ascii_uppercase().as_str() {
                "WIDTH" => width = Some(number(&value, "WIDTH")?),
                "HEIGHT" => height = Some(number(&value, "HEIGHT")?),
                "BOOT" => boot = Some(value),
                "SAVEPATH" => save_path = Some(value),
                _ => {}
            }
        }
        // The start-up contract is required in full: a missing stage or write
        // scope would otherwise be replaced by a value this adapter invented.
        let script = boot.context("system.ini has no `BOOT` entry")?;
        let width = width.context("system.ini has no `WIDTH` entry")?;
        let height = height.context("system.ini has no `HEIGHT` entry")?;
        let save_path = save_path.context("system.ini has no `SAVEPATH` entry")?;
        Ok(Self {
            script,
            canvas: [width, height],
            save_path,
        })
    }
}

fn number(value: &str, key: &str) -> Result<u32> {
    value
        .parse()
        .with_context(|| format!("system.ini: `{key}` is not a number: `{value}`"))
}

/// One running tag-stream frame: the items, the label map and the cursor.
#[derive(Clone, Debug)]
struct Frame {
    items: Arc<Vec<Item>>,
    labels: BTreeMap<String, usize>,
    at: usize,
    source: String,
}

/// Source location of one script item, without its payload.
#[derive(Clone, Debug)]
struct Located {
    source: String,
    line: Option<u32>,
}

/// A tag on its way to the dispatcher, with its origin.
#[derive(Clone, Debug)]
struct Tag {
    name: String,
    attrs: Vec<(String, Option<String>)>,
    source: String,
    line: Option<u32>,
    index: usize,
    label: String,
}

impl Tag {
    fn located(&self) -> String {
        match self.line {
            Some(line) => format!("{}:{line}", self.source),
            None => self.source.clone(),
        }
    }

    fn origin(&self) -> String {
        format!(
            "{} (label `{}`, item {})",
            self.located(),
            self.label,
            self.index
        )
    }

    fn attr(&self, key: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(name, _)| name == key)
            .and_then(|(_, value)| value.as_deref())
    }

    fn int(&self, key: &str) -> Result<Option<i64>> {
        let Some(raw) = self.attr(key) else {
            return Ok(None);
        };
        let value = raw
            .parse::<i64>()
            .with_context(|| format!("{}: tag `{}`: `{key}` is not an integer: `{raw}`", self.origin(), self.name))?;
        Ok(Some(value))
    }

    fn required_int(&self, key: &str) -> Result<i64> {
        self.int(key)?
            .with_context(|| format!("{}: tag `{}` requires `{key}`", self.origin(), self.name))
    }

    fn required_attr(&self, key: &str) -> Result<&str> {
        self.attr(key)
            .with_context(|| format!("{}: tag `{}` requires `{key}`", self.origin(), self.name))
    }

    /// Rejects every attribute outside the accepted vocabulary.
    ///
    /// A handled tag may not silently ignore a native field: an attribute this
    /// leaf has not established fails visibly instead of being dropped.
    fn only(&self, allowed: &[&str]) -> Result<()> {
        for (name, value) in &self.attrs {
            if !allowed.contains(&name.as_str()) {
                let written = match value {
                    Some(value) => format!("{name}=\"{value}\""),
                    None => format!("`{name}`"),
                };
                bail!(
                    "{}: tag `{}`: attribute {written} is outside the accepted vocabulary {allowed:?}",
                    self.origin(),
                    self.name
                );
            }
        }
        Ok(())
    }
}

/// One retained layer.
#[derive(Clone, Copy, Debug)]
struct Layer {
    z: i32,
}

/// Worker preparation stage of one audio request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    Resource,
    Voice,
}

#[derive(Clone, Debug)]
struct PendingAudio {
    channel: u32,
    ticket: u64,
    stage: Stage,
    parameters: AudioParameters,
}

/// The Lua-side host: `e:<method>` dispatch, `require` and `print`.
///
/// Lua host calls never reach the device services directly; they read adapter
/// state or enqueue tags, and every capability effect happens in `step`, where
/// the caller's `HostServices` is borrowed.
pub struct Engine {
    pack: Arc<Pack>,
    client: ClientId,
    canvas: [u32; 2],
    /// Host clock sampled once per step.
    now: u64,
    frame: u64,
    input: InputFrame,
    queue: VecDeque<Tag>,
    /// Site of the item currently executing, for tags created from Lua.
    site: String,
    /// Names indexed by host-function id, in a stable order.
    methods: Vec<&'static Entry>,
    /// `e:<name>` lookups outside the known set, counted for diagnostics.
    unlisted: BTreeMap<String, u32>,
    multi_touch: bool,
    flick_sensitivity: u32,
    touch_hold: bool,
    global_capture: bool,
}

impl Engine {
    fn method_id(&self, name: &str) -> Option<u32> {
        self.methods
            .iter()
            .position(|entry| entry.name == name)
            .map(|index| index as u32 + 1)
    }

    /// Resolves an `include`/`require` name against the pack.
    ///
    /// The framework lists bare stems (`adv/var`) and the boot script names
    /// files with their extension, so both forms are tried, then the `system/`
    /// root the framework lives under.
    fn resolve(&self, name: &str) -> Option<(String, Vec<u8>)> {
        let mut candidates = vec![name.to_string()];
        if !name.contains('.') {
            candidates.push(format!("{name}.lua"));
        }
        if !name.starts_with("system/") {
            candidates.push(format!("system/{name}"));
            if !name.contains('.') {
                candidates.push(format!("system/{name}.lua"));
            }
        }
        for candidate in candidates {
            if let Ok(bytes) = self.pack.open(&candidate) {
                return Some((candidate, bytes));
            }
        }
        None
    }

    /// Drops the `e` receiver a colon call passes as the first argument.
    fn args<'a>(args: &'a [Value]) -> &'a [Value] {
        match args.first() {
            Some(Value::UserData(id)) if *id == E_OBJECT => &args[1..],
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

    /// Builds a queue tag from a Lua command table.
    ///
    /// `.ast` commands are one-element tables whose first string is the tag
    /// name plus named attributes, which is exactly the stream shape.
    fn tag_from_table(&mut self, lua: &Lua, table: crysirror_lua::TableRef, name: &str) -> Result<Tag> {
        let value = lua.table(table)?;
        let Value::Str(bytes) = value.get_int(1) else {
            bail!("`e:{name}`: the command table has no string tag name at index 1");
        };
        let tag_name = String::from_utf8(bytes.to_vec()).context("`e:tag` name is not UTF-8")?;
        let mut attrs = Vec::new();
        for (key, value) in value.values() {
            if let Value::Int(_) = key {
                continue;
            }
            let Some(key) = key.as_bytes().and_then(|b| std::str::from_utf8(b).ok()) else {
                continue;
            };
            let written = match value {
                Value::Str(bytes) => Some(String::from_utf8_lossy(bytes).into_owned()),
                // A Lua number is a double; integral values are written without
                // a fractional part so an integer attribute keeps its form.
                Value::Num(number) if number.fract() == 0. => Some(format!("{}", *number as i64)),
                Value::Int(_) | Value::Num(_) | Value::Bool(_) => {
                    Some(String::from_utf8_lossy(&value.display()).into_owned())
                }
                _ => None,
            };
            attrs.push((key.to_string(), written));
        }
        attrs.sort();
        Ok(Tag {
            name: tag_name,
            attrs,
            source: self.site.clone(),
            line: None,
            index: self.queue.len(),
            label: self.site.clone(),
        })
    }
}

impl Host for Engine {
    fn call(&mut self, lua: &mut Lua, id: u32, args: Vec<Value>) -> Result<Vec<Value>> {
        let index = usize::try_from(id).context("host function id")?;
        let entry = self
            .methods
            .get(index.saturating_sub(1))
            .copied()
            .with_context(|| format!("host function id {id} is not an `e:` method"))?;
        match entry.route.state() {
            State::Handled => {}
            State::Unsupported => bail!(
                "e:{} is unsupported: {}",
                entry.name,
                entry.route.reason().unwrap_or("no reason recorded")
            ),
            State::Open => bail!(
                "e:{} is Open: {}",
                entry.name,
                entry.route.reason().unwrap_or("no reason recorded")
            ),
        }
        match entry.name {
            "include" => {
                let Some(Value::Str(bytes)) = Engine::args(&args).first() else {
                    bail!("`e:include` expects a path");
                };
                let name = std::str::from_utf8(bytes).context("`e:include` path is not UTF-8")?;
                let (resolved, source) = self.resolve(name).with_context(|| {
                    format!("`e:include(\"{name}\")`: the pack holds no such Lua source")
                })?;
                let chunk = lua.compile(&source, &resolved).with_context(|| {
                    format!("`e:include(\"{resolved}\")`: shared Lua rejected the source")
                })?;
                lua.call(&chunk, Vec::new(), self)
                    .with_context(|| format!("`e:include(\"{resolved}\")` failed"))?;
                Ok(Vec::new())
            }
            "now" => Ok(vec![Value::Int(
                i64::try_from(self.now).unwrap_or(i64::MAX),
            )]),
            "getFrameNumber" => Ok(vec![Value::Int(
                i64::try_from(self.frame).unwrap_or(i64::MAX),
            )]),
            "isFileExists" => {
                let Some(Value::Str(bytes)) = Engine::args(&args).first() else {
                    bail!("`e:isFileExists` expects a path");
                };
                let name = std::str::from_utf8(bytes).context("`e:isFileExists` path is not UTF-8")?;
                Ok(vec![Value::Bool(self.resolve(name).is_some())])
            }
            "var" => {
                let Some(Value::Str(bytes)) = Engine::args(&args).first() else {
                    bail!("`e:var` expects a name");
                };
                let name = std::str::from_utf8(bytes).context("`e:var` name is not UTF-8")?;
                // Only the keys the framework reads are established; anything
                // else fails instead of inventing a native value.
                match name {
                    "game.os" => Ok(vec![Value::str("windows")]),
                    "game.width" => Ok(vec![Value::Int(i64::from(self.canvas[0]))]),
                    "game.height" => Ok(vec![Value::Int(i64::from(self.canvas[1]))]),
                    other => bail!(
                        "`e:var(\"{other}\")` is not an established native variable \
                         (known: game.os, game.width, game.height)"
                    ),
                }
            }
            "tag" | "enqueueTag" => {
                let Some(Value::Table(table)) = Engine::args(&args).first() else {
                    bail!("`e:{0}` expects a command table", entry.name);
                };
                let table = *table;
                let tag = self.tag_from_table(lua, table, entry.name)?;
                self.queue.push_back(tag);
                Ok(vec![Value::Bool(true)])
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
                self.multi_touch = Engine::flag(Engine::args(&args), entry.name)?;
                Ok(Vec::new())
            }
            "setUseTouchHold" => {
                self.touch_hold = Engine::flag(Engine::args(&args), entry.name)?;
                Ok(Vec::new())
            }
            "setUseGlobalCapture" => {
                self.global_capture = Engine::flag(Engine::args(&args), entry.name)?;
                Ok(Vec::new())
            }
            "setFlickSensitivity" => {
                let value = Engine::number_arg(Engine::args(&args), entry.name)?;
                ensure!(
                    (0..=1000).contains(&value),
                    "`e:setFlickSensitivity({value})` is outside 0..=1000"
                );
                self.flick_sensitivity = value as u32;
                Ok(Vec::new())
            }
            other => bail!(
                "e:{other} is marked handled in the contract table but has no host \
                 implementation; the contract and the dispatcher disagree"
            ),
        }
    }

    fn index(&mut self, lua: &mut Lua, object: u32, key: &Value) -> Result<Value> {
        ensure!(
            object == E_OBJECT,
            "userdata {object} is not the Artemis `e` object"
        );
        let Some(name) = key.as_bytes().and_then(|bytes| std::str::from_utf8(bytes).ok()) else {
            return Ok(Value::Nil);
        };
        let Some(id) = self.method_id(name) else {
            // luabind returns nil for a method that was never registered; the
            // framework probes `if e.foo then`, so a hard error would be wrong.
            *self.unlisted.entry(name.to_string()).or_insert(0) += 1;
            return Ok(Value::Nil);
        };
        Ok(lua.host_function(id))
    }

    fn require(&mut self, lua: &mut Lua, name: &str) -> Result<Option<Value>> {
        let Some((resolved, source)) = self.resolve(name) else {
            return Ok(None);
        };
        let chunk = lua
            .compile(&source, &resolved)
            .with_context(|| format!("require(\"{resolved}\"): shared Lua rejected the source"))?;
        Ok(Some(chunk))
    }

    fn print(&mut self, text: &[u8]) {
        log::debug!(
            target: "crysirror_artemis",
            "script print: {}",
            String::from_utf8_lossy(text)
        );
    }
}

/// The native Artemis machine.
pub struct Machine {
    pack: Arc<Pack>,
    boot: Boot,
    lua: Lua,
    engine: Engine,
    frames: Vec<Frame>,
    layers: BTreeMap<u32, Layer>,
    pending_audio: Vec<PendingAudio>,
    pending_fonts: Vec<(FontJob, String)>,
    fonts: BTreeMap<String, String>,
    /// Label of the executing item, used in failure locations.
    label: String,
    item_index: usize,
    frame_wait: bool,
    halted: bool,
}

impl Machine {
    /// Boots from the pack's own `system.ini`.
    pub fn boot(client: ClientId, pack: Pack) -> Result<Self> {
        let boot = Boot::read(&pack)?;
        Self::boot_with(client, pack, boot)
    }

    /// Boots with an explicit configuration (the adapter's `Config`).
    pub fn boot_with(client: ClientId, pack: Pack, boot: Boot) -> Result<Self> {
        let bytes = pack
            .open(&boot.script)
            .with_context(|| format!("BOOT script `{}` is missing from the pack", boot.script))?;
        let frame = Self::frame(&boot.script, &bytes)?;
        let mut lua = Lua::with_dialect(Dialect::Lua51);
        let tags = lua.new_table();
        lua.set_global("tags", Value::Table(tags))
            .context("installing the `tags` table")?;
        let mut methods = Vec::with_capacity(
            host_map::CLUA_METHODS.len() + host_map::OFF_TABLE_METHODS.len(),
        );
        methods.extend(host_map::CLUA_METHODS.iter());
        methods.extend(host_map::OFF_TABLE_METHODS.iter());
        let pack = Arc::new(pack);
        let engine = Engine {
            pack: Arc::clone(&pack),
            client,
            canvas: boot.canvas,
            now: 0,
            frame: 0,
            input: InputFrame::default(),
            queue: VecDeque::new(),
            site: boot.script.clone(),
            methods,
            unlisted: BTreeMap::new(),
            multi_touch: false,
            flick_sensitivity: 50,
            touch_hold: false,
            global_capture: false,
        };
        Ok(Self {
            pack,
            boot,
            lua,
            engine,
            frames: vec![frame],
            layers: BTreeMap::new(),
            pending_audio: Vec::new(),
            pending_fonts: Vec::new(),
            fonts: BTreeMap::new(),
            label: "first".to_string(),
            item_index: 0,
            frame_wait: false,
            halted: false,
        })
    }

    fn frame(name: &str, bytes: &[u8]) -> Result<Frame> {
        let script = script::parse(name, bytes)?;
        let items = match script {
            Script::Tags(items) | Script::Asb(items) => items,
            Script::Lua { .. } => bail!("{name}: a tag stream is required, this is Lua source"),
        };
        let labels = items
            .iter()
            .enumerate()
            .filter_map(|(index, item)| match &item.kind {
                ItemKind::Label(name) => Some((name.clone(), index)),
                _ => None,
            })
            .collect();
        Ok(Frame {
            items: Arc::new(items),
            labels,
            at: 0,
            source: name.to_string(),
        })
    }

    /// Stage extent from `system.ini`.
    pub fn canvas(&self) -> [u32; 2] {
        self.boot.canvas
    }

    /// Boot configuration in force.
    pub fn boot_config(&self) -> &Boot {
        &self.boot
    }

    /// True once a `[stop]`/`[exit]` or script end was reached.
    pub fn halted(&self) -> bool {
        self.halted
    }

    /// Advances the tag stream and the tag queue.
    pub fn step(
        &mut self,
        host: &mut dyn HostServices,
        input: InputFrame,
        budget: u32,
    ) -> Result<VmYield> {
        if self.halted {
            return Ok(VmYield::Halted);
        }
        self.engine.input = input;
        self.engine.now = host.now_ms();
        self.engine.frame = self.engine.frame.wrapping_add(1);
        self.poll_audio(host)?;
        self.poll_fonts(host)?;
        let mut used = 0u32;
        loop {
            if let Some(tag) = self.engine.queue.pop_front() {
                if used >= budget {
                    self.engine.queue.push_front(tag);
                    return Ok(VmYield::BudgetExhausted);
                }
                used += 1;
                if let Some(yielded) = self.run_tag(host, tag)? {
                    return Ok(yielded);
                }
                continue;
            }
            if self.frame_wait {
                self.frame_wait = false;
                return Ok(VmYield::WaitUntil(self.engine.now));
            }
            if self.halted {
                return Ok(VmYield::Halted);
            }
            if used >= budget {
                return Ok(VmYield::BudgetExhausted);
            }
            let Some(item) = self.next_item() else {
                self.halted = true;
                return Ok(VmYield::Halted);
            };
            used += 1;
            match item.kind {
                ItemKind::Label(name) => {
                    self.label = name.clone();
                    self.engine.site = format!("{} label `{name}`", item.source);
                }
                ItemKind::Lua(bytes) => {
                    let located = Located {
                        source: item.source.clone(),
                        line: item.line,
                    };
                    self.run_lua_block(&located, &bytes)?;
                }
                ItemKind::Tag { name, attrs } => {
                    let tag = Tag {
                        name,
                        attrs,
                        source: item.source.clone(),
                        line: item.line,
                        index: self.item_index,
                        label: self.label.clone(),
                    };
                    if tag.name == "wt" {
                        tag.only(&[])?;
                        self.frame_wait = true;
                        continue;
                    }
                    self.engine.site = tag.origin();
                    if let Some(yielded) = self.run_tag(host, tag)? {
                        return Ok(yielded);
                    }
                }
            }
        }
    }

    fn next_item(&mut self) -> Option<Item> {
        let frame = self.frames.last_mut()?;
        let item = frame.items.get(frame.at)?.clone();
        frame.at += 1;
        self.item_index += 1;
        Some(item)
    }

    fn run_lua_block(&mut self, item: &Located, bytes: &[u8]) -> Result<()> {
        let chunk = match item.line {
            Some(line) => format!("{}:{line}", item.source),
            None => item.source.clone(),
        };
        let function = self
            .lua
            .compile(bytes, &chunk)
            .with_context(|| format!("{chunk}: shared Lua rejected the `[lua]` block"))?;
        self.lua
            .call(&function, Vec::new(), &mut self.engine)
            .with_context(|| format!("{chunk}: `[lua]` block failed"))?;
        Ok(())
    }

    fn run_tag(&mut self, host: &mut dyn HostServices, tag: Tag) -> Result<Option<VmYield>> {
        if let Some(entry) = host_map::native_tag(&tag.name) {
            return self.run_native(host, tag, entry.route);
        }
        self.run_lua_tag(tag)
    }

    fn run_native(
        &mut self,
        host: &mut dyn HostServices,
        tag: Tag,
        route: Route,
    ) -> Result<Option<VmYield>> {
        match route.state() {
            State::Handled => {}
            State::Unsupported => bail!(
                "{}: native tag `{}` is unsupported: {}",
                tag.origin(),
                tag.name,
                route.reason().unwrap_or("no reason recorded")
            ),
            State::Open => bail!(
                "{}: native tag `{}` is Open: {}",
                tag.origin(),
                tag.name,
                route.reason().unwrap_or("no reason recorded")
            ),
        }
        match tag.name.as_str() {
            "jump" => {
                tag.only(&["label", "file"])?;
                let label = tag.required_attr("label")?.to_string();
                match tag.attr("file") {
                    Some(file) => {
                        let file = file.to_string();
                        let bytes = self.pack.open(&file).with_context(|| {
                            format!("{}: `jump` to missing script `{file}`", tag.origin())
                        })?;
                        let frame = Self::frame(&file, &bytes)
                            .with_context(|| format!("{}: `jump` target", tag.origin()))?;
                        self.frames.pop();
                        self.frames.push(frame);
                        self.seek(&label, &tag)?;
                    }
                    None => self.seek(&label, &tag)?,
                }
                Ok(None)
            }
            "call" => {
                tag.only(&["label"])?;
                let label = tag.required_attr("label")?.to_string();
                // A subroutine call keeps the caller's position: the new frame
                // shares the stream and label map, so `[return]` resumes after
                // the `[call]` item.
                let caller = self
                    .frames
                    .last()
                    .with_context(|| format!("{}: no script frame to call from", tag.origin()))?;
                let frame = Frame {
                    items: Arc::clone(&caller.items),
                    labels: caller.labels.clone(),
                    at: 0,
                    source: caller.source.clone(),
                };
                self.frames.push(frame);
                self.seek(&label, &tag)?;
                Ok(None)
            }
            "return" => {
                tag.only(&[])?;
                self.frames.pop();
                if self.frames.is_empty() {
                    self.halted = true;
                    return Ok(Some(VmYield::Halted));
                }
                Ok(None)
            }
            "stop" | "exit" | "EXIT" => {
                tag.only(&[])?;
                self.halted = true;
                Ok(Some(VmYield::Halted))
            }
            "calllua" => {
                tag.only(&["function"])?;
                let name = tag.required_attr("function")?.to_string();
                let function = self.lua.global(&name);
                ensure!(
                    matches!(function, Value::Function(_)),
                    "{}: `[calllua function=\"{name}\"]` is not a Lua function",
                    tag.origin()
                );
                self.lua
                    .call(&function, vec![Value::UserData(E_OBJECT)], &mut self.engine)
                    .with_context(|| {
                        format!("{}: `[calllua function=\"{name}\"]` failed", tag.origin())
                    })?;
                Ok(None)
            }
            "wait" => {
                tag.only(&[])?;
                if self.engine.input.buttons_pressed == 0 {
                    return Ok(Some(VmYield::WaitForInput));
                }
                Ok(None)
            }
            "lyc" => {
                self.create_layer(host, &tag)?;
                Ok(None)
            }
            "lydel" => {
                self.remove_layer(host, &tag)?;
                Ok(None)
            }
            "lysave" => {
                tag.only(&["id"])?;
                let id = u32::try_from(tag.required_int("id")?)
                    .with_context(|| format!("{}: tag `lysave`: `id` out of range", tag.origin()))?;
                let layer = *self.layers.get(&id).with_context(|| {
                    format!("{}: tag `lysave`: no layer {id} exists", tag.origin())
                })?;
                host.begin_layer_prefix_image(
                    self.engine.client,
                    self.boot.canvas,
                    [layer.z, layer.z + 1],
                )
                .with_context(|| format!("{}: tag `lysave` layer {id}", tag.origin()))?;
                Ok(None)
            }
            "takess" => {
                tag.only(&[])?;
                host.begin_canvas_image(self.engine.client, 0)
                    .with_context(|| format!("{}: tag `takess`", tag.origin()))?;
                Ok(None)
            }
            "savess" => {
                tag.only(&[])?;
                host.begin_frame_capture(self.engine.client)
                    .with_context(|| format!("{}: tag `savess`", tag.origin()))?;
                Ok(None)
            }
            "splay" | "seplay" | "voice" => {
                self.play_audio(host, &tag)?;
                Ok(None)
            }
            "sstop" | "sestop" | "/voice" => {
                tag.only(&[])?;
                self.stop_audio(host, &tag)?;
                Ok(None)
            }
            "fontinit" => {
                self.load_font(host, &tag)?;
                Ok(None)
            }
            other => bail!(
                "{}: native tag `{other}` is marked handled but has no dispatcher; \
                 the contract table and the dispatcher disagree",
                tag.origin()
            ),
        }
    }

    fn seek(&mut self, label: &str, tag: &Tag) -> Result<()> {
        let frame = self
            .frames
            .last_mut()
            .with_context(|| format!("{}: no script frame to seek in", tag.origin()))?;
        let at = *frame.labels.get(label).with_context(|| {
            format!(
                "{}: `{}` names no label in `{}`",
                tag.origin(),
                label,
                frame.source
            )
        })?;
        frame.at = at;
        self.label = label.to_string();
        self.engine.site = format!("{} label `{label}`", frame.source);
        Ok(())
    }

    fn create_layer(&mut self, host: &mut dyn HostServices, tag: &Tag) -> Result<()> {
        tag.only(&["id", "file", "left", "top", "alpha", "visible", "path"])?;
        if let Some(path) = tag.attr("path") {
            bail!(
                "{}: tag `lyc`: `path=\"{path}\"` is an asset-prefix directive and its \
                 resolution is Open (`e:setMagicPath`); name the entry explicitly instead",
                tag.origin()
            );
        }
        let id = u32::try_from(tag.required_int("id")?)
            .with_context(|| format!("{}: tag `lyc`: `id` out of range", tag.origin()))?;
        let file = tag.required_attr("file")?;
        let bytes = self.pack.open(file).with_context(|| {
            format!("{}: tag `lyc`: the pack holds no `{file}`", tag.origin())
        })?;
        let uploaded = host
            .upload_encoded_image(self.engine.client, id, file, &bytes)
            .with_context(|| format!("{}: tag `lyc` image `{file}`", tag.origin()))?;
        let left = tag.int("left")?.unwrap_or(0);
        let top = tag.int("top")?.unwrap_or(0);
        let alpha = tag.int("alpha")?.unwrap_or(255);
        ensure!(
            (0..=255).contains(&alpha),
            "{}: tag `lyc`: `alpha` {alpha} is outside 0..=255",
            tag.origin()
        );
        let visible = tag.int("visible")?.unwrap_or(1) != 0;
        let z = i32::try_from(id).with_context(|| format!("{}: tag `lyc`: `id` too large", tag.origin()))?;
        self.layers.insert(id, Layer { z });
        if visible {
            let bounds = Rect {
                x: i32::try_from(left).unwrap_or(0),
                y: i32::try_from(top).unwrap_or(0),
                width: uploaded.size[0],
                height: uploaded.size[1],
            };
            let node = VisualNode {
                z,
                visual: Visual::Sprite(Sprite {
                    asset: uploaded.path,
                    bounds,
                    tint: Color([255, 255, 255, alpha as u8]),
                }),
            };
            host.submit(self.engine.client, &[Command::PutVisual { id, node }])
                .with_context(|| format!("{}: tag `lyc` scene submission", tag.origin()))?;
        }
        Ok(())
    }

    fn remove_layer(&mut self, host: &mut dyn HostServices, tag: &Tag) -> Result<()> {
        tag.only(&["id"])?;
        let id = u32::try_from(tag.required_int("id")?)
            .with_context(|| format!("{}: tag `lydel`: `id` out of range", tag.origin()))?;
        ensure!(
            self.layers.remove(&id).is_some(),
            "{}: tag `lydel`: no layer {id} exists",
            tag.origin()
        );
        host.submit(self.engine.client, &[Command::RemoveVisual { id }])
            .with_context(|| format!("{}: tag `lydel` scene submission", tag.origin()))?;
        Ok(())
    }

    fn play_audio(&mut self, host: &mut dyn HostServices, tag: &Tag) -> Result<()> {
        tag.only(&["file", "loop", "vol"])?;
        let channel = match tag.name.as_str() {
            "splay" => BGM_CHANNEL,
            "seplay" => SFX_CHANNEL,
            _ => VOICE_CHANNEL,
        };
        let file = tag.required_attr("file")?;
        let bytes = self.pack.open(file).with_context(|| {
            format!(
                "{}: tag `{}`: the pack holds no `{file}`",
                tag.origin(),
                tag.name
            )
        })?;
        let looping = tag.int("loop")?.unwrap_or(0) != 0;
        let volume = tag.int("vol")?.unwrap_or(100);
        // The native volume unit is not established, so the adapter accepts a
        // percentage and refuses anything else rather than rescaling silently.
        ensure!(
            (0..=100).contains(&volume),
            "{}: tag `{}`: `vol` {volume} is outside the percent range 0..=100; the native \
             volume unit is not established, so it is not rescaled",
            tag.origin(),
            tag.name
        );
        let mut parameters = AudioParameters {
            gain: volume as f32 / 100.,
            looping,
            ..AudioParameters::default()
        };
        if channel == VOICE_CHANNEL {
            parameters.bus = crysirror_core::service::PcmBus::Voice;
        } else if channel == BGM_CHANNEL {
            parameters.bus = crysirror_core::service::PcmBus::Music;
        }
        let playing = host
            .audio_playing(self.engine.client, channel)
            .with_context(|| format!("{}: tag `{}` channel {channel}", tag.origin(), tag.name))?;
        if playing {
            let replaced = host
                .audio_info(self.engine.client, channel)
                .with_context(|| format!("{}: tag `{}` channel {channel}", tag.origin(), tag.name))?;
            log::debug!(
                target: "crysirror_artemis",
                "channel {channel} replaced; previous transport observed: {}",
                replaced.is_some()
            );
        }
        let ticket = host
            .begin_encoded_audio_resource(
                self.engine.client,
                file,
                EncodedAudio {
                    bytes: bytes.into(),
                    frame_limit: None,
                },
                false,
            )
            .with_context(|| format!("{}: tag `{}` resource `{file}`", tag.origin(), tag.name))?;
        self.pending_audio.push(PendingAudio {
            channel,
            ticket,
            stage: Stage::Resource,
            parameters,
        });
        Ok(())
    }

    fn stop_audio(&mut self, host: &mut dyn HostServices, tag: &Tag) -> Result<()> {
        let channel = match tag.name.as_str() {
            "sstop" => BGM_CHANNEL,
            "sestop" => SFX_CHANNEL,
            _ => VOICE_CHANNEL,
        };
        let playing = host
            .audio_playing(self.engine.client, channel)
            .with_context(|| format!("{}: tag `{}` channel {channel}", tag.origin(), tag.name))?;
        if !playing {
            return Ok(());
        }
        let ticket = host
            .begin_audio(
                self.engine.client,
                AudioRequest::Stop {
                    channel,
                    fade_ms: 0.,
                },
            )
            .with_context(|| format!("{}: tag `{}` channel {channel}", tag.origin(), tag.name))?;
        self.pending_audio.push(PendingAudio {
            channel,
            ticket,
            stage: Stage::Voice,
            parameters: AudioParameters::default(),
        });
        Ok(())
    }

    fn load_font(&mut self, host: &mut dyn HostServices, tag: &Tag) -> Result<()> {
        tag.only(&["file", "name"])?;
        let file = tag.required_attr("file")?.to_string();
        let alias = tag.attr("name").unwrap_or(&file).to_string();
        let bytes = self.pack.open(&file).with_context(|| {
            format!("{}: tag `fontinit`: the pack holds no `{file}`", tag.origin())
        })?;
        let library = host
            .font_library(self.engine.client)
            .with_context(|| format!("{}: tag `fontinit`", tag.origin()))?;
        let job = library
            .begin(FontLoadSpec {
                name: alias.clone(),
                source: FontLoadSource::Bytes(bytes.into()),
                face_index: 0,
            })
            .with_context(|| format!("{}: tag `fontinit` face `{alias}`", tag.origin()))?;
        self.pending_fonts.push((job, alias));
        Ok(())
    }

    fn poll_audio(&mut self, host: &mut dyn HostServices) -> Result<()> {
        let mut index = 0;
        while index < self.pending_audio.len() {
            let pending = self.pending_audio[index].clone();
            let client = self.engine.client;
            match pending.stage {
                Stage::Resource => {
                    let receipt = host.audio_resource_preparation(client, pending.ticket)?;
                    match receipt.phase {
                        AudioPreparePhase::Pending => {
                            index += 1;
                            continue;
                        }
                        AudioPreparePhase::Failed => {
                            self.pending_audio.remove(index);
                            bail!(
                                "audio resource preparation failed on channel {}: {}",
                                pending.channel,
                                receipt.error.unwrap_or_else(|| "no error recorded".into())
                            );
                        }
                        AudioPreparePhase::Ready => {
                            let resource = receipt.resource.with_context(|| {
                                format!(
                                    "audio resource ready without a handle on channel {}",
                                    pending.channel
                                )
                            })?;
                            host.release_audio_resource_preparation(client, pending.ticket)?;
                            let ticket = host.begin_audio(
                                client,
                                AudioRequest::PlayResource {
                                    channel: pending.channel,
                                    resource,
                                    parameters: pending.parameters.clone(),
                                },
                            )?;
                            self.pending_audio[index] = PendingAudio {
                                channel: pending.channel,
                                ticket,
                                stage: Stage::Voice,
                                parameters: pending.parameters,
                            };
                            index += 1;
                            continue;
                        }
                    }
                }
                Stage::Voice => {
                    let receipt = host.audio_preparation(client, pending.ticket)?;
                    match receipt.phase {
                        AudioPreparePhase::Pending => {
                            index += 1;
                            continue;
                        }
                        AudioPreparePhase::Failed => {
                            self.pending_audio.remove(index);
                            bail!(
                                "audio publication failed on channel {}: {}",
                                pending.channel,
                                receipt.error.unwrap_or_else(|| "no error recorded".into())
                            );
                        }
                        AudioPreparePhase::Ready => {
                            self.pending_audio.remove(index);
                        }
                    }
                }
            }
        }
        Ok(())
    }

    fn poll_fonts(&mut self, host: &mut dyn HostServices) -> Result<()> {
        if self.pending_fonts.is_empty() {
            return Ok(());
        }
        let library = host.font_library(self.engine.client)?;
        let mut index = 0;
        while index < self.pending_fonts.len() {
            let (job, alias) = self.pending_fonts[index].clone();
            match library.status(job)? {
                crysirror_core::service::FontLoadState::Pending => index += 1,
                crysirror_core::service::FontLoadState::Ready(info) => {
                    self.fonts.insert(alias, info.alias);
                    self.pending_fonts.remove(index);
                }
                crysirror_core::service::FontLoadState::Failed(error) => {
                    self.pending_fonts.remove(index);
                    bail!("font `{alias}` failed to load: {error}");
                }
            }
        }
        Ok(())
    }

    fn run_lua_tag(&mut self, tag: Tag) -> Result<Option<VmYield>> {
        let tags = self.lua.global("tags");
        let Value::Table(table) = tags else {
            bail!(
                "{}: unknown tag `{}`: not in the native catalogue, not a macro, and the \
                 `tags` table is not defined",
                tag.origin(),
                tag.name
            );
        };
        let handler = self.lua.get_field(table, &tag.name)?;
        let Value::Function(_) = handler else {
            bail!(
                "{}: unknown tag `{}`: the native catalogue has no entry and `tags.{}` is \
                 not a function",
                tag.origin(),
                tag.name,
                tag.name
            );
        };
        let command = self.lua.new_table();
        self.lua
            .table_mut(command)?
            .set_key(Key::Int(1), Value::str(&tag.name));
        for (name, value) in &tag.attrs {
            let value = match value {
                Some(value) => Value::str(value),
                None => Value::Bool(true),
            };
            self.lua.set_field(command, name, value)?;
        }
        self.lua
            .call(&handler, vec![Value::UserData(E_OBJECT), Value::Table(command)], &mut self.engine)
            .with_context(|| {
                format!("{}: Lua handler `tags.{}` failed", tag.origin(), tag.name)
            })?;
        Ok(None)
    }

    /// Bounded JSON diagnostics for the runtime's inspection surface.
    pub fn diagnostics(&self) -> Vec<u8> {
        let unlisted: serde_json::Map<String, serde_json::Value> = self
            .engine
            .unlisted
            .iter()
            .map(|(name, count)| (name.clone(), serde_json::Value::from(*count)))
            .collect();
        let report = serde_json::json!({
            "engine": "artemis",
            "boot": self.boot.script,
            "canvas": self.boot.canvas,
            "labels": self.frames.last().map(|frame| frame.labels.keys().cloned().collect::<Vec<_>>()).unwrap_or_default(),
            "frame": self.engine.frame,
            "queued": self.engine.queue.len(),
            "layers": self.layers.keys().copied().collect::<Vec<_>>(),
            "pending_audio": self.pending_audio.len(),
            "fonts": self.fonts.keys().cloned().collect::<Vec<_>>(),
            "unlisted_methods": unlisted,
        });
        serde_json::to_vec(&report).unwrap_or_default()
    }
}

