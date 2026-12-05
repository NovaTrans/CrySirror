//! The native script stream and the tag queue it feeds.
//!
//! Two layers run on top of the shared Lua 5.1 VM:
//!
//! - the native tag stream of the boot script (`system.ini` `BOOT`,
//!   `system/first.iet` for the sample): `*label` markers, `[tag …]` records
//!   and `[lua]` blocks. `[calllua]` calls a Lua global and passes the `e`
//!   event object; `[call]`/`[jump]`/`[return]` address labels in this stream;
//!   `[stop]` ends it,
//! - the tag queue `e:tag` / `e:enqueueTag` fill. `[wt]` is the native wait:
//!   while the queue still holds work the machine yields ([`VmYield::WaitUntil`])
//!   and the next [`Machine::step`] drains it before the stream continues.
//!
//! Everything this leaf does not implement fails visibly and names itself: a
//! tag whose native contract belongs to a later leaf, a dual-namespace name
//! whose precedence is not established, a name no namespace defines, and a
//! `CLua` method inside the registered set without an implementation. Nothing
//! is silently skipped, because a skipped tag changes the script's state.
//!
//! The wait record is `[wt]`, and it is not in the 146-name native catalogue.
//! The framework supplies the handler (`system/adv/func.lua`:
//! `function tags.wt() syswait() return 1 end`), `syswait` builds
//! `{"wait", time=…}` and passes it to `tag()`, and `tag()` sends it to
//! `e:tag` unless the record carries `eq`. The wait is therefore a native
//! `wait` tag reached through the Lua handler, and its observable effect at
//! time 0 is one frame boundary. This leaf implements that boundary — the
//! frozen model of the domain — and drains the queue before the stream resumes,
//! because a host call cannot suspend the shared interpreter mid-chunk. Two
//! questions stay Open and are reported for arbitration: whether the original
//! drains the `eq` deferral before or after that frame, and whether `e:tag`
//! (immediate according to `system/adv/func.lua`:
//! `if p.eq then e:enqueueTag(p) else e:tag(p) end`) takes effect before the
//! next Lua statement. Both need the native handler set of the later leaf, so
//! `e:tag` and `e:enqueueTag` both queue here.

use crate::bindings::{Bindings, QueuedTag, Route, ScriptSource};
use crate::script::{self, Item, ItemKind};
use anyhow::{anyhow, bail, Context, Result};
use crysirror_lua::{Dialect, Lua, Value};
use std::collections::BTreeMap;
use std::sync::Arc;

/// The engine's start-up configuration, read from the pack's `system.ini`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MachineConfig {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    /// `BOOT`: the native script the engine runs first.
    pub boot: String,
    /// `SAVEPATH`: the writable namespace; nothing is written by this leaf.
    pub save_path: String,
}

impl MachineConfig {
    /// Reads `WIDTH`, `HEIGHT`, `FPS`, `BOOT` and `SAVEPATH`.
    ///
    /// The ini has a `[WINDOWS]` and an `[ANDROID]` section with the same keys;
    /// this adapter targets the Windows profile, so a `[WINDOWS]` section wins.
    /// A file without any section header is read flat (some titles ship one).
    pub fn parse(text: &str) -> Result<Self> {
        let mut section = String::new();
        let mut windows: BTreeMap<String, String> = BTreeMap::new();
        let mut flat: BTreeMap<String, String> = BTreeMap::new();
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with(';') {
                continue;
            }
            if let Some(name) = line.strip_prefix('[').and_then(|rest| rest.strip_suffix(']')) {
                section = name.trim().to_ascii_lowercase();
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let key = key.trim().to_ascii_uppercase();
            let value = value.trim().to_string();
            if section.is_empty() {
                flat.insert(key, value);
            } else if section == "windows" {
                windows.insert(key, value);
            }
        }
        let keys = if windows.is_empty() { flat } else { windows };
        let get = |name: &str| keys.get(name).cloned();
        let number = |name: &str| -> Result<u32> {
            match get(name) {
                Some(value) => value
                    .parse::<u32>()
                    .with_context(|| format!("system.ini: {name} = {value} is not a number")),
                None => bail!("system.ini: {name} is missing"),
            }
        };
        Ok(Self {
            width: number("WIDTH")?,
            height: number("HEIGHT")?,
            fps: match get("FPS") {
                Some(value) => value
                    .parse::<u32>()
                    .with_context(|| format!("system.ini: FPS = {value} is not a number"))?,
                None => 60,
            },
            boot: get("BOOT").ok_or_else(|| anyhow!("system.ini: BOOT is missing"))?,
            save_path: get("SAVEPATH").unwrap_or_default(),
        })
    }

    /// Reads [`SYSTEM_INI`] out of the pack and parses it.
    pub fn from_source(source: &dyn ScriptSource) -> Result<Self> {
        let bytes = source
            .read_script(SYSTEM_INI)
            .with_context(|| format!("{SYSTEM_INI}"))?;
        let text = String::from_utf8_lossy(&bytes);
        Self::parse(&text)
    }
}

/// Pack path of the start-up configuration.
pub const SYSTEM_INI: &str = "system.ini";

/// Why [`Machine::step`] returned control to the host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VmYield {
    /// `[wt]` with tags still queued: the next step drains them first.
    WaitUntil { label: String, executed: usize },
    /// A tag needs player input. No input tag is implemented in this leaf, so
    /// 07.5 is what produces this value; it exists here so the mapping stays
    /// explicit.
    WaitForInput { label: String, executed: usize },
    /// `[stop]`, or the stream ended without one.
    Halted { label: String, executed: usize },
    /// The per-step budget ran out before the stream could yield.
    BudgetExhausted { label: String, executed: usize },
}

/// Where a tag came from, for the failure message.
struct Origin {
    source: String,
    line: Option<u32>,
    index: usize,
    label: String,
}

impl Origin {
    fn stream(item: &Item, index: usize, label: &str) -> Self {
        Self {
            source: item.source.clone(),
            line: item.line,
            index,
            label: label.to_string(),
        }
    }

    fn queued(index: usize, label: &str) -> Self {
        Self {
            source: "queued tag".to_string(),
            line: None,
            index,
            label: label.to_string(),
        }
    }
}

impl std::fmt::Display for Origin {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.line {
            Some(line) => write!(
                formatter,
                "{}:{} (label `{}`, item {})",
                self.source, line, self.label, self.index
            ),
            None => write!(
                formatter,
                "{} {} (label `{}`)",
                self.source, self.index, self.label
            ),
        }
    }
}

enum Outcome {
    Continue,
    Wait,
    Halt,
}

/// The native script stream, its label map and the tag queue.
pub struct Machine {
    config: MachineConfig,
    stream: Vec<Item>,
    labels: BTreeMap<String, usize>,
    returns: Vec<usize>,
    ip: usize,
    label: String,
    waiting: bool,
    queued_index: usize,
    lua: Lua,
    bindings: Bindings,
}

impl Machine {
    /// Loads `config.boot`, maps its labels and registers the bindings.
    ///
    /// Nothing runs here: the first [`Machine::step`] executes the stream, so
    /// two boots of the same pack yield the same first wait.
    pub fn boot(source: Arc<dyn ScriptSource>, config: MachineConfig) -> Result<Self> {
        let bytes = source
            .read_script(&config.boot)
            .with_context(|| format!("boot script `{}`", config.boot))?;
        let stream = match script::parse(&config.boot, &bytes)? {
            script::Script::Tags(items) | script::Script::Asb(items) => items,
            script::Script::Lua { .. } => bail!(
                "boot script `{}` is Lua source, not a native tag stream",
                config.boot
            ),
        };
        let mut labels = BTreeMap::new();
        for (index, item) in stream.iter().enumerate() {
            if let ItemKind::Label(name) = &item.kind {
                labels.insert(name.clone(), index);
            }
        }
        let bindings = Bindings::new(source)?;
        Ok(Self {
            config,
            stream,
            labels,
            returns: Vec::new(),
            ip: 0,
            label: String::new(),
            waiting: false,
            queued_index: 0,
            lua: Lua::with_dialect(Dialect::Lua51),
            bindings,
        })
    }

    pub fn config(&self) -> &MachineConfig {
        &self.config
    }

    pub fn bindings(&self) -> &Bindings {
        &self.bindings
    }

    /// A Lua global of the running machine, for evidence and diagnostics.
    pub fn global(&self, name: &str) -> Value {
        self.lua.global(name)
    }

    /// Runs until the stream yields, halts or `budget` items were processed.
    pub fn step(&mut self, budget: u32) -> Result<VmYield> {
        let mut executed = 0usize;
        loop {
            if self.waiting {
                match self.bindings.take_tag() {
                    Some(tag) => {
                        let index = self.queued_index;
                        self.queued_index += 1;
                        match self.run_queued(&tag, index)? {
                            Outcome::Halt => return Ok(self.halted(executed)),
                            Outcome::Wait | Outcome::Continue => {}
                        }
                        executed += 1;
                        continue;
                    }
                    None => self.waiting = false,
                }
            }
            if executed >= budget as usize {
                return Ok(VmYield::BudgetExhausted {
                    label: self.label.clone(),
                    executed,
                });
            }
            let Some(item) = self.stream.get(self.ip).cloned() else {
                return Ok(self.halted(executed));
            };
            let origin = Origin::stream(&item, self.ip, &self.label);
            match item.kind {
                ItemKind::Label(name) => {
                    self.label = name;
                    self.ip += 1;
                    executed += 1;
                }
                ItemKind::Lua(bytes) => {
                    let chunkname = format!("{}:{}", item.source, item.line.unwrap_or(0));
                    let chunk = match bytes.first() {
                        Some(0x1b) => self.lua.load_any(&bytes, &chunkname)?,
                        _ => self.lua.compile(&bytes, &chunkname)?,
                    };
                    self.lua
                        .call(&chunk, Vec::new(), &mut self.bindings)
                        .with_context(|| format!("{origin}: [lua] block"))?;
                    self.ip += 1;
                    executed += 1;
                }
                ItemKind::Tag { name, attrs } => {
                    self.ip += 1;
                    match self.run_tag(&name, &attrs, &origin)? {
                        Outcome::Wait => {
                            self.waiting = true;
                            return Ok(VmYield::WaitUntil {
                                label: self.label.clone(),
                                executed,
                            });
                        }
                        Outcome::Halt => return Ok(self.halted(executed)),
                        Outcome::Continue => {}
                    }
                    executed += 1;
                }
            }
        }
    }

    fn halted(&self, executed: usize) -> VmYield {
        VmYield::Halted {
            label: self.label.clone(),
            executed,
        }
    }

    fn run_queued(&mut self, tag: &QueuedTag, index: usize) -> Result<Outcome> {
        let origin = Origin::queued(index, &self.label);
        self.run_tag(&tag.name, &tag.attrs, &origin)
    }

    fn run_tag(
        &mut self,
        name: &str,
        attrs: &[(String, Option<String>)],
        origin: &Origin,
    ) -> Result<Outcome> {
        match name {
            // `[wt]` is `tags.wt` → `syswait()` → `wait{time=0}` in the
            // framework; the frame boundary is its observable effect, and the
            // queued work runs before the stream resumes (see the module note).
            "wt" => Ok(if self.bindings.queue_empty() {
                Outcome::Continue
            } else {
                Outcome::Wait
            }),
            "stop" => Ok(Outcome::Halt),
            "calllua" => {
                self.call_lua(attrs, origin)?;
                Ok(Outcome::Continue)
            }
            "jump" => {
                self.jump(attrs, origin)?;
                Ok(Outcome::Continue)
            }
            "call" => {
                self.returns.push(self.ip);
                self.jump(attrs, origin)?;
                Ok(Outcome::Continue)
            }
            "return" => match self.returns.pop() {
                Some(ip) => {
                    self.ip = ip;
                    Ok(Outcome::Continue)
                }
                None => bail!("{origin}: [return] without a matching [call]"),
            },
            other => {
                self.foreign_tag(other, attrs, origin)?;
                Ok(Outcome::Continue)
            }
        }
    }

    fn call_lua(&mut self, attrs: &[(String, Option<String>)], origin: &Origin) -> Result<()> {
        let function = attr(attrs, "function").ok_or_else(|| {
            anyhow!("{origin}: [calllua] needs function=\"name\"")
        })?;
        let value = self.lua.global(&function);
        if value.is_nil() {
            bail!("{origin}: [calllua function=\"{function}\"] found no Lua global of that name");
        }
        let event = self.bindings.object();
        self.lua
            .call(&value, vec![event], &mut self.bindings)
            .with_context(|| format!("{origin}: [calllua function=\"{function}\"]"))?;
        Ok(())
    }

    fn jump(&mut self, attrs: &[(String, Option<String>)], origin: &Origin) -> Result<()> {
        if let Some(file) = attr(attrs, "file") {
            bail!(
                "{origin}: a jump into another script (`file=\"{file}\"`) needs the `.asb` \
                 container switch, which is still Open; it fails instead of resuming at a label \
                 of the wrong stream"
            );
        }
        let label = attr(attrs, "label")
            .ok_or_else(|| anyhow!("{origin}: [jump]/[call] needs label=\"name\""))?;
        match self.labels.get(label) {
            Some(index) => {
                self.ip = *index;
                Ok(())
            }
            None => bail!("{origin}: label `{label}` is not in this stream"),
        }
    }

    /// Tags outside the control set: the native side, the game's `tags.*`
    /// functions, or a visible failure.
    fn foreign_tag(
        &mut self,
        name: &str,
        attrs: &[(String, Option<String>)],
        origin: &Origin,
    ) -> Result<()> {
        match self.bindings.route(&self.lua, name) {
            Route::Native => bail!(
                "{origin}: native tag `{name}` is in the 146-name catalogue but its host contract \
                 is still Open (the image/layer/audio/text/input mapping is another leaf), so the \
                 tag fails instead of being ignored"
            ),
            Route::Lua => {
                let function = self
                    .bindings
                    .lua_tag(&self.lua, name)
                    .ok_or_else(|| anyhow!("{origin}: tag `{name}` vanished from `tags`"))?;
                let table = self.tag_table(attrs)?;
                self.lua
                    .call(&function, vec![table], &mut self.bindings)
                    .with_context(|| format!("{origin}: tags.{name}"))?;
                Ok(())
            }
            Route::Dual => bail!(
                "{origin}: tag `{name}` is both a native tag and a `tags.{name}` function; the \
                 original dispatch precedence between the two is not established (the executable \
                 keeps the tables apart and was not run), so the tag fails instead of picking one"
            ),
            Route::Unknown => bail!(
                "{origin}: unknown tag `{name}`: not in the 146-name native catalogue, not a \
                 `tags.*` function of the loaded framework, and not a macro alias"
            ),
        }
    }

    /// The table a tag handler receives: attributes by their native keys.
    ///
    /// A bare word in `.iet` (`[loading off logo]`) is a positional argument,
    /// and the native readers key those `"0"`, `"1"`, … — `.asb` stores the
    /// same keys and `system/adv/func.lua` reads `p["0"]`/`p["1"]`. A named
    /// attribute keeps its name. The tag name itself is not in the table: the
    /// dispatcher already used it to find the handler.
    fn tag_table(&mut self, attrs: &[(String, Option<String>)]) -> Result<Value> {
        let table = self.lua.new_table();
        let mut positional = 0usize;
        for (key, value) in attrs {
            let (key, value) = match value {
                Some(value) => (key.clone(), Value::str(value)),
                None => {
                    let key = positional.to_string();
                    positional += 1;
                    let value = Value::str(&key);
                    (key, value)
                }
            };
            self.lua.table_mut(table)?.set(&Value::str(&key), value)?;
        }
        Ok(Value::Table(table))
    }
}

fn attr<'a>(attrs: &'a [(String, Option<String>)], name: &str) -> Option<&'a str> {
    attrs
        .iter()
        .find(|(key, _)| key == name)
        .and_then(|(_, value)| value.as_deref())
}
