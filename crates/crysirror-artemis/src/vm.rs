//! The Artemis native VM: the `.iet`/`.asb` tag stream, the tag queue and the
//! Lua 5.1 framework, executed through shared `crysirror-lua`.
//!
//! Two layers run under one dispatcher, as the native engine does:
//!
//! * the native tag stream: labels, `[calllua]`, `[jump]`/`[call]`/`[return]`,
//!   `[stop]` and the capability tags; `[lua]` blocks and `[calllua]` run the
//!   game's own Lua 5.1 source unchanged on the shared VM;
//! * the tag queue: `e:tag`/`e:enqueueTag` push command tables from Lua through
//!   [`crate::bindings::Bindings`], the crate's one `CLua` host, and every
//!   queued tag is dispatched exactly like a stream tag.
//!
//! `[wt]` is the native wait: while the queue still holds work the step yields
//! `WaitUntil(now)` and the next step drains it before the stream resumes; a
//! `[wt]` with an empty queue is satisfied and the stream continues. The
//! framework builds that wait from `tags.wt` → `syswait()` → `wait{time=0}`
//! (`system/adv/func.lua`), whose observable effect at time 0 is one frame
//! boundary; whether the original drains the `eq` deferral before or after that
//! frame is still Open, so the queue-conditional yield is the frozen model here.
//! A `[wait]` tag that needs the player yields `WaitForInput`.
//!
//! Stream tags and queued tags dispatch differently, which is what settles the
//! six names both tables own. A **stream** tag whose name the framework hands
//! to its own `tags.<name>` handler runs that handler first: the game's
//! executor rewrites such a command into `calllua tags.<name>`
//! (`system/adv/mainloop.lua:186-191`) and the handlers return `1` to consume
//! the command or `0` to let the native handler continue
//! (`system/adv/system.lua:248-304`, `system/adv/func.lua:466`). A **queued**
//! tag (`e:tag`/`e:enqueueTag`) is a native request: `syswait` queues
//! `{"wait"}` from inside `tags.wait`, so routing the queue through the same
//! filter would re-enter the handler forever. [`crate::host_map::DUAL_PRECEDENCE`]
//! records the six names, their native handler entry and their Lua definition.
//!
//! Dispatched names carry their contract in [`crate::host_map`]: an entry that
//! is `Open` or deliberately `Unsupported` fails visibly with its source file,
//! label and item index, a name that is neither native nor a `tags.<name>`
//! function fails the same way, and a Handled row without an implementation is
//! a contract/dispatcher disagreement, never a silent success. The `tags.<name>`
//! side is read from the handler table the framework installs with
//! `e:setTagFilter` (`system/adv/var.lua:31-32` installs the table it then
//! fills); before that install the Lua side has no handlers, as it has none in
//! the original.

use crate::bindings::{Bindings, EventSlot, MagicPath, ScriptSource};
use crate::host_map::{self, Route, State};
use crate::pfs::Pack;
use crate::save;
use crate::script::{self, Item, ItemKind, Script};
use anyhow::{bail, ensure, Context, Result};
use crysirror_core::path::{Mount, VfsPath};
use crysirror_core::service::{
    buttons, AudioParameters, AudioPreparePhase, AudioRequest, CivilTimeQuery, CivilTimeState,
    ClientStorage, EncodedAudio, FontJob, FontLoadSource, FontLoadSpec, HostServices, InputFrame,
    SIMPLE_TEXT_LAYOUT,
};
use crysirror_core::image_processing::{ImageJob, ImageProcessState};
use crysirror_core::state::{ClientId, Color, Command, Rect, Sprite, TextRun, Visual, VisualNode};
use crysirror_core::vm::VmYield;
use crysirror_lua::value::Key;
use crysirror_lua::{Dialect, Lua, Value};
use crysirror_resource::Archive;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

/// Music channel.
pub const BGM_CHANNEL: u32 = 0;
/// Sound-effect channel.
pub const SFX_CHANNEL: u32 = 1;
/// Voice channel.
pub const VOICE_CHANNEL: u32 = 2;

/// Native per-mille amplitude → shared mixer voice gain.
///
/// `sound_gain` (`system/media/sound.lua:125-133`) answers 0..1000 for its
/// 0..100 percent input, 1000 = unity, and the shared mixer multiplies samples
/// by `AudioParameters.gain` directly, so the quotient is the linear amplitude.
fn sound_gain(gain: i64) -> f32 {
    gain as f32 / 1000.
}

/// Native -1000..1000 stereo position → shared `AudioParameters.pan` 0..1.
///
/// `sound_pan` (`system/media/sound.lua:99-122`) answers -1000 (left) .. 1000
/// (right) with 0 centred; the shared pan is 0..1 with 0.5 centred. The
/// native law beyond the endpoints is not established, so the mapping is the
/// linear one both documents describe.
fn sound_pan(pan: i64) -> f32 {
    (pan as f32 + 1000.) / 2000.
}

/// Boot configuration read from the pack's `system.ini`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Boot {
    /// `BOOT` start-up script, pack-relative.
    pub script: String,
    /// `WIDTH`/`HEIGHT` stage extent.
    pub canvas: [u32; 2],
    /// `FPS` start-up frame rate; 60 when the ini omits the key.
    pub fps: u32,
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
        let mut fps = None;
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
                "FPS" => fps = Some(number(&value, "FPS")?),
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
            fps: fps.unwrap_or(60),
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

/// Name of the synthetic end-of-branch jump the native compiler installs.
///
/// The bytes are the native ones: the appender (RVA 0x1ac48e) builds a
/// five-byte command name from file 0x3d7060, `\x0bgoto`, which cannot collide
/// with the user-visible `goto` name in the tag table. The dispatcher consumes
/// it before name lookup; so does this machine.
const INTERNAL_GOTO: &str = "\u{b}goto";

/// Links `[if]`/`[elseif]`/`[else]`/`[/if]` into the form the native runtime
/// executes.
///
/// The native appender (RVA 0x1ac260) is called once per parsed command:
/// `[if]` pushes the item's future index on a stack; `[elseif]`/`[else]`
/// append a synthetic `\x0bgoto` at the end of the previous branch and write
/// the open condition's `index` attribute to the next condition item (for
/// `elseif`) or to the first `else` body item; `[/if]` writes the open
/// condition's `index` and every pending synthetic jump to the item after
/// itself. At run time no branch state remains: a false condition stores its
/// `index` into the script cursor (handler 0x17d3f0 keeps `atoi(estimate) ==
/// 0`), a taken branch ends on the synthetic jump (handler 0x157230), and a
/// false chain falls from one condition to the next. The native error strings
/// sit at 0x7df7d8..0x7df8b0.
///
/// The native appender keeps the `else` and `/if` items themselves, but no
/// handler reads them; this port drops them after resolving the indices they
/// anchor (`SATD-artemis-estimate-expression`). `loop`/`/loop` stay untouched
/// and keep their Open route.
fn link_branches(name: &str, items: Vec<Item>) -> Result<Vec<Item>> {
    struct OpenIf {
        /// Index in `out` of the open `if`/`elseif` item.
        condition: usize,
        /// Indices in `out` of the synthetic jumps this chain installed.
        jumps: Vec<usize>,
        else_seen: bool,
    }
    let mut out: Vec<Item> = Vec::with_capacity(items.len());
    let mut stack: Vec<OpenIf> = Vec::new();
    for item in items {
        let (tag_name, line) = match &item.kind {
            ItemKind::Tag { name, .. } => (name.as_str(), item.line),
            _ => {
                out.push(item);
                continue;
            }
        };
        match tag_name {
            "if" => {
                stack.push(OpenIf {
                    condition: out.len(),
                    jumps: Vec::new(),
                    else_seen: false,
                });
                out.push(item);
            }
            "elseif" => {
                let Some(open) = stack.last_mut() else {
                    bail!(
                        "{name}:{line:?}: `elseif` without an open `if` \
                         (native error 0x7df7fc)"
                    );
                };
                ensure_not_after_else(name, line, open.else_seen, "elseif", 0x7df7d8)?;
                out.push(internal_goto(&item));
                open.jumps.push(out.len() - 1);
                let target = out.len();
                set_index(&mut out[open.condition], target);
                out.push(item);
                open.condition = out.len() - 1;
            }
            "else" => {
                let Some(open) = stack.last_mut() else {
                    bail!(
                        "{name}:{line:?}: `else` without an open `if` \
                         (native error 0x7df824)"
                    );
                };
                ensure_not_after_else(name, line, open.else_seen, "else", 0x7df858)?;
                out.push(internal_goto(&item));
                open.jumps.push(out.len() - 1);
                open.else_seen = true;
                let target = out.len();
                set_index(&mut out[open.condition], target);
            }
            "/if" => {
                let Some(open) = stack.pop() else {
                    bail!(
                        "{name}:{line:?}: `/if` without an open `if` \
                         (native error 0x7df880)"
                    );
                };
                let target = out.len();
                // The native appender writes the open condition's `index`
                // only before an `else` marker (0x1ac8b4 skips the write when
                // the slot holds the -1 else marker): after an `else` the
                // condition's false target is the else body, not the end.
                if !open.else_seen {
                    set_index(&mut out[open.condition], target);
                }
                for jump in open.jumps {
                    set_index(&mut out[jump], target);
                }
            }
            _ => out.push(item),
        }
    }
    if let Some(open) = stack.last() {
        bail!(
            "{name}: an `if` is not closed by `/if` before the stream ends \
             (open condition item {})",
            open.condition
        );
    }
    Ok(out)
}

fn ensure_not_after_else(
    name: &str,
    line: Option<u32>,
    else_seen: bool,
    tag: &str,
    native_error: u32,
) -> Result<()> {
    ensure!(
        !else_seen,
        "{name}:{line:?}: `{tag}` after `else` (native error 0x{native_error:06x})"
    );
    Ok(())
}

/// The synthetic end-of-branch jump the native appender installs; its `index`
/// is filled in when the matching `/if` is seen.
fn internal_goto(origin: &Item) -> Item {
    Item {
        line: origin.line,
        source: origin.source.clone(),
        kind: ItemKind::Tag {
            name: INTERNAL_GOTO.to_string(),
            attrs: vec![("index".to_string(), Some("0".to_string()))],
        },
    }
}

/// Rewrites one item's `index` attribute. The native appender overwrites any
/// value the script wrote (0x1ac557), so the link pass does the same.
fn set_index(item: &mut Item, index: usize) {
    let ItemKind::Tag { attrs, .. } = &mut item.kind else {
        return;
    };
    attrs.retain(|(name, _)| name != "index");
    attrs.push(("index".to_string(), Some(index.to_string())));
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
    /// Attribute values as the bytes the script passed. Values are not text:
    /// `var data=` carries Pluto streams, and the native handler reads the
    /// stored bytes back out unchanged.
    attrs: Vec<(String, Option<Vec<u8>>)>,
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

    /// Text view of one attribute; lossy only for names and literals that are
    /// known ASCII (`file`, `label`, `mode`, …). Byte-valued consumers use
    /// [`Tag::attr_bytes`].
    fn attr(&self, key: &str) -> Option<std::borrow::Cow<'_, str>> {
        self.attrs
            .iter()
            .find(|(name, _)| name == key)
            .and_then(|(_, value)| value.as_deref())
            .map(String::from_utf8_lossy)
    }

    fn attr_bytes(&self, key: &str) -> Option<&[u8]> {
        self.attrs
            .iter()
            .find(|(name, _)| name == key)
            .and_then(|(_, value)| value.as_deref())
    }

    fn int(&self, key: &str) -> Result<Option<i64>> {
        let Some(raw) = self.attr(key) else {
            return Ok(None);
        };
        let value = raw.parse::<i64>().with_context(|| {
            format!(
                "{}: tag `{}`: `{key}` is not an integer: `{raw}`",
                self.origin(),
                self.name
            )
        })?;
        Ok(Some(value))
    }

    fn required_attr(&self, key: &str) -> Result<std::borrow::Cow<'_, str>> {
        self.attr(key)
            .with_context(|| format!("{}: tag `{}` requires `{key}`", self.origin(), self.name))
    }

    /// Rejects every attribute outside the accepted vocabulary.
    ///
    /// A handled tag may not silently ignore a native field: an attribute this
    /// leaf has not established fails visibly instead of being dropped. Two
    /// keys are transport rather than handler fields, so both are exempt for
    /// every tag instead of per-tag. `eq` is the enqueue switch `tag()`
    /// consumes (`system/adv/func.lua:4-6`) and the retail wrappers forward
    /// into the tables they hand on (`system/adv/image.lua:430-434`,
    /// `system/extend/image_sys.lua:85`), and no native handler has a literal
    /// for it. A positional element is the other: the framework's helpers fold
    /// a positional value into the named field but leave the positional key in
    /// the table they enqueue, as `wait()` does with `p["0"]` while setting
    /// `p.time` (`system/adv/func.lua:450-453`), and the container records
    /// write that shape directly (`ui.asb` item 769 is `wait 0="2000"`).
    fn only(&self, allowed: &[&str]) -> Result<()> {
        for (name, value) in &self.attrs {
            let positional = !name.is_empty() && name.bytes().all(|byte| byte.is_ascii_digit());
            if allowed.contains(&name.as_str()) || name == "eq" || positional {
                continue;
            }
            let written = match value {
                Some(value) => format!("{name}=\"{}\"", String::from_utf8_lossy(value)),
                None => format!("`{name}`"),
            };
            bail!(
                "{}: tag `{}`: attribute {written} is outside the accepted vocabulary {allowed:?}",
                self.origin(),
                self.name
            );
        }
        Ok(())
    }
}

/// One retained layer node and the last property sheet it stored.
///
/// The native tree is keyed by the `id` string (`lyc` 0x166f90 copies the id
/// bytes into the tree call at vtable `+0xb4`; `lyprop` resolves the same key
/// through the walker behind vtable `+0xa0`), so the adapter keys nodes by
/// the exact string. `handle` is the shared scene handle the node publishes
/// under: an integer id keeps its two's-complement bits, a path id gets an
/// adapter-allocated handle (`Machine::layer_handle`).
#[derive(Clone, Debug)]
struct Layer {
    /// Shared scene handle (`PutVisual`/`RemoveVisual`).
    handle: u32,
    /// Native draw order: the leading integer of the id path when there is
    /// one (`1.80` → 1, `500.100` → 500), else an adapter order. The native
    /// tree's sibling order is not established (`SATD-artemis-layer-path`).
    z: i32,
    /// The submitted node, kept so a property update can be re-published with
    /// `PutVisual`.
    node: Option<VisualNode>,
    properties: PropertySheet,
    /// Message text of a text container (`print`, `ruby`…`/ruby`).
    text: MessageText,
}

/// One accumulated run of message text.
///
/// `print data=` appends to the open run; `ruby text=`…`/ruby` wraps the base
/// text printed between them with its ruby annotation (the native buffers
/// `[engine+0x3574]` and `[engine+0x358c]`, flag `[engine+0x3570]`). The
/// native fitting call (window vtable `+0xc8`/`+0xd0`) and its overflow
/// branches stay Open (`SATD-artemis-message-text`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MessagePart {
    /// Base text drawn on the line.
    pub base: String,
    /// Ruby annotation; `None` for a plain run.
    pub ruby: Option<String>,
}

/// The text of one message container, in `print` order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MessageText {
    parts: Vec<MessagePart>,
}

impl MessageText {
    /// One part per plain run or ruby block, in print order.
    pub fn parts(&self) -> &[MessagePart] {
        &self.parts
    }

    /// The base text as the native text layer would draw it.
    pub fn text(&self) -> String {
        self.parts.iter().map(|part| part.base.as_str()).collect()
    }

    fn is_empty(&self) -> bool {
        self.parts.is_empty()
    }

    fn push_plain(&mut self, data: &str) {
        match self.parts.last_mut() {
            Some(last) if last.ruby.is_none() => last.base.push_str(data),
            _ => self.parts.push(MessagePart {
                base: data.to_string(),
                ruby: None,
            }),
        }
    }

    fn push_ruby(&mut self, base: String, ruby: String) {
        self.parts.push(MessagePart {
            base,
            ruby: Some(ruby),
        });
    }
}

/// An open `ruby text=` block: the native buffers `[engine+0x3574]` (base
/// text of the current print run) and `[engine+0x358c]` (ruby text).
#[derive(Clone, Debug)]
struct OpenRuby {
    base: String,
    ruby: String,
}

/// One raw property sheet: the `lyprop` layer sheet or the current message
/// container's `font` record.
///
/// Values stay the bytes the script passed; consumers parse only the fields
/// with a shared destination (`lyprop alpha` → sprite tint). The rest stay as
/// parsed state until a shared transform/text surface exists
/// (SATD-artemis-layer-and-tween, SATD-artemis-message-text).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PropertySheet {
    values: BTreeMap<String, String>,
}

impl PropertySheet {
    pub fn get(&self, name: &str) -> Option<&str> {
        self.values.get(name).map(String::as_str)
    }

    pub fn values(&self) -> &BTreeMap<String, String> {
        &self.values
    }
}

/// One `seton*` registration record (handler 0x1708b0).
///
/// The native body dispatches on the tag name string, stores the callback's
/// `file`/`label` (at `[engine+0xab0]` and the script-call queue built by
/// `0x1510c0`) and per-event selectors (`key` for `push`, `id` for the
/// layer/tween events, `button` for the window buttons). The pump that fires a
/// record hands the *tag it was registered with* back to the script: the
/// framework's `setonpush` writer folds `handler="calllua"`,
/// `function="setonpush_calllua"`, `key`/`adv`/`ui`/`btn` into one table
/// (`system/adv/keyconfig.lua:382-391`), and `setonpush_calllua` reads those
/// fields off the parameter it receives (`keyconfig.lua:85-95`), so the record
/// keeps the whole attribute sheet.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CallbackRecord {
    /// `file` attribute: the script the native callback would queue.
    pub file: Option<String>,
    /// `label` attribute.
    pub label: Option<String>,
    /// `key` selector (`setonpush`).
    pub key: Option<i64>,
    /// `id` selector (layer/tween events).
    pub id: Option<i64>,
    /// `button` selector (`setonwindowbutton`).
    pub button: Option<i64>,
    /// `penetration` flag (click/rollover/rollout/drag family).
    pub penetration: bool,
    /// `keyrepeat` flag (`setonpush`).
    pub key_repeat: bool,
    /// The registered tag's attribute sheet, in script order.
    pub attrs: Vec<(String, Option<Vec<u8>>)>,
}

/// One `lyevent` registration: which Lua function one layer event names.
///
/// `lyevent` is the layer form of the `seton*` family: `csvbtn3`
/// (`system/ui/button.lua:100`) writes one per button layer with
/// `click`/`over`/`out` naming framework handlers, and the native handler
/// (RVA 0x16a460) maps `type` through the six names at RVA 0x3deb54..0x3deb80
/// — `click`, `rollover`, `rollout`, `dragin`, `drag`, `dragout` — exactly the
/// six [`host_map::NativeEvent`] layer variants. The handler publishes the
/// event on the layer object's vtable `+0x80` (0x16a9b7) with the tag copy as
/// its payload; the hit pump reads that copy back and redispatches it as the
/// `calllua` its `handler` field names (see [`Machine::pump_input`]), so the
/// record keeps the whole sheet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LayerEvent {
    /// Value: the Lua function the event names.
    pub handler: String,
    /// `penetration` attribute: whether the layer also reports the event when
    /// a layer above it is hit.
    pub penetration: bool,
    /// The registered tag's attribute sheet, in script order.
    pub attrs: Vec<(String, Option<Vec<u8>>)>,
}

/// The six `lyevent` attribute names and the event each selects.
const LAYER_EVENT_ATTRIBUTES: [(&str, host_map::NativeEvent); 6] = [
    ("click", host_map::NativeEvent::Click),
    ("rollover", host_map::NativeEvent::Rollover),
    ("rollout", host_map::NativeEvent::Rollout),
    ("dragin", host_map::NativeEvent::DragIn),
    ("drag", host_map::NativeEvent::Drag),
    ("dragout", host_map::NativeEvent::DragOut),
];

/// The six layer properties a `lytween` animates (handler RVA 0x16c600).
///
/// The body compares `param`'s value against these six literals — `alpha`
/// 0x7d8060, `left` 0x7d8008, `top` 0x7d8010, `xscale` 0x7d8110, `yscale`
/// 0x7d8118 and `rotate` 0x7d8068 — and folds each into the same property
/// names `lyprop` writes, which is why the animation result is published
/// through the `lyprop` sheet (the completion synthesises one, literal
/// `lyprop` at 0x16e969).
const TWEEN_PARAMS: [&str; 6] = ["alpha", "left", "top", "xscale", "yscale", "rotate"];

/// The attributes a `lytween` record is dispatched with.
///
/// The handler reads one folded triple — `param` naming a [`TWEEN_PARAMS`]
/// property, `from` and `to` its endpoints — and this list is that triple plus
/// the keys the framework's own wrapper passes through. `tween_loop`
/// (`system/adv/image.lua:494-513`) copies the caller's table, writes
/// `param`/`from`/`to` into the copy and dispatches it, so the property the
/// caller wrote stays in the tag: the retail title's records are
/// `systween id="500.4.1" alpha="0,255" time="500"` (`ui.asb`, items 267-271)
/// and reach the handler as `alpha="0,255"` **and** `param="alpha"
/// from="0" to="255"`. The source key is accepted as transport, the same way
/// the `lyevent` row accepts the wrapper's sibling keys; `zoom` is the one
/// caller key with no [`TWEEN_PARAMS`] spelling — the wrapper turns it into two
/// tags, `xscale` then `yscale` (`system/adv/image.lua:486-488`).
///
/// `handler`, `file`, `label` and `function` are the completion callback the
/// native body captures: 0x16e828..0x16e8a6 checks whether any of `file`
/// (0x3d8a68), `label` (0x3de200) or `handler` (0x3de208) is present, stores
/// the answer in the flag byte `[ebp-0xb1]` (0 at 0x16e89b, 1 at 0x16e8a6)
/// and, when set, builds the deferred command object
/// (`0x589b10` → `0x589d10` → `0x57fad0` at 0x16e8eb..0x16e920). The
/// framework's wrapper spells them `handler='calllua'`,
/// `["function"]='notify_wait'`, `sys=true`
/// (`system/adv/system.lua:205,217`), and its `call_lua` helper is the same
/// tag shape (`system/adv/system.lua:221-226`), so the `handler` value is the
/// tag name the completion dispatches and the rest are that tag's own keys.
const TWEEN_ATTRIBUTES: &[&str] = &[
    "id", "param", "from", "to", "time", "msec", "delay", "ease", "sys", "event", "x", "y",
    "alpha", "rotate", "xscale", "yscale", "zoom", "handler", "file", "label", "function",
];

/// The easing curves a tween can select.
///
/// The handler reads `ease` (0x7de594) and compares its value against thirty
/// literals at 0x3de59c..0x3de76c (`easein_quad` … `easeinout_bounce`); an
/// absent `ease` takes the zero index, i.e. no shaping. Only the two curves
/// this build can state are modelled: no `ease`/`ease="none"` (linear) and
/// `easeout_quad`, which is what the framework's own wrapper substitutes when
/// the caller omits `ease` (`system/adv/image.lua:493-495`) and what
/// `title_windows`' `ease="out"` becomes there. The other twenty-eight names
/// fail by name (`SATD-artemis-tween-easing`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TweenEase {
    /// No shaping: the value moves linearly between `from` and `to`.
    Linear,
    /// `1 - (1 - t)^2`: the quadratic ease-out the framework names.
    OutQuad,
}

impl TweenEase {
    fn apply(self, progress: f64) -> f64 {
        match self {
            TweenEase::Linear => progress,
            TweenEase::OutQuad => 1. - (1. - progress) * (1. - progress),
        }
    }
}

/// One running `lytween` animation (handler RVA 0x16c600).
///
/// The native record sits on the layer node and is advanced by the frame
/// registration list the tick walks at `0x14f644`; `lytweendel` (0x16eb50)
/// removes the records of one layer id. `time`/`msec` are the duration in
/// milliseconds (`time` 0x7de434 is read first, `msec` 0x7de780 is the
/// alternative key of the same value), `delay` 0x7de778 postpones the start,
/// and `from` 0x7debd0 / `to` 0x7dea64 are read with `atof` (0x6c879f) while
/// `time` and `delay` go through `atoi` (0x6cbcef).
#[derive(Clone, Debug, PartialEq)]
struct Tween {
    /// Layer id the animation writes (`id`, 0x7de38c, resolved through the
    /// same tree walk `lyprop` uses).
    id: String,
    /// One of [`TWEEN_PARAMS`].
    param: String,
    /// Start value (`from`).
    from: f64,
    /// End value (`to`).
    to: f64,
    /// Engine clock when the tag ran.
    start: u64,
    /// Milliseconds to wait before the first step (`delay`).
    delay: u64,
    /// Milliseconds the interpolation spans (`time`/`msec`).
    time: u64,
    /// Shaping curve (`ease`).
    ease: TweenEase,
    /// The command the native completion dispatches, if the record carried a
    /// `handler` (see [`TWEEN_ATTRIBUTES`]).
    completion: Option<TweenCompletion>,
}

/// The deferred tag one `lytween` record dispatches when it finishes.
///
/// The native body captures a command object when any of `file`/`label`/
/// `handler` is present (0x16e828..0x16e920); the framework's wrapper fills it
/// with `handler='calllua'` and `["function"]=<body>`
/// (`system/adv/system.lua:205,217`). The adapter keeps the handler as the
/// dispatched tag name and the callback keys as its attributes, so the run
/// goes through the same dispatcher every other tag uses.
#[derive(Clone, Debug, PartialEq, Eq)]
struct TweenCompletion {
    /// The tag name (`handler`).
    handler: String,
    /// The keys that belong to the dispatched tag: `file`, `label`,
    /// `function` and `sys`.
    attrs: Vec<(String, Option<Vec<u8>>)>,
}

impl Tween {
    /// The value the animation holds at `now`, and whether it finished.
    fn sample(&self, now: u64) -> (f64, bool) {
        let elapsed = now.saturating_sub(self.start);
        if elapsed < self.delay {
            return (self.from, false);
        }
        if self.time == 0 {
            return (self.to, true);
        }
        let progress = ((elapsed - self.delay) as f64 / self.time as f64).min(1.);
        let value = self.from + (self.to - self.from) * self.ease.apply(progress);
        (value, progress >= 1.)
    }

    /// The property text the tween publishes for one sampled value.
    ///
    /// `alpha` stays an integer inside 0..=255 because that is the range the
    /// retained `Sprite` tint consumes (`lyprop` divides by 255.0 at
    /// 0x85be00); the geometry fields keep three decimals, the sheet stores
    /// them verbatim until a shared transform exists.
    fn publish(&self, value: f64) -> String {
        match self.param.as_str() {
            "alpha" => format!("{}", value.round().clamp(0., 255.) as i64),
            "left" | "top" => format!("{}", value.round() as i64),
            _ => {
                let text = format!("{value:.3}");
                text.trim_end_matches('0').trim_end_matches('.').to_string()
            }
        }
    }
}

/// The shared input bits the pump reads directly.
///
/// A key press is looked up through [`host_map::KEY_BINDINGS`], the key
/// code ↔ shared button table established from `csv_windows.tbl`'s
/// `advkey.def`; the pointer press is the one bit with no `setonpush` record
/// behind it, because the layer family is dispatched by `lyevent` instead.
const POINTER_BUTTON: u64 = buttons::MOUSE_LEFT;

/// Boot-path flag state written by the native mode tags.
///
/// Each field names the engine cell the handler writes (`docs/native-api/
/// artemis.md`): `alreadyread` `[engine+0xaa8]`, `writebacklog`
/// `[engine+0x35c8]`, `backlog` `[engine+0x35c9]`/`+0x35ca`, `hide`
/// `[engine+0x35a4]`/`+0x35a8`, `skip` `[engine+0x3430]`, `rclick`
/// `[engine+0xb93]`/`+0xb94`, `keyconfig` `[engine+0x40]`. The consumers
/// (message text, backlog drawing, input pump) are not modelled; the tag
/// contracts store the fields.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TagFlags {
    /// `alreadyread mode=` (`mode != "0"`).
    pub already_read: bool,
    /// `writebacklog mode=`.
    pub write_backlog: bool,
    /// `backlog` fields.
    pub backlog: BacklogOptions,
    /// `hide` fields.
    pub hide: HideOptions,
    /// `automode` fields.
    pub automode: AutomodeOptions,
    /// `skip` fields.
    pub skip: SkipOptions,
    /// `rclick` fields.
    pub rclick: RclickOptions,
    /// `mouse` fields.
    pub mouse: MouseOptions,
    /// `keyconfig` role → key codes (`role=` atoi, `keys=` comma list).
    pub key_config: BTreeMap<i64, Vec<i64>>,
    /// The native `autosave` mode cell `[engine+0xbb4]` (0/1/2).
    pub autosave_mode: i64,
}

/// `backlog` tag fields (handler 0x166030).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BacklogOptions {
    pub allowed: bool,
    pub include_font: bool,
    /// `messagelayer` value.
    pub message_layer: Option<String>,
    /// `layer` value.
    pub layer: Option<String>,
    /// `hide` comma list.
    pub hide: Vec<String>,
    /// `clear` flag.
    pub clear: bool,
}

/// `hide` tag fields (handler 0x165cf0).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HideOptions {
    pub allowed: bool,
    /// `window` comma list: the window buttons the script allows.
    pub window: Vec<String>,
}

/// `automode` tag fields (handler 0x165420).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AutomodeOptions {
    pub allowed: bool,
    /// `exec command="automode"` runtime switch (`0x145d20`).
    pub engaged: bool,
    pub layer: Option<String>,
    pub stop_by_click: bool,
    pub stop_by_stop: bool,
    /// `syncse` comma list.
    pub sync_se: Vec<String>,
}

/// `skip` tag fields (handler 0x165a20).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SkipOptions {
    pub allowed: bool,
    /// `exec command="skip"` runtime switch.
    pub engaged: bool,
    pub unread: bool,
}

/// `rclick` tag fields (handler 0x15a290).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RclickOptions {
    pub allowed: bool,
    pub file: Option<String>,
}

/// `mouse` tag fields (handler 0x159db0).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MouseOptions {
    /// Last `left`/`top` pair the native window vtable `+0x70` warped to.
    pub x: Option<i64>,
    pub y: Option<i64>,
    pub hide: bool,
    /// `autohide` timeout in the native unit (milliseconds).
    pub autohide: i64,
}

/// One message-container layout spec written by `prohibit`/`indent`/
/// `wordparts` (handlers 0x1605b0/0x160bf0/0x1615c0), keyed by the current
/// container id `[engine+0x3450]` like the `scetween` maps. The text-layer
/// consumer stays Open with the rest of the message layout.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MessageLayoutSpec {
    /// `prohibit head=` (punctuation that may not start a line).
    pub prohibit_head: Option<String>,
    /// `prohibit foot=`.
    pub prohibit_foot: Option<String>,
    /// `indent pair=`.
    pub indent_pair: Option<String>,
    /// `indent nest=`.
    pub indent_nest: Option<String>,
    /// `indent logicalrange=`.
    pub indent_logical_range: Option<String>,
    /// `indent range=`.
    pub indent_range: Option<String>,
    /// `wordparts parts=`.
    pub word_parts: Option<String>,
}

/// `glyph` tag fields (handler RVA 0x164000), one record per message
/// container.
///
/// The native handler stores the record in the map at `[engine+0x35dc]`, keyed
/// by the current container selection `[engine+0x3450]` (the same string
/// `chgmsg` keeps), and reads exactly seven literals: `layer` (0x7de98c),
/// `left` (0x7d8008), `top` (0x7d8010), `rplayer` (0x7de994), `rpleft`
/// (0x7de99c), `rptop` (0x7de9a4) and `homing` (0x7de9ac). It draws nothing
/// itself: the record is the state a per-frame path reads to place the
/// pointer glyph and its rollover target. That tick is not established, so
/// the record is the whole contract here.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GlyphRecord {
    /// `layer` was present on the last call (`[record+5]`); `glyph` without
    /// `layer` is the framework's `glyph_del` and clears it
    /// (`system/extend/adv_mw.lua:187,200`).
    pub enabled: bool,
    /// `layer` attribute copied into the record (`[record+8]`).
    pub layer: String,
    /// `left`/`top`: `atoi` (0x6cbcef) target of the pointer glyph.
    pub left: Option<i32>,
    pub top: Option<i32>,
    /// `rplayer`: the rollover layer the glyph homes to.
    pub rplayer: Option<String>,
    /// `rpleft`/`rptop`: that layer's `atoi` target.
    pub rpleft: Option<i32>,
    pub rptop: Option<i32>,
    /// `homing`: the native compares the string against the literal `"0"`
    /// (0x164952) and stores `value != "0"` (`[record+4]`); `init.glyph`'s
    /// third slot is `0` (`system/csv_windows.tbl:72`).
    pub homing: bool,
}

/// One frame of a native `anime` timeline.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AnimationFrame {
    /// `file` of the frame. The linked form of the framework wrapper
    /// (`system/adv/image.lua:106-127`) sends a different file per frame; the
    /// message-window form (`system/extend/adv_mw.lua:187-194`) repeats one.
    pub file: String,
    /// `time` in milliseconds, `atoi` (0x6cbcef). `init` contributes the
    /// frame at 0; `add` carries the caller's value.
    pub time_ms: u64,
    /// `mask` read by the same file block (`0x3dd65c`, `0x16f7f2`/`0x16f85d`)
    /// and handed to the texture builder, so it belongs to the frame. No
    /// shipped caller sends it; the value travels untouched.
    pub mask: Option<String>,
}

/// One `anime` timeline (handler RVA 0x16f560), keyed by `id`.
///
/// The handler is a texture-and-frame builder: `mode="init"` opens `file` and
/// creates the record (`loop` counted, `mask` applied), `mode="add"` opens its
/// own `file` and appends a frame at `time`, and `mode="end"` stores the total
/// `time`. Both `add` and `end` look the record up by `id` first and log
/// `0x3dd808` when it is absent; an unknown `mode` logs `0x3dd834`. The body
/// draws nothing, and the per-frame path that would sample the timeline and
/// draw the frame is not located, so the timeline is the whole contract here
/// (`SATD-artemis-animation-timeline`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Animation {
    /// `file` of the `init` call.
    pub file: String,
    /// `loop` from `init` through `atoi`; absent is the empty string, i.e. 0.
    /// The framework sends `-1` for a looping animation.
    pub loop_count: i64,
    /// Frames in arrival order; the `init` frame is the one at 0 ms.
    pub frames: Vec<AnimationFrame>,
    /// `mode="end"`'s `time`, i.e. the timeline length; `None` until the end
    /// call arrives.
    pub finish_ms: Option<u64>,
}

/// Worker preparation stage of one audio request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    Resource,
    Voice,
}

/// Where a dispatched tag came from.
///
/// The two streams answer the six dual names differently: a stream tag is the
/// game framework's own command and passes the `tags.<name>` filter first, a
/// queued tag is a native request the Lua side already decided to issue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Origin {
    Stream,
    Queue,
}

#[derive(Clone, Debug)]
struct PendingAudio {
    channel: u32,
    ticket: u64,
    stage: Stage,
    parameters: AudioParameters,
    /// A `span` that arrived before this entry's voice was live: the shared
    /// `SetPan` is a no-op without a playing voice, so it is submitted once the
    /// publication is ready, matching the native play-then-pan order.
    deferred_pan: Option<(f32, f32)>,
    /// A `sfade`/`sefade` that arrived before this entry's play was live: the
    /// shared `FadeGain` needs a voice to ramp, so it is submitted once the
    /// publication lands, after the play.
    deferred_gain: Option<(f32, f32)>,
    /// The prepared resource the play was handed off from. The shared table
    /// admits 256 handles per client and keeps each until released; a live
    /// playback keeps its own lease after the handle goes, so the handle is
    /// dropped once the publication lands (the BGI precedent).
    resource: Option<crysirror_core::service::AudioResourceHandle>,
}

/// One font job still on the shared font worker.
///
/// `fontinit` starts a job and the message draw resolves its binding from
/// [`Machine::fonts`] once [`Machine::poll_fonts`] reads the receipt.
#[derive(Clone)]
struct PendingFont {
    job: FontJob,
    /// The binding name the job was started under: the `fontinit` tag's
    /// `name` (else its `file`), or the face path a message draw opened.
    alias: String,
    /// The job was started by a text draw from a container face that is a
    /// pack path, not by `fontinit`. A draw that outruns a `fontinit` binding
    /// keeps naming that binding as loading; a draw that outruns its own
    /// face job defers the publication instead.
    face: bool,
}

/// One message-text publication a draw left for the frame whose
/// `poll_fonts` can hand back the face.
struct DeferredText {
    /// The tag that drew the text, for the retry's error locations.
    tag: Tag,
    /// The message container the text belongs to.
    container: String,
}

/// One `var system="unixtime"` answer still on the host clock worker.
///
/// The native body (0x17a88f) reads the CRT clock and writes the decimal
/// seconds before it returns. The host serves civil time on a worker, so the
/// tag leaves this record behind and the stream is held until the answer
/// lands; [`Machine::poll_pending_variable`] writes it, so the value exists
/// before any later stream item runs.
struct PendingVariable {
    /// The `name` attribute the answer is stored under.
    name: String,
    /// The tag's source location, for a failed sample.
    origin: String,
    query: Box<dyn CivilTimeQuery>,
}

/// One `scetween` transition track (`mode="add"`).
///
/// The native handler parses the spec and stores it in the list selected by
/// `type`; the draw path that plays it is not established, so these parsed
/// fields are the whole contract ([`host_map::SCETWEEN_HANDLER`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SceneTween {
    /// `param` slot (handler comparisons at RVA 0x15e9b2..0x15ef87).
    pub param: SceneTweenParam,
    /// `entire` prefix of `param`: the whole message window instead of one
    /// layer (`entireleft` 0x7de574 .. `entirerotate` 0x7d8050).
    pub entire: bool,
    /// `ease` name in [`host_map::SCETWEEN_EASES`] order.
    pub ease: &'static str,
    /// `diff` (`atof` 0x6c879f) normalized as the handler does: `alpha`
    /// divides by 255.0, `xscale`/`yscale` by 100.0 (0x85be00/0x85bde4).
    pub diff: f32,
    /// `time` milliseconds, falling back to `msec` (`atoi` 0x6cbcef);
    /// absent parses 0.
    pub time: i32,
    /// `delay` milliseconds; absent parses 0.
    pub delay: i32,
    /// `randomdelay`: false when absent or `"0"`, true otherwise.
    pub random_delay: bool,
}

/// `param` slot of one [`SceneTween`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SceneTweenParam {
    /// `param="left"` (0x7d8008).
    Left,
    /// `param="top"` (0x7d8010).
    Top,
    /// `param="alpha"` (0x7d8060).
    Alpha,
    /// `param="xscale"` (0x7d8110).
    XScale,
    /// `param="yscale"` (0x7d8118).
    YScale,
    /// `param="rotate"` (0x7d8068).
    Rotate,
    /// An unlisted `param` (or none): the handler keeps its default slot 6.
    Unknown,
}

/// Transition tracks of one message container: the native maps at
/// `[engine+0x3550]`..`[engine+0x3568]`, keyed by the container id.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MessageTransitions {
    /// `type="in"` (`[engine+0x3550]`).
    pub enter: Vec<SceneTween>,
    /// `type="out"` (`[engine+0x3558]`).
    pub exit: Vec<SceneTween>,
    /// `type="show"` (`[engine+0x3560]`).
    pub show: Vec<SceneTween>,
    /// `type="hide"` (`[engine+0x3568]`).
    pub hide: Vec<SceneTween>,
}

/// Backlog transition tracks the handler keeps on the renderer
/// (`[[engine+0x6c]+0x2bc]`..`+0x2e0`), outside the per-container maps.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BacklogTransitions {
    /// `type="backlog_down_in"`.
    pub down_in: Vec<SceneTween>,
    /// `type="backlog_down_out"`.
    pub down_out: Vec<SceneTween>,
    /// `type="backlog_up_in"`.
    pub up_in: Vec<SceneTween>,
    /// `type="backlog_up_out"`.
    pub up_out: Vec<SceneTween>,
}

/// The list one `scetween` tag selects by its `type` (`mode="init"` clears it,
/// `mode="add"` appends to it).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TransitionList {
    Enter,
    Exit,
    Show,
    Hide,
    DownIn,
    DownOut,
    UpIn,
    UpOut,
}

impl TransitionList {
    /// The eight `type` names the handler compares (0x15e3dc..0x15e878 for the
    /// container lists, 0x1600ce..0x1604f9 for the renderer lists).
    fn from_type(name: &str) -> Option<Self> {
        Some(match name {
            "in" => Self::Enter,
            "out" => Self::Exit,
            "show" => Self::Show,
            "hide" => Self::Hide,
            "backlog_down_in" => Self::DownIn,
            "backlog_down_out" => Self::DownOut,
            "backlog_up_in" => Self::UpIn,
            "backlog_up_out" => Self::UpOut,
            _ => return None,
        })
    }
}

/// Splits the `entire` prefix off one `param` and maps the base name
/// (`left` 0x7d8008 .. `rotate` 0x7d8068; `entireleft` 0x7de574 ..
/// `entirerotate` 0x7d8050).
fn scene_tween_param(raw: &str) -> (SceneTweenParam, bool) {
    const BASE: [&str; 6] = ["left", "top", "alpha", "xscale", "yscale", "rotate"];
    let (name, entire) = match raw.strip_prefix("entire") {
        Some(rest) if BASE.contains(&rest) => (rest, true),
        _ => (raw, false),
    };
    let param = match name {
        "left" => SceneTweenParam::Left,
        "top" => SceneTweenParam::Top,
        "alpha" => SceneTweenParam::Alpha,
        "xscale" => SceneTweenParam::XScale,
        "yscale" => SceneTweenParam::YScale,
        "rotate" => SceneTweenParam::Rotate,
        _ => SceneTweenParam::Unknown,
    };
    (param, entire)
}

/// `atoi` (0x6cbcef): leading whitespace and sign, then decimal digits; no
/// digits yields 0 and trailing bytes are ignored.
fn atoi(raw: &str) -> i32 {
    let raw = raw.trim_start();
    let (negative, digits) = match raw.as_bytes().first() {
        Some(b'-') => (true, &raw[1..]),
        Some(b'+') => (false, &raw[1..]),
        _ => (false, raw),
    };
    let end = digits
        .bytes()
        .position(|byte| !byte.is_ascii_digit())
        .unwrap_or(digits.len());
    let value = digits[..end].parse::<i64>().unwrap_or(0);
    let value = if negative { -value } else { value };
    value.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}

/// The `lyprop` attribute vocabulary (handler RVA 0x168e50).
///
/// Three groups feed it: the literals the handler compares in its property
/// section (`shadertexture` 0x7dea94, `clickablethreshold` 0x7deaa4,
/// `draggable` 0x7deab8, `dragarea` 0x7deac4, `intermediate_render`
/// 0x7dead0, `intermediate_render_mask` 0x7deae4, `alpha` 0x7d8060,
/// `file` 0x7d8a68, `id` 0x7de38c); the layer/text property name table at
/// `0x7d698c`–`0x7d6d84` (the `,left,`…`,layermode,` patterns and their
/// bare names); and the names the Lua framework queues into the same sheet
/// although the binary has no literal for them — `x`/`y` (aliases `lyc2`
/// folds into `left`/`top`, `system/adv/image.lua:439-440`), `zoom`
/// (`image.lua:441-442` also folds it into `xscale`/`yscale`; the string
/// does not occur anywhere in the executable), `anchorx`/`anchory`
/// (`image.lua:61-62,131,183`); and `clip`, which sits in the layer name
/// block at VA 0x7df630–0x7df6b0 (`anchorx,anchory,reversex,reversey,clip,
/// grayscale,colormultiply,shader,…`) and which `csvbtn3`/`btn_over`/
/// `btn_out`/`setBtnStat` queue onto a button layer's sheet
/// (`system/ui/button.lua`, `clip=` on every state switch). `eq`, which every `lyc2` call also carries,
/// is exempted for every tag at the queue seam (`Tag::only`) because no
/// native handler has a literal for it. A name outside these groups still
/// fails by name: the adapter does not silently drop fields it has not
/// established, even though the native lookup would.
const LYPROP_ATTRIBUTES: &[&str] = &[
    "id",
    "file",
    "shadertexture",
    "clickablethreshold",
    "draggable",
    "dragarea",
    "intermediate_render",
    "intermediate_render_mask",
    "alpha",
    "negative",
    "grayscale",
    "colormultiply",
    "left",
    "top",
    "width",
    "height",
    "entirealpha",
    "entireanchorx",
    "entireanchory",
    "entirerotate",
    "rotate",
    "size",
    "shadow",
    "outline",
    "rubysize",
    "rubyshadow",
    "rubyoutline",
    "spacetop",
    "spacemiddle",
    "spacebottom",
    "kerning",
    "rubykerning",
    "overflow",
    "entirexscale",
    "entireyscale",
    "xscale",
    "yscale",
    "color",
    "shadowcolor",
    "outlinecolor",
    "face",
    "rubyface",
    "anchorcenter",
    "visible",
    "vertical",
    "hung",
    "layermode",
    "align",
    "style",
    "x",
    "y",
    "zoom",
    "anchorx",
    "anchory",
    "clip",
];

/// The leading integer of a native layer id path (`1.80.mw.adv` → 1,
/// `500.100` → 500, `-273` → -273), via the engine `atoi` (0x6cbcef) on the
/// first component. `None` when the first component is not integer-led
/// (`basefont.font01`, `znotify`), whose native draw order is not established
/// (`SATD-artemis-layer-path`).
fn leading_index(id: &str) -> Option<i32> {
    let head = id.split('.').next().unwrap_or_default();
    let first = head.as_bytes().first()?;
    if !(first.is_ascii_digit() || *first == b'-' || *first == b'+') {
        return None;
    }
    Some(atoi(head))
}

/// One record colour: the framework writes `color="0xRRGGBB"` in the
/// `system/csv_windows.tbl` font records (`system/init.lua` copies the record
/// into the `font` tag unchanged).
fn text_color(raw: &str) -> Option<[u8; 3]> {
    let raw = raw.trim();
    let hex = raw
        .strip_prefix("0x")
        .or_else(|| raw.strip_prefix("0X"))
        .unwrap_or(raw);
    if hex.len() != 6 {
        return None;
    }
    let value = u32::from_str_radix(hex, 16).ok()?;
    Some([(value >> 16) as u8, (value >> 8) as u8, value as u8])
}

/// `atof` (0x6c879f): the longest leading decimal prefix, else 0.
fn atof(raw: &str) -> f32 {
    let raw = raw.trim_start();
    let mut end = raw.len();
    while end > 0 {
        if raw.is_char_boundary(end)
            && let Ok(value) = raw[..end].parse::<f64>()
        {
            return value as f32;
        }
        end -= 1;
    }
    0.0
}

/// One engaged `wait` predicate (handler 0x15c480) whose completion the step
/// boundary models. The native tick (0x1507d4) clears the wait status once
/// the predicate holds; the adapter keeps the clock deadline the tick
/// compares (`[engine+0xacc]`). The `video` and `scenario` predicates engage
/// the same cell with a deadline of the dispatch moment: their substrates are
/// Unsupported/Open here, so the native completion test ("not playing", "no
/// tween") holds at the first tick (`SATD-artemis-wait-predicates`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ClockWait {
    /// Absolute host clock the wait resumes at (`[engine+0xacc]`).
    deadline: u64,
}

/// What kind of screen transition a `trans` request names.
///
/// The native handler (RVA 0x172830) reads `type` first and branches on three
/// literals: `"0"` (0x7d7f1c) takes the instant path, `"1"` (0x7d7f18) builds
/// the alpha fade from the `time` attribute, `"2"` (0x7de378) builds the rule
/// transition from `rule` (0x7dec68) and `vague` (0x7ded0c).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TransitionKind {
    /// `type="0"`: the switch happens at the dispatch frame; the handler writes
    /// the deadline cell `[engine+0xacc]` from the dispatch clock (0x17295c).
    Instant,
    /// `type="1"`: the alpha fade lasting `time` milliseconds.
    Fade,
    /// `type="2"`: the rule sheet `GameDataPath\<rule>.png` (0x173380 loads it
    /// with `width`/`height` from the sheet) with the `vague` mode.
    Rule { rule: String, vague: String },
}

/// One native `trans` request, as the handler receives it.
///
/// The adapter keeps the request and yields the transition's own window; the
/// pixel transition itself needs a shared transition surface the workspace
/// does not have yet (`SATD-artemis-screen-transition`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Transition {
    kind: TransitionKind,
    /// `time` attribute as the native `atoi` (0x2cbcef) answered it; 0 when the
    /// attribute is absent on the forms that never read it.
    time: i64,
    /// `input` attribute through `atoi`, for the record: the handler itself
    /// compares the text (`"0"` at 0x7d7f1c, `"2"` at 0x7de378) and never reads
    /// it as a number. 0 when absent.
    input: i64,
}

impl Transition {
    /// Which transition form the request names.
    pub fn kind(&self) -> &TransitionKind {
        &self.kind
    }

    /// The `time` attribute in milliseconds.
    pub fn time(&self) -> i64 {
        self.time
    }

    /// The `input` attribute.
    pub fn input(&self) -> i64 {
        self.input
    }
}

/// The native Artemis machine.
///
/// The Lua side is [`Bindings`], the crate's one `CLua` host: Lua host calls
/// never reach the device services directly; they read the step's input and
/// clock, or enqueue tags, and every capability effect happens here in `step`,
/// where the caller's `HostServices` is borrowed.
pub struct Machine {
    pack: Arc<Pack>,
    client: ClientId,
    boot: Boot,
    lua: Lua,
    bindings: Bindings,
    frames: Vec<Frame>,
    /// Native layer nodes keyed by the exact `id` string (the native tree
    /// key). `handle` on the node is the shared scene handle.
    layers: BTreeMap<String, Layer>,
    /// Second keys one node answers to (`lyrename`, handler RVA 0x168000):
    /// the native tree inserts the *same* node under `to` (0x1681fc, the insert
    /// `lyc` uses) and leaves its own `id` alone, so the alias key resolves to
    /// the node key recorded here.
    layer_aliases: BTreeMap<String, String>,
    /// Layer image names the pack does not hold, as `lyc` resolved them
    /// (`image/bg/white` for the retail `game_start` mask). The native
    /// handler builds the layer without testing the entry, so the node stays
    /// image-less; the names are kept for diagnostics instead of failing the
    /// script (`SATD-artemis-image-pack-paths`).
    image_misses: BTreeSet<String>,
    /// Next adapter-allocated scene handle for a path-keyed node. Integer ids
    /// keep their `atoi` bits; the allocator starts in the negative half so
    /// the sample's small positive ids cannot collide.
    next_layer_handle: u32,
    /// Next adapter draw order for a path id without a leading integer.
    next_layer_z: i32,
    /// The open `ruby text=` block, if any (native `[engine+0x3570]`).
    ruby: Option<OpenRuby>,
    /// The current native message-container id (`[engine+0x3450]`) and the
    /// stack `chgmsg`/`/chgmsg` keep at `[engine+0x3468]`..`[engine+0x3478]`.
    /// The id is also published as the native variable
    /// `s.current_message_layer`; the two are separate in the original too,
    /// since a script can write the variable without moving the selection.
    message_layer: Option<String>,
    message_layers: Vec<String>,
    /// Per-container draw mode the native `layered` attribute adjusts
    /// (`0x5dca30`: `layered="0"` -> -1, any other value -> +1, absent -> 0).
    message_layer_modes: BTreeMap<String, i32>,
    /// `scetween` tracks per message-container id (`[engine+0x3550]`..`+0x3568`).
    message_transitions: BTreeMap<String, MessageTransitions>,
    /// Renderer backlog `scetween` tracks (`[[engine+0x6c]+0x2bc]`..`+0x2e0`).
    backlog_transitions: BacklogTransitions,
    /// Layout specs per message-container id (`prohibit`/`indent`/`wordparts`).
    message_layouts: BTreeMap<String, MessageLayoutSpec>,
    /// `glyph` records per message-container id (`[engine+0x35dc]` keyed by
    /// the selection `[engine+0x3450]`, handler RVA 0x164000).
    glyphs: BTreeMap<String, GlyphRecord>,
    /// `anime` timelines keyed by the tag's own `id` (handler RVA 0x16f560).
    animations: BTreeMap<String, Animation>,
    /// Boot-path flag state written by the native mode tags.
    flags: TagFlags,
    /// One record per `seton*` registration, keyed by event and its selector.
    callbacks: BTreeMap<(host_map::NativeEvent, i64), CallbackRecord>,
    /// One record per `lyevent` registration, keyed by event and the layer id
    /// the event names. The id is the layer tree key, not its leading integer:
    /// `csvbtn3` registers `500.bt.2`, `500.bt.3`, … which share a prefix.
    layer_events: BTreeMap<(host_map::NativeEvent, String), LayerEvent>,
    /// Property sheets `lyprop` received for an id the flat layer map holds no
    /// node for. The native tree keys a path, and a parent named by a child's
    /// path exists there — `lydel id="500"` erases the whole `500` subtree
    /// (`ui.asb` item 237), and `lyprop id="500" visible="0"` toggles it
    /// (item 281) — while this adapter keys nodes by the exact `lyc` string.
    /// `csvbtn3` places a button by tagging `lyprop` on the parent
    /// (`500.bt.2 left=339 top=628`, `system/ui/button.lua:63`) whose only
    /// child is the image (`500.bt.2.0`), so the sheet is kept here and read
    /// back as the ancestor origin of a hit rectangle
    /// (`SATD-artemis-layer-path`).
    detached_sheets: BTreeMap<String, PropertySheet>,
    /// Message-container records that outlived their layer node.
    ///
    /// The native container records live in engine-level maps keyed by the
    /// current container id (`[engine+0x3550]..+0x3568`, key `[engine+0x3450]`)
    /// beside the layer tree; `lydel` (0x167e80) only walks the tree
    /// (0x1dc890). The framework depends on that split: `notify`
    /// (`system/adv/system.lua:189-216`) sets `znotify`'s font through
    /// `set_textfont`, which runs once per name/id (`system/init.lua:429-436`),
    /// and deletes the layer at the end of every notification — the next
    /// notification prints again with no `font` tag, so the record carrying
    /// `face`/`size`/… must still be there. The adapter stores the record on
    /// the layer, so `lydel` parks the sheet here and `ensure_layer` restores
    /// it; the text buffer belongs to the drawable node and starts empty.
    text_container_records: BTreeMap<String, PropertySheet>,
    /// Running layer animations (`lytween`), advanced once per frame.
    tweens: Vec<Tween>,
    /// The native tween set `[engine+0x3608]` is open (`tweenset`, handler
    /// 0x16f140 allocates it, `/tweenset` at 0x16f200 destroys it). While it
    /// is open `lytween` joins the set instead of starting on the node
    /// (0x16de96 and 0x16e629 both branch on the cell and skip the node's own
    /// start call), so the records wait here until the set closes.
    tween_set: bool,
    /// `lytween` records taken while the set was open; `/tweenset` starts them
    /// together, which is the shape the two retail sites need
    /// (`system/extend/image_fg.lua:296-300` runs two `yscale` tweens on one
    /// layer between the pair, `system/adv/image.lua:522-545` runs a
    /// `複数tween` chain).
    deferred_tweens: Vec<Tween>,
    /// The message view's blank-line suppression, the one argument `rt`
    /// passes to `[engine+0x10]+0x5c` vtable `+0xd4` (handler 0x15d3a0 reads
    /// `omitblankline`, compares it with `"0"` and passes the negation).
    /// Nothing in the shared text surface consumes it yet — the native
    /// fitting/draw path is Open — so it is named state, not a silent drop.
    omit_blank_line: bool,
    /// The registered layer the pointer was over on the previous step, for
    /// the `rollout`/`rollover` pair the native pump sends on a hover change.
    hover: Option<String>,
    /// Last `caption data=` title published through the engine log; the host
    /// has no window-title surface (SATD-artemis-window-caption).
    caption: String,
    pending_audio: Vec<PendingAudio>,
    pending_fonts: Vec<PendingFont>,
    /// A `var system="unixtime"` answer the host civil clock has not produced
    /// yet (`host_map::SystemValue::UnixSeconds`).
    pending_variable: Option<PendingVariable>,
    /// `fontinit` binding name (the tag's `name`, else its `file`) → the
    /// canonical library alias the worker published for it. The message
    /// record's `face` is the binding name; the shared `TextRun` only knows
    /// the canonical alias. A container face that is a pack path instead of a
    /// binding is bound here under the path itself (`publish_message_text`).
    fonts: BTreeMap<String, String>,
    /// Message containers whose `TextRun` a draw had to leave for a later
    /// frame because its face was still on the font worker.
    deferred_text: BTreeMap<String, DeferredText>,
    /// `takess`/`savess` frame captures on the shared renderer. Their `Ready`
    /// product is a per-frame texture lease the renderer preserves while a
    /// reader holds it, so the job is polled and the product dropped as soon
    /// as it lands — abandoning the job (the old behaviour) accumulates one
    /// full-frame texture per capture until the 256 MiB cache cap trips.
    pending_captures: Vec<(&'static str, ImageJob)>,
    /// Decorative media the port ended instantly: the files of `video`
    /// tags the shared decoder cannot present (SATD-artemis-video). Sorted,
    /// one entry per file, and reported in diagnostics.
    degraded: BTreeSet<String>,
    /// Label of the executing item, used in failure locations.
    label: String,
    item_index: usize,
    /// Monotonic index of dispatched queued tags, for their failure locations.
    queued_index: usize,
    /// Host clock of the running step.
    now: u64,
    /// Frames advanced by this machine.
    frame: u64,
    /// Input of the running step.
    input: InputFrame,
    /// A click wait (`[wait]`/`[@]`) yielded `WaitForInput`; the next step
    /// leaves status 1 before the stream resumes.
    click_wait: bool,
    /// A `wait` predicate is engaged (`wait{time=…}` and its siblings); the
    /// next step resumes when the deadline has been reached and leaves the
    /// wait status 0 (the native tick 0x1507d4 clears it there).
    clock_wait: Option<ClockWait>,
    /// The last native `trans` request (`[engine+0x3604]` keeps its id).
    transition: Option<Transition>,
    /// The stream is not advancing: a `[stop]` parked it, the container ran
    /// out of items, the script stack emptied, or the engine exit ran.
    halted: bool,
    /// The native `exit` handler wrote status 14 (0x157f82). That is the one
    /// status the tick's jump table leaves the engine for (0x14f7c5); every
    /// other halt above parks the stream while the tick keeps running.
    exited: bool,
}

impl Machine {
    /// Boots from the pack's own `system.ini`.
    pub fn boot(client: ClientId, pack: Pack) -> Result<Self> {
        let boot = Boot::read(&pack)?;
        Self::boot_with(client, pack, boot)
    }

    /// Boots with an explicit configuration (the adapter's `Config`).
    ///
    /// Nothing runs here: the first [`Machine::step`] executes the stream, so
    /// two boots of the same pack yield the same first wait.
    pub fn boot_with(client: ClientId, pack: Pack, boot: Boot) -> Result<Self> {
        let bytes = pack
            .open(&boot.script)
            .with_context(|| format!("BOOT script `{}` is missing from the pack", boot.script))?;
        let frame = Self::frame(&boot.script, &bytes)?;
        let mut lua = Lua::with_dialect(Dialect::Lua51);
        let pack = Arc::new(pack);
        let source: Arc<dyn ScriptSource> = pack.clone();
        let mut bindings = Bindings::new(source)?;
        bindings.set_canvas(boot.canvas);
        // The engine seeds two identity variables of its own table: the
        // framework reads `s.engineversion` (`system/init.lua:507`) and never
        // writes it, and both appear as the first two records of the shipped
        // `savedata/system.dat` with the values the identity strings carry
        // (`Rev.3083`, container version 1003). `s.savepath`/`s.datapath` hold
        // host directory names in the sample and are not seeded here.
        bindings.set_variable("s.engineversion", "3083");
        bindings.set_variable("s.savedataversion", "1003");
        // The engine registers `pluto` as a static module next to the `CLua`
        // class (module table VA 0x89411c); the framework calls it from
        // `system/adv/fileio.lua` and boot stops at the first call without it.
        crate::pluto::install(&mut lua)?;
        Ok(Self {
            pack,
            client,
            boot,
            lua,
            bindings,
            frames: vec![frame],
            layers: BTreeMap::new(),
            layer_aliases: BTreeMap::new(),
            image_misses: BTreeSet::new(),
            next_layer_handle: 0x8000_0000,
            next_layer_z: 2_000,
            ruby: None,
            message_layer: None,
            message_layers: Vec::new(),
            message_layer_modes: BTreeMap::new(),
            message_transitions: BTreeMap::new(),
            backlog_transitions: BacklogTransitions::default(),
            message_layouts: BTreeMap::new(),
            glyphs: BTreeMap::new(),
            animations: BTreeMap::new(),
            flags: TagFlags::default(),
            callbacks: BTreeMap::new(),
            layer_events: BTreeMap::new(),
            detached_sheets: BTreeMap::new(),
            text_container_records: BTreeMap::new(),
            tweens: Vec::new(),
            tween_set: false,
            deferred_tweens: Vec::new(),
            omit_blank_line: false,
            hover: None,
            caption: String::new(),
            pending_audio: Vec::new(),
            pending_fonts: Vec::new(),
            pending_variable: None,
            fonts: BTreeMap::new(),
            deferred_text: BTreeMap::new(),
            pending_captures: Vec::new(),
            degraded: BTreeSet::new(),
            label: "first".to_string(),
            item_index: 0,
            queued_index: 0,
            now: 0,
            frame: 0,
            input: InputFrame::default(),
            click_wait: false,
            clock_wait: None,
            transition: None,
            halted: false,
            exited: false,
        })
    }

    fn frame(name: &str, bytes: &[u8]) -> Result<Frame> {
        let script = script::parse(name, bytes)?;
        let items = match script {
            Script::Tags(items) | Script::Asb(items) => items,
            Script::Lua { .. } => bail!("{name}: a tag stream is required, this is Lua source"),
        };
        let items = link_branches(name, items)?;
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

    /// The mounted pack, shared with the client asset provider the adapter
    /// mounts beside this machine.
    pub fn pack(&self) -> &Arc<Pack> {
        &self.pack
    }

    /// A Lua global of the running machine, for evidence and diagnostics.
    pub fn global(&self, name: &str) -> Value {
        self.lua.global(name)
    }

    /// The native variable table as the machine holds it (the `var` tag
    /// writes it, `reset` prunes it), published for evidence.
    pub fn variables(&self) -> &BTreeMap<String, Vec<u8>> {
        self.bindings.variables()
    }

    /// The handler registered for one `e:setEventHandler` slot, if any, for
    /// evidence and diagnostics.
    pub fn event_handler(&self, slot: EventSlot) -> Option<&str> {
        self.bindings.event_handler(slot)
    }

    /// The native script status cell (`[engine+0xb60]`).
    pub fn script_status(&self) -> i64 {
        self.bindings.script_status()
    }

    /// The previous status the native keeps at `[engine+0xb64]`, written beside
    /// every status write (0x1558a0, 0x157720, 0x172924, 0x1732a0).
    pub fn script_status_previous(&self) -> i64 {
        self.bindings.script_status_previous()
    }

    /// The last native `trans` request, for evidence and diagnostics.
    pub fn last_transition(&self) -> Option<&Transition> {
        self.transition.as_ref()
    }

    /// `scetween` tracks per message-container id, as the native maps at
    /// `[engine+0x3550]`..`[engine+0x3568]` hold them. The key is the
    /// container id current when the tag ran (`[engine+0x3450]`, empty before
    /// any `chgmsg`).
    pub fn message_transitions(&self) -> &BTreeMap<String, MessageTransitions> {
        &self.message_transitions
    }

    /// Renderer backlog `scetween` tracks (`[[engine+0x6c]+0x2bc]`..`+0x2e0`).
    pub fn backlog_transitions(&self) -> &BacklogTransitions {
        &self.backlog_transitions
    }

    /// Boot-path flag state written by the native mode tags.
    pub fn tag_flags(&self) -> &TagFlags {
        &self.flags
    }

    /// Layout specs per message-container id, written by
    /// `prohibit`/`indent`/`wordparts`.
    pub fn message_layouts(&self) -> &BTreeMap<String, MessageLayoutSpec> {
        &self.message_layouts
    }

    /// The `glyph` record of one message container, if a call wrote one.
    ///
    /// The key is the container selection `[engine+0x3450]` the `glyph` call
    /// ran under; an empty string is the no-container state
    /// (`SATD-artemis-message-text`).
    pub fn glyph(&self, container: &str) -> Option<&GlyphRecord> {
        self.glyphs.get(container)
    }

    /// Every `glyph` record, keyed by container selection.
    pub fn glyphs(&self) -> &BTreeMap<String, GlyphRecord> {
        &self.glyphs
    }

    /// One `anime` timeline by the tag's `id`.
    pub fn animation(&self, id: &str) -> Option<&Animation> {
        self.animations.get(id)
    }

    /// Every `anime` timeline, keyed by the tag's `id`.
    pub fn animations(&self) -> &BTreeMap<String, Animation> {
        &self.animations
    }

    /// Layer image names the pack does not hold, as `lyc` resolved them.
    ///
    /// The native layer node exists with an empty sheet for these names; the
    /// list is what keeps the miss visible without stopping the stream.
    pub fn image_misses(&self) -> &BTreeSet<String> {
        &self.image_misses
    }

    /// One `seton*` registration record by event and selector.
    ///
    /// The selector is the event's own key: `key` for `push`, `id` for the
    /// layer/tween events, `button` for the window buttons, `0` otherwise.
    pub fn event_callback(
        &self,
        event: host_map::NativeEvent,
        selector: i64,
    ) -> Option<&CallbackRecord> {
        self.callbacks.get(&(event, selector))
    }

    /// Every `lyevent` record, keyed by event and layer id.
    pub fn layer_events(
        &self,
    ) -> &BTreeMap<(host_map::NativeEvent, String), LayerEvent> {
        &self.layer_events
    }

    /// The last `caption data=` title (host has no window-title surface; the
    /// title is published through the engine log).
    pub fn caption(&self) -> &str {
        &self.caption
    }

    /// Surfaces bound through `e:bindSurface`/`e:bindSurfaceAsync`, as
    /// resolved pack entries.
    pub fn surfaces(&self) -> &BTreeSet<String> {
        self.bindings.surfaces()
    }

    /// The last property sheet a node stored (`lyprop`, and the message
    /// container's `font` record, which writes the same native record).
    pub fn layer_properties(&self, id: &str) -> Option<&PropertySheet> {
        self.layers
            .get(&self.node_key(id))
            .map(|layer| &layer.properties)
    }

    /// The sheet an id without a node was tagged with (`detached_sheets`).
    pub fn detached_sheet(&self, id: &str) -> Option<&PropertySheet> {
        self.detached_sheets.get(id)
    }

    /// How many `lytween` animations are still running.
    pub fn tween_count(&self) -> usize {
        self.tweens.len()
    }

    /// The message text a container accumulated through `print` and
    /// `ruby`…`/ruby`.
    pub fn layer_text(&self, id: &str) -> Option<&MessageText> {
        self.layers.get(&self.node_key(id)).map(|layer| &layer.text)
    }

    /// The open `ruby text=` block: `(base, ruby)`, as the native buffers
    /// `[engine+0x3574]`/`[engine+0x358c]` hold them.
    pub fn pending_ruby(&self) -> Option<(&str, &str)> {
        self.ruby
            .as_ref()
            .map(|ruby| (ruby.base.as_str(), ruby.ruby.as_str()))
    }

    /// The registered layer the pointer was last over, as `pump_input` left
    /// it, for evidence and diagnostics.
    pub fn hovered_layer(&self) -> Option<&str> {
        self.hover.as_deref()
    }

    /// True once the stream stopped advancing: a `[stop]` parked it, the
    /// container ran out of items, or the engine exit ran. Only the exit is
    /// terminal for the player; a park keeps the frame services and input
    /// running (`docs/validation/artemis-title-interaction.md` §1, §4).
    pub fn halted(&self) -> bool {
        self.halted
    }

    /// Where the stream stands: the current label and the items consumed so
    /// far. A `[wt]` yield is reported at the position of that item.
    pub fn position(&self) -> (&str, usize) {
        (&self.label, self.item_index)
    }

    /// The running script stack, bottom-up as `(source, item cursor)` pairs.
    ///
    /// This is the frame list the native `e:getScriptStack` (body `0x1c1b20`)
    /// walks through `[engine+0xb78]`, without the reserved-command tables the
    /// adapter does not model (`docs/native-api/artemis.md`). The probes read
    /// it to tell the base frame from the frame a `call` or a Lua jump opened.
    pub fn script_stack(&self) -> Vec<(String, usize)> {
        self.frames
            .iter()
            .map(|frame| (frame.source.clone(), frame.at))
            .collect()
    }

    /// One Lua global by dotted table path, e.g. `scr.uifunc`.
    ///
    /// The framework keeps its UI state in the `scr`/`flg`/`gscr` tables
    /// (`system/adv/var.lua:30-36`), and the surface a button opened is named
    /// by `scr.uifunc` (`system/adv/adv.lua:60-102`); the gated retail probes
    /// read exactly those cells. A missing global or a non-table segment
    /// answers `Nil`.
    pub fn global_path(&self, path: &str) -> Value {
        let mut parts = path.split('.');
        let Some(first) = parts.next() else {
            return Value::Nil;
        };
        let mut value = self.lua.global(first);
        for part in parts {
            let Value::Table(table) = value else {
                return Value::Nil;
            };
            match self.lua.get_field(table, part) {
                Ok(next) => value = next,
                Err(_) => return Value::Nil,
            }
        }
        value
    }

    /// The yield a stream that is not advancing hands the host.
    ///
    /// The native tick (`0x14f510`) only leaves the engine on status 14
    /// (`0x14f7c5`); status 3, which `[stop]` writes at `0x157726`, parks the
    /// stream while the tick keeps walking the frame-update list, firing
    /// `onEnterFrame` and sampling input (`docs/validation/artemis-title-interaction.md`
    /// §1, §4). `VmYield::Halted` is the adapter port's terminal yield — the
    /// runtime stops stepping a session that returns it — so a parked stream
    /// yields `WaitForInput` instead: the input pump keeps running and the
    /// `jump` a click enqueues takes the stream off the stop
    /// (`title_start`, `system/ui/title.lua:303-308`, §10.5).
    fn park_yield(&self) -> VmYield {
        if self.exited {
            VmYield::Halted
        } else {
            VmYield::WaitForInput
        }
    }

    /// Whether this frame carries an input push.
    ///
    /// The click wait `@` (handler 0x15c320) releases on a push, and a push
    /// reaches the engine two ways: the host's device edge, or a key the
    /// framework synthesised with `e:overrideKey{status=32}` — `vsync` turns
    /// `flg.exclick` into exactly that (`system/adv/vsync.lua:111-113`), and
    /// `adv_click` (`system/adv/adv.lua:188`) is what sets it from a wait.
    /// The override words live for the frame that wrote them
    /// ([`Bindings::override_push`]).
    fn frame_push(&self) -> bool {
        self.input.buttons_pressed != 0 || self.bindings.override_push()
    }

    /// Advances the tag stream and the tag queue.
    pub fn step(
        &mut self,
        host: &mut dyn HostServices,
        input: InputFrame,
        budget: u32,
    ) -> Result<VmYield> {
        self.input = input;
        self.now = host.now_ms();
        self.frame = self.frame.wrapping_add(1);
        self.bindings.advance(input, self.now, self.frame);
        // The frame-update list the tick walks at 0x14f644 runs before
        // `onEnterFrame` (0x14f68c): the tween records live there, so an
        // animation keeps stepping while the stream is parked at a `[stop]`
        // or engaged in a clock wait — which is exactly the `title_windows`
        // shape, where `systween` tags are followed by `[wait]` and the
        // animation has to run during the wait (`ui.asb` items 181-197).
        if let Some(yielded) = self.advance_tweens(host)? {
            return Ok(yielded);
        }
        // The engine's frame tick fires the registered `onEnterFrame`
        // callback once per tick (`0x14f68c`); `step` is that tick here, so
        // the fire sits between sampling the frame and driving the stream.
        self.fire_event(EventSlot::EnterFrame)?;
        self.drain_host_requests()?;
        self.poll_audio(host)?;
        self.poll_fonts(host)?;
        self.poll_captures()?;
        // A face a draw opened from a pack path binds here once the worker
        // publishes it; the container's text is then published with the
        // canonical alias the draw deferred.
        self.retry_deferred_text(host)?;
        self.poll_pending_variable()?;
        // Input is pumped before the `halted` return for the same reason the
        // frame services are: status 3 parks the stream, not the engine, and a
        // registered `lyevent`/`setonpush` handler is what takes the stream off
        // a `[stop]` (`docs/validation/artemis-title-interaction.md` §4, §10.4).
        //
        // The tags those handlers dispatch have to run before the frame ends.
        // The native `e:tag` is an immediate dispatch (0x1c0691 → 0x154e70);
        // the adapter queues it and runs the queue before the next stream item
        // (§8 records that deviation), but a machine parked at `[stop]` has no
        // next stream item, and the retail title's whole reaction is `e:tag`:
        // `btn_over` writes the button's lit slice (`system/ui/button.lua:211`)
        // and `btn_click` hands `exec` on through `call_lua`
        // (`...:192`, `system/adv/system.lua:221-226`). Without this drain the
        // pump reports a hit and nothing visible or scripted follows.
        let pending = self.bindings.queued().len();
        self.pump_input()?;
        let pumped = self.run_pump_tags(host, pending, budget)?;
        // A push that arrives in this frame releases the click wait in this
        // frame even when the pump's own dispatches yielded — the button the
        // press rang opens a screen whose first tag can be an `@` or a
        // `lyprop` hold. The native tick polls input before it dispatches the
        // script status, so the release belongs to the same frame as the
        // press (`docs/validation/artemis-title-interaction.md` §1, §18).
        if self.click_wait && self.frame_push() {
            self.click_wait = false;
            self.set_script_status(0)?;
            log::info!(target: "crysirror_artemis", "P2AClick resumed");
        }
        if let Some(yielded) = pumped {
            return Ok(yielded);
        }
        // A text publication a draw left for a later frame is waiting on the
        // face job it started; hold the frame the same way a pending `var`
        // sample does, so the text reaches the host before the next item (and
        // before a `[stop]`) runs. The hold sits in front of the `halted`
        // return because a parked machine's input handler can draw text too.
        if !self.deferred_text.is_empty() {
            return Ok(VmYield::WaitUntil(self.now));
        }
        // A capture the previous frame started settles before the stream
        // moves: the renderer preserves its frame texture while the job holds
        // the reader.
        if !self.pending_captures.is_empty() {
            return Ok(VmYield::WaitUntil(self.now));
        }
        // A script parked at `[stop]` (status 3) is not a stopped engine: the
        // native tick keeps sampling input, firing `onEnterFrame` and polling
        // the media services, which is how the title screen reacts to a button
        // (`docs/validation/artemis-title-interaction.md` §1, §4). Only the
        // stream is parked, so the frame services above stay in front of this
        // return, and the yield is the park's `WaitForInput` — a `Halted` here
        // would end the host session instead (`park_yield`).
        if self.halted {
            return Ok(self.park_yield());
        }
        // A click wait that yielded `WaitForInput` on the previous step leaves
        // status 1 with the stream parked on the `@`; the native status writer
        // 0x1558a0 fires `onClickWaitOut` on the transition back out, and that
        // transition is what a press causes. The wait therefore holds until a
        // push arrives — the host's own press edge or a key the framework
        // synthesised through `e:overrideKey{status=32}`
        // (`system/adv/vsync.lua:111-113`, `adv_click`'s `flg.exclick`). The
        // retail shape leaves no other reading: `system/script.asb`'s `click2`
        // is `[@]` + `calllua clickEnd` and `system/adv/mainloop.lua:237-244`
        // sets `flg.click` for exactly the span the wait covers, so a wait
        // that resumed without a press would run the whole ADV at one line per
        // frame and no progress would ever depend on the player
        // (docs/validation/artemis-title-interaction.md §4, §18).
        if self.click_wait {
            if !self.frame_push() {
                return Ok(VmYield::WaitForInput);
            }
            self.click_wait = false;
            self.set_script_status(0)?;
            // The delivery harness judges an in-scene advance press by the
            // click wait being consumed — the deterministic effect of the
            // press regardless of what the time-driven Motion content draws
            // next (2026-12-09 flow drift).
            log::info!(target: "crysirror_artemis", "P2AClick resumed");
        }
        // An engaged `wait` predicate resumes once its deadline cell has been
        // reached (tick 0x1507d4 expires it when the clock passes
        // [engine+0xacc]); the native tick then leaves the wait status 0
        // through 0x1558a0, which fires `onClickWaitOut` for a click status.
        if let Some(wait) = self.clock_wait {
            if self.now >= wait.deadline {
                self.clock_wait = None;
                self.set_script_status(0)?;
            } else {
                return Ok(VmYield::WaitUntil(wait.deadline));
            }
        }
        // A host clock sample a `var system="unixtime"` tag started is still
        // on the worker: the native body writes the answer before the next
        // item runs, so the stream waits at this frame boundary instead of
        // reading a variable that has no value yet.
        if self.pending_variable.is_some() {
            return Ok(VmYield::WaitUntil(self.now));
        }
        let mut used = 0u32;
        loop {
            if self.halted {
                return Ok(self.park_yield());
            }
            // The native tick drains `engine+0xb0c` to empty *before* the
            // script stream advances: status 0 enters at 0x14f819, a non-empty
            // `_Mysize` (`+0xb1c`) sends it to the copy/destroy/pop_front
            // sequence at 0x14fb57, the tag runs through the same dispatcher
            // `e:tag` uses (0x154e70) from 0x14fbd7, and 0x14fbeb re-reads the
            // status and loops back to 0x14f7fa, so the queue empties first and
            // only then does the stream step. Status 3 (stopped) has no such
            // edge, which is why a `[stop]` parks the stream instead of
            // discarding pending work (`docs/validation/artemis-title-interaction.md`
            // §2, §4). `[wt]` is the one item that stands aside: it owns the
            // frame yield below.
            while !self.next_item_is_wait() && !self.bindings.queue_empty() {
                if used >= budget {
                    return Ok(VmYield::BudgetExhausted);
                }
                let tag = self.take_queued_tag()?;
                used += 1;
                if let Some(yielded) = self.run_tag(host, tag, Origin::Queue)? {
                    return Ok(yielded);
                }
            }
            if used >= budget {
                return Ok(VmYield::BudgetExhausted);
            }
            let Some(item) = self.next_item() else {
                // The container has no item left. The native cursor then
                // simply sits past the last item while the tick keeps
                // running — this is not the status-14 exit — so the stream
                // parks like a `[stop]` and the flag records it for the
                // probes and the diagnostics.
                self.halted = true;
                return Ok(VmYield::WaitForInput);
            };
            used += 1;
            match item.kind {
                ItemKind::Label(name) => {
                    self.label = name.clone();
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
                        attrs: attrs
                            .into_iter()
                            .map(|(name, value)| (name, value.map(String::into_bytes)))
                            .collect(),
                        source: item.source.clone(),
                        line: item.line,
                        index: self.item_index,
                        label: self.label.clone(),
                    };
                    if tag.name == INTERNAL_GOTO {
                        // The compiler-emitted end-of-branch jump. The native
                        // `goto` handler (0x157230) reads `index` and stores
                        // it into the script cursor; the leading 0x0b keeps
                        // the marker distinct from the user-visible `goto`.
                        tag.only(&["index"])?;
                        let index: usize = tag
                            .required_attr("index")?
                            .parse()
                            .with_context(|| {
                                format!(
                                    "{}: synthetic branch jump: `index` is not an item \
                                     index",
                                    tag.origin()
                                )
                            })?;
                        self.seek_item(index, &tag)?;
                        continue;
                    }
                    if tag.name == "wt" {
                        tag.only(&[])?;
                        // `[wt]` is the framework's own yield for queued work
                        // (`system/first.iet:18-21`); the queue drain itself is
                        // the loop head's job, so this only spends the frame.
                        if !self.bindings.queue_empty() {
                            return Ok(VmYield::WaitUntil(self.now));
                        }
                        continue;
                    }
                    if let Some(yielded) = self.run_tag(host, tag, Origin::Stream)? {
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

    /// Whether the stream's next item is the framework's `[wt]`.
    ///
    /// The retail idiom is `[calllua…][wt]` pairs whose purpose is "let the
    /// queued work run, then continue" (`system/first.iet:18-21`). The native
    /// `[wt]` is the `wait` handler with no predicate (status 4), so natively
    /// the queue drains before it like before any other item; here `[wt]` keeps
    /// the frame yield it has always owned (`VmYield::WaitUntil`) and the drain
    /// stands aside for it, which preserves the host's one-yield-per-frame
    /// pacing without changing where queued work runs relative to the stream.
    fn next_item_is_wait(&self) -> bool {
        self.frames
            .last()
            .and_then(|frame| frame.items.get(frame.at))
            .map(|item| matches!(&item.kind, ItemKind::Tag { name, .. } if name == "wt"))
            .unwrap_or(false)
    }

    /// Fires one registered event handler at its real engine seam.
    ///
    /// The native trigger looks the registered name up as a Lua global and
    /// calls it with `(e, argument table)` (`0x146940` builds the table via
    /// `0x1bc7a0`) and clears the slot only after a successful call
    /// (`0x14f6d8` for `onEnterFrame`), so one registration fires at most
    /// once. A missing or non-function global is the native error
    /// 「指定されたfunctionが見つかりません」(`0x1bc9a6`), which the engine
    /// logs while keeping the slot; this port fails the step by name instead
    /// (fail-visible) and likewise keeps the registration — recovery is a
    /// script fix or a re-registration.
    ///
    /// Fires one registered event handler with an empty argument table.
    fn fire_event(&mut self, slot: EventSlot) -> Result<()> {
        self.fire_event_with(slot, None)
    }

    /// Fires one registered event handler with an optional `file` argument.
    ///
    /// The native triggers are connected per face: `onEnterFrame` at the step
    /// seam (`0x14f68c`), `onClickWaitIn`/`onClickWaitOut` on the script-status
    /// transitions into and out of 1 (`0x1558a0` cases, fired by this
    /// machine's wait paths), `onSave` before the `save` tag writes
    /// (`0x1cd42a`, `{file=…}`), `onLoad` after the `load` tag reads
    /// (`0x1ce3d9`, `{file=…}`) and `onDebugSkipOut` after a `debugSkip`
    /// fast-forward (`0x150f00`). `onInputEvent` has no trigger site in
    /// `.text` (SATD-artemis-event-callbacks).
    fn fire_event_with(&mut self, slot: EventSlot, file: Option<&str>) -> Result<()> {
        let Some(name) = self.bindings.event_handler(slot).map(str::to_owned) else {
            return Ok(());
        };
        let function = self.lua_function(&name);
        ensure!(
            matches!(function, Value::Function(_)),
            "{}: the registered handler `{name}` is not a Lua function; the \
             native trigger reports the missing function and keeps the slot \
             (0x146940/0x1bc9a6)",
            slot.name()
        );
        let arguments = self.lua.new_table();
        if let Some(file) = file {
            self.lua
                .set_field(arguments, "file", Value::bytes(file.as_bytes()))?;
        }
        self.sync_host_state();
        self.lua
            .call(
                &function,
                vec![self.bindings.object(), Value::Table(arguments)],
                &mut self.bindings,
            )
            .with_context(|| format!("{}: registered handler `{name}` failed", slot.name()))?;
        self.bindings.take_event_handler(slot);
        Ok(())
    }

    /// Publishes the frame stack to the binding layer before a Lua call, so
    /// `e:getScriptStack` reports the same cursors the machine is using.
    fn sync_host_state(&mut self) {
        let stack: Vec<(String, usize)> = self
            .frames
            .iter()
            .map(|frame| (frame.source.clone(), frame.at))
            .collect();
        self.bindings.set_script_stack(stack);
    }

    /// Applies the requests a Lua call left behind: `e:setScriptStack` and
    /// `e:debugSkip` select machine state the host layer cannot edit itself.
    fn drain_host_requests(&mut self) -> Result<()> {
        for _ in 0..16 {
            let mut progress = false;
            if let Some((file, index)) = self.bindings.take_pending_stack_set() {
                self.apply_stack_set(file, index)?;
                progress = true;
            }
            if let Some((index, label)) = self.bindings.take_pending_debug_skip() {
                self.apply_debug_skip(index, label)?;
                progress = true;
            }
            if !progress {
                return Ok(());
            }
        }
        bail!("e:setScriptStack/e:debugSkip requests did not settle after 16 rounds")
    }

    /// Writes the script status and fires the click-wait transition event of
    /// the native status writer (0x1558a0).
    fn set_script_status(&mut self, value: i64) -> Result<()> {
        if let Some(slot) = self.bindings.set_script_status(value) {
            self.fire_event(slot)?;
            self.drain_host_requests()?;
        }
        Ok(())
    }

    /// `e:setScriptStack{entry, …}`: the body (0x5c23d0) writes the last
    /// entry's `file` into `[engine+0xab0]` and its `index` into
    /// `[engine+0xac8]`. The adapter's frame identity is the executing source,
    /// so a different file is refused by name instead of silently recorded.
    fn apply_stack_set(&mut self, file: Option<String>, index: Option<i64>) -> Result<()> {
        if file.is_none() && index.is_none() {
            return Ok(());
        }
        let frame = self
            .frames
            .last_mut()
            .context("e:setScriptStack: no script frame is running")?;
        if let Some(file) = file {
            ensure!(
                file == frame.source,
                "e:setScriptStack: `{file}` is not the running frame `{}`; the native body \
                 (0x5c23d0) only records the current file at +0xab0 and never loads a script",
                frame.source
            );
        }
        if let Some(index) = index {
            ensure!(
                index >= 0 && index as usize <= frame.items.len(),
                "e:setScriptStack: index {index} is outside the running frame ({} items)",
                frame.items.len()
            );
            frame.at = index as usize;
        }
        Ok(())
    }

    /// `e:debugSkip{index=…}` / `{label=…}`: the body (0x1bea40) resolves the
    /// target into `[engine+0x33d0]`; the interpreter skips to it and fires
    /// `onDebugSkipOut` when the skip completes (0x150f00). The adapter
    /// fast-forwards the running frame to the same cursor (a target past the
    /// frame end, like the framework's `index=99999`, lands on the frame end).
    fn apply_debug_skip(&mut self, index: Option<i64>, label: Option<String>) -> Result<()> {
        let frame = self
            .frames
            .last_mut()
            .context("e:debugSkip: no script frame is running")?;
        let target = if let Some(index) = index {
            ensure!(index >= 0, "e:debugSkip: index {index} is negative");
            (index as usize).min(frame.items.len())
        } else if let Some(label) = label {
            *frame.labels.get(&label).with_context(|| {
                format!(
                    "e:debugSkip: label `{label}` names no label in `{}` (native body \
                     0x1bea40 reports the missing label at file 0x7e1a60)",
                    frame.source
                )
            })?
        } else {
            return Ok(());
        };
        frame.at = target;
        self.fire_event(EventSlot::DebugSkipOut)?;
        self.drain_host_requests()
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
        self.sync_host_state();
        self.lua
            .call(&function, Vec::new(), &mut self.bindings)
            .with_context(|| format!("{chunk}: `[lua]` block failed"))?;
        self.drain_host_requests()?;
        Ok(())
    }

    /// Pops one queued tag and wraps it as the dispatcher's input.
    fn take_queued_tag(&mut self) -> Result<Tag> {
        let queued = self
            .bindings
            .take_tag()
            .context("the tag queue reported work but yielded nothing")?;
        Ok(self.tag_from_queued(queued))
    }

    /// Runs the tags the input pump queued, ahead of the stream's own queue.
    ///
    /// `pending` is the queue length before the pump ran. Only what the pump
    /// added is taken: a `[stop]` keeps the stream's queue, as status 3 does
    /// natively (`docs/validation/artemis-title-interaction.md` §10.1), so the
    /// two populations are told apart by arrival. A pumped handler can queue
    /// more in turn — `btn_click`'s `call_lua` queues the `calllua` that runs
    /// `title_click` — so the drain repeats until the pump's work is empty.
    fn run_pump_tags(
        &mut self,
        host: &mut dyn HostServices,
        pending: usize,
        budget: u32,
    ) -> Result<Option<VmYield>> {
        let mut used = 0u32;
        while self.bindings.queued().len() > pending {
            let tags = self.bindings.take_queued_from(pending);
            for queued in tags {
                ensure!(
                    used < budget,
                    "the input pump's dispatches queued more than {budget} tags in one frame; \
                     the native `e:tag` dispatches each one immediately (0x1c0691) and cannot \
                     leave work for a later frame"
                );
                used += 1;
                let tag = self.tag_from_queued(queued);
                if let Some(yielded) = self.run_tag(host, tag, Origin::Queue)? {
                    return Ok(Some(yielded));
                }
            }
        }
        Ok(None)
    }

    /// Wraps one already-popped queue entry as the dispatcher's input.
    fn tag_from_queued(&mut self, queued: crate::bindings::QueuedTag) -> Tag {
        let tag = Tag {
            name: queued.name,
            attrs: queued.attrs,
            source: "queued tag".to_string(),
            line: None,
            index: self.queued_index,
            label: self.label.clone(),
        };
        self.queued_index += 1;
        tag
    }

    fn run_tag(
        &mut self,
        host: &mut dyn HostServices,
        mut tag: Tag,
        origin: Origin,
    ) -> Result<Option<VmYield>> {
        // The dispatcher substitutes `$` values before it resolves a handler,
        // so the Lua-first arm and the native arm see the same answers.
        self.expand_attributes(&mut tag)?;
        // A stream name the framework routes through `tags.<name>` runs that
        // handler first; `0`/`false`/`nil` lets the native handler continue.
        // See the module note and `host_map::DUAL_PRECEDENCE`.
        if origin == Origin::Stream {
            if let Some(handler) = self.bindings.lua_tag(&self.lua, &tag.name) {
                if self.call_lua_tag(handler, &tag)? {
                    return Ok(None);
                }
                if let Some(entry) = host_map::native_tag(&tag.name) {
                    return self.run_native(host, tag, entry.route, origin);
                }
                // The framework's own handler declined a name with no native
                // row: the command is consumed with no capability effect.
                return Ok(None);
            }
        }
        if let Some(entry) = host_map::native_tag(&tag.name) {
            return self.run_native(host, tag, entry.route, origin);
        }
        self.run_lua_tag(tag)
    }

    fn run_native(
        &mut self,
        host: &mut dyn HostServices,
        tag: Tag,
        route: Route,
        origin: Origin,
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
            "video" => {
                // The shared port has no video decoder (SATD-artemis-video).
                // The clip is decorative playback, so the tag degrades to the
                // native's completed state: one diagnostic per file and the
                // script continues (README 引擎行为基准 「影片结束」; the same
                // ruling as the Aoi `_CTaskMoviePlay` degradation).
                let file = tag
                    .attr("file")
                    .map(|value| value.into_owned())
                    .unwrap_or_else(|| "video".to_string());
                if self.degraded.insert(file.clone()) {
                    log::warn!(
                        target: "crysirror_artemis",
                        "video `{file}` ends instantly: no shared video decoder \
                         (SATD-artemis-video); the script continues"
                    );
                }
                Ok(None)
            }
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
                        // `jump` (0x1577a0) resolves the container and the label
                        // into the running frame (0x144a30) and never pushes a
                        // frame (`0x17eb20` is reached only from the `call`
                        // helper `0x144ba0` and from `0x1cf561`). A jump the
                        // stream itself runs therefore re-targets the running
                        // frame in place, exactly like a same-container jump.
                        //
                        // A jump the Lua dispatcher issued (the queue route,
                        // `0x1c0691`) to *another* container is the guest move
                        // `0x1cf561` covers: the dispatching frame's cursor has
                        // to survive it, because `[return]` pops back to it. The
                        // framework leans on that: `fn.push` jumps to
                        // `system/script.asb`'s `popfunc%02d`
                        // (`system/adv/system.lua:442-458`) and expects
                        // `fn.pop`'s `[return]` (`...:460-476`) to land back on
                        // the screen it was opened from, and `tags.reset2` pops
                        // `#getScriptStack() - 1` frames with `[return]` to get
                        // "back to `first.iet` `*top`"
                        // (`system/ui/title.lua:313-357`). The reserved frame the
                        // target runs in is the one `getScriptStack` reports with
                        // its dispatching command.
                        let reserved = origin == Origin::Queue
                            && self.frames.last().is_some_and(|top| top.source != file);
                        if reserved {
                            self.frames.push(frame);
                        } else if let Some(top) = self.frames.last_mut() {
                            *top = frame;
                        } else {
                            self.frames.push(frame);
                        }
                        self.seek(&label, &tag)?;
                    }
                    None => self.seek(&label, &tag)?,
                }
                // A jump is a cursor move, and a cursor move is what takes a
                // script off `[stop]`: `stop` (0x157690) writes status 3 and
                // never clears it (§4 of `docs/validation/artemis-title-interaction.md`),
                // while `jump` (0x1577a0) moves the cursor to another label.
                // The writer that returns the status cell to 0 was not located
                // (§9 ❓1), so this resume is the adapter's model and is
                // registered as `SATD-artemis-script-stop-resume`: without it
                // the title could never leave its stop, which is the whole
                // point of `title_start`'s `jump` (`system/ui/title.lua:303-308`).
                if self.halted {
                    self.halted = false;
                    self.set_script_status(0)?;
                }
                Ok(None)
            }
            "call" => {
                // The native handler (RVA 0x157ad0) reads `file` (0x7d8a68)
                // and `label` (0x7de200): a cross-file call loads the other
                // container and enters its label; without `file` the caller's
                // stream is reused. `system/first.iet:213-215` pre-caches the
                // three ASB scripts this way (`call file="system/ui.asb"
                // label="last"`), which is the real boot's item-469 path.
                tag.only(&["label", "file"])?;
                let label = tag.required_attr("label")?.to_string();
                let frame = match tag.attr("file") {
                    Some(file) => {
                        let file = self.resolve_pack_path(&tag, &file)?;
                        let bytes = self.pack.open(&file).with_context(|| {
                            format!(
                                "{}: tag `call`: the pack holds no `{file}`",
                                tag.origin()
                            )
                        })?;
                        Machine::frame(&file, &bytes)
                            .with_context(|| format!("{}: tag `call` file `{file}`", tag.origin()))?
                    }
                    None => {
                        // A subroutine call keeps the caller's position: the
                        // new frame shares the stream and label map, so
                        // `[return]` resumes after the `[call]` item.
                        let caller = self.frames.last().with_context(|| {
                            format!("{}: no script frame to call from", tag.origin())
                        })?;
                        Frame {
                            items: Arc::clone(&caller.items),
                            labels: caller.labels.clone(),
                            at: 0,
                            source: caller.source.clone(),
                        }
                    }
                };
                self.frames.push(frame);
                self.seek(&label, &tag)?;
                Ok(None)
            }
            "return" => {
                tag.only(&[])?;
                // The framework's own record of the group it closed: `fn.pop`
                // queues `[return eq=1]` when the function stack it just
                // emptied carries `stop` (`system/adv/system.lua:469-473`).
                // The native handler (0x157df0) pops one frame either way, so
                // the attribute is accepted and not interpreted.
                self.frames.pop();
                if self.frames.is_empty() {
                    // The pop helper (0x155c40) answers `[engine+0xb78] == 0`
                    // to an emptied stack and the handler takes its status-14
                    // exit arm (0x157e3f). Only frames the dispatcher opened
                    // (`call`, and the reserved frame a Lua jump opens) can be
                    // popped off the bottom, so reaching this is the engine's
                    // own exit and stays terminal.
                    self.halted = true;
                    return Ok(Some(VmYield::Halted));
                }
                Ok(None)
            }
            "if" | "elseif" => {
                // Shared handler 0x17d3f0 for both names (registered at
                // 0x14caa4/0x14caf1): read `estimate`, read the leading
                // integer of the substituted value, and when it is zero make
                // the script cursor the item index the compiler wrote into
                // `index` (0x17d4d5-0x17d4f1). The comparison itself lives in
                // the attribute value, already evaluated by the dispatcher's
                // `$` substitution before the handler runs (`expand_attributes`,
                // 0x155520).
                tag.only(&["estimate", "index"])?;
                let value = tag.required_attr("estimate")?.to_string();
                if crate::expr::atoi(&value) == 0 {
                    let index = tag.required_attr("index")?.to_string();
                    let index: usize = index.parse().with_context(|| {
                        format!(
                            "{}: tag `{}`: `index` is not an item index: `{index}`",
                            tag.origin(),
                            tag.name
                        )
                    })?;
                    self.seek_item(index, &tag)?;
                }
                Ok(None)
            }
            "stop" | "exit" | "EXIT" => {
                tag.only(&[])?;
                // The native handlers write their status through the same
                // cells: `stop` (0x157690) sets 3 at 0x157726, `exit`
                // (0x157f40) sets 14 at 0x157f82. Only 14 is the tick's exit
                // arm (0x14f7c5); status 3 parks the stream and the tick keeps
                // running (§4 of `docs/validation/artemis-title-interaction.md`),
                // so the park keeps the `halted` flag and hands the host the
                // park yield instead of a terminal one.
                let exiting = tag.name != "stop";
                self.set_script_status(if exiting { 14 } else { 3 })?;
                self.halted = true;
                self.exited = exiting;
                Ok(Some(self.park_yield()))
            }
            "calllua" => {
                // The handler reads `function` (0x7de284) from the tag map and
                // nothing else; the tag's map itself becomes the call's table
                // argument, which is how the caller's own keys reach its Lua
                // body — the queued `trans_clear` enqueue's `wait`/`skip`/`sys`
                // (`system/extend/image_sys.lua:91`) and the key path's
                // `key`/`name`/`group`/`btn` (`system/adv/keyconfig.lua:143-145`,
                // re-dispatched by `call_lua`, `system/adv/system.lua:221-226`).
                // See `host_map::CALLLUA_ATTRIBUTES`. A `tags.*` name is the
                // executor's AST re-dispatch (`host_map::AST_DISPATCH_PREFIX`):
                // its keys are the command's own table, so the closed list
                // only applies to the framework's own dispatches.
                let name = tag.required_attr("function")?.to_string();
                if !name.starts_with(host_map::AST_DISPATCH_PREFIX) {
                    tag.only(host_map::CALLLUA_ATTRIBUTES)?;
                }
                let function = self.lua_function(&name);
                ensure!(
                    matches!(function, Value::Function(_)),
                    "{}: `[calllua function=\"{name}\"]` is not a Lua function",
                    tag.origin()
                );
                let command = self.command_table(&tag)?;
                self.sync_host_state();
                self.lua
                    .call(
                        &function,
                        vec![self.bindings.object(), command],
                        &mut self.bindings,
                    )
                    .with_context(|| {
                        format!("{}: `[calllua function=\"{name}\"]` failed", tag.origin())
                    })?;
                self.drain_host_requests()?;
                Ok(None)
            }
            // The click wait `@` (handler 0x15c320): the status writer
            // 0x1558a0 enters status 1 and fires `onClickWaitIn`; leaving 1
            // fires `onClickWaitOut`. A bare `wait` is *not* a click wait:
            // handler 0x15c480 reads its predicates (below), and without
            // attributes it engages a zero-millisecond clock wait with
            // status 4.
            //
            // The native body also has one branch this adapter cannot follow:
            // after the click-wait events and the debug-skip gate (0x5434f0 →
            // RVA 0x1434f0) it calls `[engine+0x74]` — the save manager —
            // through 0x1cd3c0(0, 0, name) where `name` is `autosave.dat`
            // (narrow literal at 0x3d8c9c) when `[engine+0xbb4] == 2` and the
            // empty string (0x32ecea) otherwise (0x15c443..0x15c461). That is
            // the `autosave allow="2"` resume load; the shipped boot sets
            // `allow="1"` (`system_starting`, `system/init.lua`), so the
            // branch is not reached by this title's flow and stays named here
            // instead of being implemented off-screen (`SATD-artemis-native-save`).
            "@" => {
                tag.only(&[])?;
                self.set_script_status(1)?;
                if !self.frame_push() {
                    self.click_wait = true;
                    return Ok(Some(VmYield::WaitForInput));
                }
                self.set_script_status(0)?;
                // A press that arrives while `@` executes is consumed here
                // directly (no click_wait hold). The harness's press edges
                // read this line just like the resume one.
                log::info!(target: "crysirror_artemis", "P2AClick pressed");
                Ok(None)
            }
            "wait" => self.begin_wait(&tag),
            "trans" => self.begin_transition(&tag),
            "lyc" => {
                self.create_layer(host, &tag)?;
                Ok(None)
            }
            "lydel" => {
                self.remove_layer(host, &tag)?;
                Ok(None)
            }
            "lyprop" => Ok(self
                .apply_layer_properties(host, &tag)?
                .then_some(VmYield::WaitUntil(self.now))),
            // The rename (0x168000) gives one node a second tree key.
            "lyrename" => {
                self.rename_layer(&tag)?;
                Ok(None)
            }
            // The engine reset (0x15afe0) reads no attribute and makes three
            // calls in this order: the save manager's slot-table rebuild
            // (`[engine+0x74]` -> 0x1cd3c0(0, 1, "") at 0x15b013, the
            // 0x1cd5df branch that rebuilds `[engine+0xaa0]` and does *not*
            // fire the `onSave` slot — a discard, not a write), the `ini.Boot`
            // re-read (0x14dcb0(1) at 0x15b01c), and `[engine+0x64]` vtable
            // `+0x1c` (0x15b026) — the variable store (the `var` handler
            // reaches the same object at 0x17845e) clearing every name that
            // does not begin with `g.` (0x7d8304) or `s.` (0x7d8308), i.e. the
            // temporary `t.` class. Only the last has an adapter substrate:
            // the manager's slot table is rebuilt from the Save mount on
            // demand (`SATD-artemis-native-save`) and `Boot` is read once at
            // boot, so the first two calls are named here instead of
            // fabricated.
            "reset" => {
                tag.only(&[])?;
                let cleared = self.bindings.clear_transient_variables();
                log::debug!(
                    target: "crysirror_artemis",
                    "{}: tag `reset`: {cleared} temporary variable(s) cleared; the save \
                     discard (0x1cd3c0(0,1,\"\")) and the `ini.Boot` reload (0x14dcb0) have \
                     no adapter substrate",
                    tag.origin()
                );
                Ok(None)
            }
            // The tween pair: `lytween` (0x16c600) starts one record and
            // `lytweendel` (0x16eb50) removes the records of one layer. The
            // frame list at 0x14f644 advances them (see `advance_tweens`).
            "lytween" => {
                self.begin_tween(&tag)?;
                Ok(None)
            }
            "lytweendel" => {
                self.end_tweens(&tag)?;
                Ok(None)
            }
            // The tween set: `tweenset` (0x16f140) opens the engine cell
            // `[engine+0x3608]`, `/tweenset` (0x16f200) closes it. While it is
            // open a `lytween` joins the set instead of starting on its node.
            "tweenset" => {
                self.open_tween_set(&tag)?;
                Ok(None)
            }
            "/tweenset" => {
                self.close_tween_set(&tag)?;
                Ok(None)
            }
            "rt" => Ok(self
                .break_text_line(host, &tag)?
                .then_some(VmYield::WaitUntil(self.now))),
            "lyevent" => {
                self.register_layer_event(&tag)?;
                Ok(None)
            }
            "lysave" => {
                tag.only(&["id"])?;
                let id = tag.required_attr("id")?.into_owned();
                let layer = self.layers.get(&self.node_key(&id)).with_context(|| {
                    format!("{}: tag `lysave`: no layer `{id}` exists", tag.origin())
                })?;
                // The prefix capture is a full-frame lease like `takess`; the
                // native bitmap's consumers are unmodelled
                // (SATD-artemis-capture-consumer), so the job is polled by
                // `poll_captures` and its product dropped instead of being
                // abandoned (an animation calling `lysave` per frame otherwise
                // pins one frame texture per call).
                let job = host
                    .begin_layer_prefix_image(self.client, self.boot.canvas, [layer.z, layer.z + 1])
                    .with_context(|| format!("{}: tag `lysave` layer `{id}`", tag.origin()))?;
                self.pending_captures.push(("lysave", job));
                Ok(Some(VmYield::WaitUntil(self.now)))
            }
            "takess" => {
                tag.only(&[])?;
                // The native body freezes the composed stage; the shared
                // frame capture is that composite. Canvas 0 is never
                // allocated — every layer handle is its own surface id — so
                // the old literal id was a dangling reference. The job is
                // polled by `poll_captures` and its product dropped: the
                // renderer leases one full-frame texture per live reader, and
                // the native screenshot bitmap has no modelled consumer yet
                // (SATD-artemis-capture-consumer).
                let job = host
                    .begin_frame_capture(self.client)
                    .with_context(|| format!("{}: tag `takess`", tag.origin()))?;
                self.pending_captures.push(("takess", job));
                Ok(Some(VmYield::WaitUntil(self.now)))
            }
            "savess" => {
                tag.only(host_map::SAVESS_ATTRIBUTES)?;
                host.begin_frame_capture(self.client)
                    .with_context(|| format!("{}: tag `savess`", tag.origin()))?;
                Ok(None)
            }
            "splay" | "seplay" | "voice" | "sxfade" => {
                self.play_audio(host, &tag)?;
                Ok(None)
            }
            "sfade" | "sefade" => {
                self.fade_audio(host, &tag)?;
                Ok(None)
            }
            "span" | "sepan" => {
                self.pan_audio(host, &tag)?;
                Ok(None)
            }
            "sstop" => {
                tag.only(host_map::SSTOP_ATTRIBUTES)?;
                self.stop_audio(host, &tag)?;
                Ok(None)
            }
            "sestop" => {
                tag.only(host_map::SESTOP_ATTRIBUTES)?;
                self.stop_audio(host, &tag)?;
                Ok(None)
            }
            "/voice" => {
                tag.only(&[])?;
                self.stop_audio(host, &tag)?;
                Ok(None)
            }
            "fontinit" => {
                self.load_font(host, &tag)?;
                Ok(None)
            }
            "var" => {
                self.set_variable(host, &tag)?;
                // The native handler answers `system="unixtime"` inside the
                // call (0x17a88f); a host clock sample is a worker dependency,
                // so the tag holds the stream at a frame boundary until the
                // answer lands (poll_pending_variable).
                Ok(self
                    .pending_variable
                    .is_some()
                    .then_some(VmYield::WaitUntil(self.now)))
            }
            "chgmsg" | "/chgmsg" => {
                self.select_message_layer(&tag)?;
                Ok(None)
            }
            // The pointer-glyph record: seven literals, one per-container
            // record, no draw path in the handler (0x164000).
            "glyph" => {
                self.record_glyph(&tag)?;
                Ok(None)
            }
            // The animation pair (0x16f560 and the shared layer deleter).
            "anime" => {
                self.record_animation(&tag)?;
                Ok(None)
            }
            "animedel" => {
                self.delete_animation(host, &tag)?;
                Ok(None)
            }
            "caption" => {
                self.set_caption(host, &tag)?;
                Ok(None)
            }
            // The Windows build registers `statusbar` on the shared platform
            // stub at RVA 0xb7ee0, whose whole body is `ret 8`: the tag reads
            // no attribute and does nothing.
            "statusbar" => {
                tag.only(&[])?;
                Ok(None)
            }
            "alreadyread" | "writebacklog" | "backlog" | "hide" | "skip" | "automode"
            | "rclick" => {
                self.apply_flag_tag(&tag)?;
                Ok(None)
            }
            "keyconfig" => {
                self.set_key_config(&tag)?;
                Ok(None)
            }
            "mouse" => {
                self.move_mouse(host, &tag)?;
                Ok(None)
            }
            "autosave" => {
                self.set_autosave(&tag)?;
                Ok(None)
            }
            "exec" => {
                self.run_command(&tag)?;
                Ok(None)
            }
            "prohibit" | "indent" | "wordparts" => {
                self.set_message_layout(&tag)?;
                Ok(None)
            }
            "font" => {
                self.set_message_font(&tag)?;
                Ok(None)
            }
            // The message text family: `print` (0x15ccb0), `ruby` (0x1618d0)
            // and `/ruby` (0x161a60) append to the current container's text
            // and publish it through the shared `TextRun` surface.
            "print" => Ok(self
                .print_text(host, &tag)?
                .then_some(VmYield::WaitUntil(self.now))),
            "ruby" => {
                self.open_ruby(&tag)?;
                Ok(None)
            }
            "/ruby" => Ok(self
                .close_ruby(host, &tag)?
                .then_some(VmYield::WaitUntil(self.now))),
            "rp" => {
                self.run_backlog_annotation(&tag)?;
                Ok(None)
            }
            other if host_map::callback_tag(other).is_some() => {
                self.update_callback(&tag)?;
                Ok(None)
            }
            "scetween" => {
                if let Some(kind) = tag.attr("type") {
                    if matches!(kind.as_ref(), "hide" | "show") {
                        // The delivery harness observes the ESC/BACK message
                        // hide/show edges through this named line: the animated
                        // scene's frame delta cannot separate the small alpha
                        // tween from its own motion (2026-12-09).
                        log::info!(
                            target: "crysirror_artemis",
                            "P2AScetween type={kind}"
                        );
                    }
                }
                self.update_scene_tween(&tag)?;
                Ok(None)
            }
            "save" => {
                self.write_save(host, &tag)?;
                Ok(None)
            }
            // The native `load` (handler RVA 0x15aa80) is the save manager's
            // read path; the container layer is implemented, the payload
            // layers below it are named in `load_save`.
            "load" => {
                self.load_save(host, &tag)?;
                Ok(None)
            }
            // The native `flip` (RVA 0x172810) tests the engine's stop flag and
            // calls the renderer's present; it reads no attribute at all. The
            // host presents one frame per step, so naming that boundary is the
            // whole contract -- attributes are ignored exactly as the native
            // body ignores its parameter.
            "flip" => Ok(None),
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
        Ok(())
    }

    /// Applies the dispatcher's `$` substitution to every attribute value.
    ///
    /// The native dispatcher walks the tag's whole attribute map before it
    /// resolves a handler — Lua tag filter or native body — and replaces each
    /// value whose leading bytes are `$` with the variable manager's
    /// expression answer (0x15550e..0x1556df iterates the map, 0x155531 counts
    /// the dollars, 0x155618 calls the accessor 0x13eaa0 and writes the answer
    /// back over the value at 0x155634). It is one pass per dispatch: a queued
    /// tag and an `e:tag` both arrive through 0x154e70, and the substitution
    /// runs once, not once per consumer (`system/ui.asb:333` is
    /// `uitrans 0="$t.time"`).
    ///
    /// A bare word of an `.iet` item is the positional argument at that slot
    /// (`[loading off logo]`), which is an attribute value in the native map,
    /// so it takes the same substitution. The surface itself is
    /// [`crate::expr`].
    fn expand_attributes(&self, tag: &mut Tag) -> Result<()> {
        // The error context borrows the tag, so the answers are collected
        // before the write-back touches it.
        let attrs = tag.attrs.clone();
        let mut answers: Vec<Option<String>> = Vec::with_capacity(attrs.len());
        for (name, value) in &attrs {
            let text = match value {
                Some(bytes) => bytes.as_slice(),
                None => name.as_bytes(),
            };
            if text.first() != Some(&b'$') {
                answers.push(None);
                continue;
            }
            let text = std::str::from_utf8(text).with_context(|| {
                format!(
                    "{}: tag `{}`: attribute value is not UTF-8 text, so the `$` \
                     expression reader cannot evaluate it",
                    tag.origin(),
                    tag.name
                )
            })?;
            answers.push(Some(self.eval_attribute(text, tag)?));
        }
        for ((name, value), answer) in tag.attrs.iter_mut().zip(answers) {
            let Some(answer) = answer else { continue };
            match value {
                Some(bytes) => *bytes = answer.into_bytes(),
                None => *name = answer,
            }
        }
        Ok(())
    }

    /// Applies the dispatcher's `$` substitution to one attribute value.
    ///
    /// The native dispatcher (0x155520..0x1555ed) counts the leading `$`
    /// bytes of every attribute value and replaces the value with the
    /// variable manager's expression answer before the handler runs; the
    /// expression surface is [`crate::expr`]. Values without a leading `$`
    /// pass through untouched.
    fn eval_attribute(&self, value: &str, tag: &Tag) -> Result<String> {
        crate::expr::substitute(value, self.bindings.variables()).with_context(|| {
            format!(
                "{}: tag `{}`: attribute expression `{value}`",
                tag.origin(),
                tag.name
            )
        })
    }

    /// Sets the running frame's item cursor; the native `if`/`goto` handlers
    /// write the same index into `[engine+0xac8]`, which the interpreter loop
    /// reads as the next item (0x14f845).
    fn seek_item(&mut self, index: usize, tag: &Tag) -> Result<()> {
        let frame = self
            .frames
            .last_mut()
            .with_context(|| format!("{}: no script frame to seek in", tag.origin()))?;
        ensure!(
            index <= frame.items.len(),
            "{}: branch target {index} is outside the running frame `{}` ({} items)",
            tag.origin(),
            frame.source,
            frame.items.len()
        );
        frame.at = index;
        Ok(())
    }

    /// Resolve one pack path through the `e:setMagicPath` table.
    ///
    /// The script layer writes `name→prefix` (`system/init.lua:530`) and
    /// addresses entries as `":name/rest"`; a name the table does not hold
    /// fails the consumer by name with both the key and the original path.
    fn resolve_pack_path(&self, tag: &Tag, file: &str) -> Result<String> {
        match self.bindings.resolve_magic_path(file) {
            MagicPath::Plain(plain) => Ok(plain),
            MagicPath::Resolved(resolved) => Ok(resolved),
            MagicPath::Unknown { name, path } => bail!(
                "{}: tag `{}`: magic path name `{name}` is not bound (path `{path}`); \
                 the script must call e:setMagicPath before the tag runs",
                tag.origin(),
                tag.name
            ),
        }
    }

    /// The names one layer image may carry under the native extension rule.
    ///
    /// The framework passes the image stem without an extension (`lyc
    /// file=":bg/bg99a"` resolves to `image/bg/bg99a`), and the native image
    /// manager appends the platform extension from `system/csv_windows.tbl`
    /// (`rule_ext` `.png`) — the same rule `e:bindSurface` applies. The pack
    /// stores the full name (`image/bg/bg99a.png`).
    fn layer_image_candidates(file: &str) -> Vec<String> {
        let mut candidates = vec![file.to_string()];
        if !file.contains('.') {
            candidates.push(format!("{file}.png"));
        }
        candidates
    }

    /// Resolves one layer image entry to the pack-relative name it carries.
    ///
    /// A miss is not a script error. The native handler (RVA 0x166f90) hands
    /// the name to the image manager and inserts the layer tree node
    /// (vtable `+0xb4`) without testing whether the entry exists; its only
    /// "file not found" report (`0x3dea24` pushed at 0x16759f) belongs to the
    /// arm with no `file` attribute (the solid-`color` layer). The retail
    /// `game_start` itself queues `lyc id="1" file=":bg/white"`
    /// (`system/ui.asb:357`) and no volume carries such an entry, so the
    /// retail build runs this miss and the stream continues. The caller keeps
    /// the node image-less and names the miss.
    fn open_layer_image(&self, file: &str) -> Result<Option<String>> {
        for candidate in Self::layer_image_candidates(file) {
            if self.pack.resolve(&candidate).is_some() {
                return Ok(Some(candidate));
            }
        }
        Ok(None)
    }

    fn create_layer(&mut self, host: &mut dyn HostServices, tag: &Tag) -> Result<()> {
        // The native handler (RVA 0x166f90) reads exactly six literals: `file`
        // (0x7d8a68), `width` (0x7d8014), `height` (0x7d801c), `color`
        // (0x7d8120), `mask` (0x7dea5c) and `id` (0x7de38c). `path` is not a
        // `lyc` field at all: the framework composes `path..file` in Lua
        // before it queues the tag (`system/adv/image.lua:29,41`), so it is
        // outside the native vocabulary like any other unknown attribute.
        tag.only(&["id", "file", "width", "height", "color", "mask"])?;
        for attribute in ["width", "height", "color", "mask"] {
            if let Some(value) = tag.attr(attribute) {
                bail!(
                    "{}: tag `lyc`: `{attribute}=\"{}\"` names a native field of the \
                     image-less layer path (handler 0x166f90); the adapter has no shared \
                     mapping for a solid-color or masked layer, so it refuses by name",
                    tag.origin(),
                    value
                );
            }
        }
        let id = tag.required_attr("id")?.into_owned();
        let handle = self.layer_handle(tag, &id)?;
        let file = self.resolve_pack_path(tag, &tag.required_attr("file")?.into_owned())?;
        // The delivery harness reads content edges from named lines: the
        // framework's `bg` maps to `lyc` calls, so the scene crossing is the
        // `bg17a` sheet appearing here (the animated scene's frame delta
        // cannot judge it, 2026-12-09).
        log::info!(
            target: "crysirror_artemis",
            "P2ALyc id={id} file={file}"
        );
        let z = self.layer_z(&id);
        let Some(file) = self.open_layer_image(&file)? else {
            // The native node exists with an empty sheet: nothing is drawn,
            // and later `lyprop`/`lydel` still address the id. The miss keeps
            // its name in `image_misses` and in the engine log.
            self.image_misses.insert(file.clone());
            log::warn!(
                target: "crysirror_artemis",
                "{}: tag `lyc`: the pack holds no {}; the native handler (0x166f90) \
                 inserts the layer without testing the entry, so the node stays \
                 image-less. The framework's own white sheet is `system/csv_windows.tbl` \
                 [\"white\"] = \":bg/bg99b\" (`image/bg/bg99b.png` is in the pack); the \
                 retail ASB literal `:bg/white` is not rewritten by the scripts",
                tag.origin(),
                Self::layer_image_candidates(&file)
                    .iter()
                    .map(|candidate| format!("`{candidate}`"))
                    .collect::<Vec<_>>()
                    .join(" or ")
            );
            self.layer_aliases.remove(&id);
            self.layers.insert(
                id,
                Layer {
                    handle,
                    z,
                    node: None,
                    properties: PropertySheet::default(),
                    text: MessageText::default(),
                },
            );
            return Ok(());
        };
        // The native layer draws the entry at its decoded extent. The sheet is
        // the pack entry the adapter mounted as the client asset provider, so
        // the sprite names that path and no per-frame copy exists.
        let [width, height] = host
            .image_metadata(self.client)
            .and_then(|metadata| metadata.size(&file))
            .with_context(|| format!("{}: tag `lyc` image `{file}`", tag.origin()))?;
        let asset = VfsPath::new(Mount::Asset, &file)
            .with_context(|| format!("{}: tag `lyc` image `{file}`", tag.origin()))?;
        let bounds = Rect {
            x: 0,
            y: 0,
            width,
            height,
        };
        let node = VisualNode {
            z,
            visual: Visual::Sprite(Sprite {
                asset,
                bounds,
                tint: Color([255, 255, 255, 255]),
            }),
        };
        self.layer_aliases.remove(&id);
        self.layers.insert(
            id,
            Layer {
                handle,
                z,
                node: Some(node.clone()),
                properties: PropertySheet::default(),
                text: MessageText::default(),
            },
        );
        host.submit(self.client, &[Command::PutVisual { id: handle, node }])
            .with_context(|| format!("{}: tag `lyc` scene submission", tag.origin()))?;
        Ok(())
    }

    /// The shared scene handle of one native layer id.
    ///
    /// An integer id keeps its two's-complement `i32` bits (batch 3's
    /// mapping: the corpus passes `-273` and the shared handle is `u32`); a
    /// path id gets an adapter-allocated handle
    /// (`SATD-artemis-layer-path`). Two distinct tree keys whose handles
    /// would coincide fail by name — the native tree keys them apart, and the
    /// flat scene handle cannot.
    fn layer_handle(&mut self, tag: &Tag, id: &str) -> Result<u32> {
        if let Ok(raw) = id.parse::<i64>() {
            if let Ok(value) = i32::try_from(raw) {
                let handle = value as u32;
                if let Some((other, _)) = self
                    .layers
                    .iter()
                    .find(|(key, layer)| layer.handle == handle && key.as_str() != id)
                {
                    bail!(
                        "{}: tag `{}`: `id=\"{id}\"` and the live node `{other}` both map to \
                         scene handle {handle}; the native tree keys them apart but the flat \
                         scene handle cannot",
                        tag.origin(),
                        tag.name
                    );
                }
                return Ok(handle);
            }
        }
        Ok(self.allocate_layer_handle())
    }

    fn allocate_layer_handle(&mut self) -> u32 {
        loop {
            let handle = self.next_layer_handle;
            self.next_layer_handle = handle.wrapping_add(1);
            if !self.layers.values().any(|layer| layer.handle == handle) {
                return handle;
            }
        }
    }

    /// Draw order of one node: the leading integer of the id path when there
    /// is one (`1.80.mw.adv` → 1, `500.100` → 500, `-273` → -273), otherwise
    /// the next adapter order. The native tree's sibling order is not
    /// established (`SATD-artemis-layer-path`).
    fn layer_z(&mut self, id: &str) -> i32 {
        if let Some(z) = leading_index(id) {
            return z;
        }
        let z = self.next_layer_z;
        self.next_layer_z += 1;
        z
    }

    /// The node key one layer name addresses.
    ///
    /// `lyrename` (handler RVA 0x168000) inserts the node it walked to under a
    /// second key (`to`, 0x1681fc) and never rewrites the node's own `id`, so
    /// the native tree holds one node under two names. The adapter keeps the
    /// node once and records the second name here; every lookup resolves
    /// through it. Chains are followed for a bounded number of hops so a
    /// pathological rename cannot loop.
    fn node_key(&self, id: &str) -> String {
        let mut key = id;
        for _ in 0..16 {
            match self.layer_aliases.get(key) {
                Some(next) if next.as_str() != key => key = next,
                _ => break,
            }
        }
        key.to_string()
    }

    /// The native `lyrename` (handler RVA 0x168000).
    ///
    /// The body reads two literals — `id` (0x7de38c) and `to` (0x7dea64) —
    /// and walks `id` through the layer tree (window vtable `+0xa0`, walker
    /// 0x1dc890). A walk that collects nothing logs「指定されたレイヤーが見つかり
    /// ません。」(0x3dea68, the literal immediately before `to`) and returns
    /// without inserting, so a missing id is not a script failure. Otherwise it
    /// copies the node handle and calls the same insert `lyc` uses (vtable
    /// `+0xb4`, 0x1681fc) with `to`, which is why the node answers to both keys
    /// while its own id stays as it was. The adapter records the second name as
    /// an alias on the one node instead of copying the node: a copy would carry
    /// its own sheet and diverge from the original on the first `lyprop`.
    fn rename_layer(&mut self, tag: &Tag) -> Result<()> {
        tag.only(&["id", "to"])?;
        let id = tag.required_attr("id")?.into_owned();
        let to = tag.required_attr("to")?.into_owned();
        let from = self.node_key(&id);
        if !self.layers.contains_key(&from) {
            log::warn!(
                target: "crysirror_artemis",
                "{}: tag `lyrename`: no layer `{id}` exists; the native walk collects \
                 nothing and logs 0x3dea68, so nothing is renamed",
                tag.origin()
            );
            return Ok(());
        }
        let target = self.node_key(&to);
        if target == from {
            // The walk resolves `to` to the node `id` already names: the tree
            // insert is already satisfied.
            return Ok(());
        }
        self.layer_aliases.insert(to, from);
        Ok(())
    }

    /// Creates the node for one id on first use, like the native tree lookup
    /// that copies the default container record. Only what the tags write is
    /// stored; the default record itself is not established
    /// (`SATD-artemis-message-text`).
    fn ensure_layer(&mut self, tag: &Tag, id: &str) -> Result<()> {
        if !self.layers.contains_key(&self.node_key(id)) {
            let handle = self.layer_handle(tag, id)?;
            let z = self.layer_z(id);
            self.layer_aliases.remove(id);
            // A text container the framework reuses after `lydel` keeps its
            // record (face/size/area); see `text_container_records`.
            let properties = self.text_container_records.remove(id).unwrap_or_default();
            self.layers.insert(
                id.to_string(),
                Layer {
                    handle,
                    z,
                    node: None,
                    properties,
                    text: MessageText::default(),
                },
            );
        }
        Ok(())
    }

    /// Applies one `lyprop` sheet (handler RVA 0x168e50).
    ///
    /// The handler resolves the `id` string through the layer-tree walk
    /// (window vtable `+0xa0`, walker 0x1dc890) and applies the property
    /// sheet to the nodes the walk collects; an unresolved id collects
    /// nothing and the handler returns when the node vector is empty (tested
    /// at 0x569067). Only `alpha` and the text-container fields have shared
    /// destinations today: the retained `Sprite` tint (the tween parser
    /// divides `alpha` by 255.0 at 0x85be00, so the sheet value is 0–255)
    /// and the `TextRun` fields the same sheet names (`left`/`top`/`size`/
    /// `color`/`alpha`/`face`). Everything else is stored verbatim on the
    /// node (`SATD-artemis-layer-and-tween`).
    fn apply_layer_properties(
        &mut self,
        host: &mut dyn HostServices,
        tag: &Tag,
    ) -> Result<bool> {
        tag.only(LYPROP_ATTRIBUTES)?;
        let Some(id) = tag.attr("id").map(|id| id.into_owned()) else {
            return Ok(false);
        };
        // Device-observable visibility edge, logged before any layer-existence
        // gate: the delivery harness judges in-scene key pulses (ESC hide /
        // BACK show) through this line, because an animated scene's frame
        // delta cannot separate a small window toggle from its own motion
        // (2026-12-09).
        if let Some(visible) = tag.attr("visible") {
            log::info!(
                target: "crysirror_artemis",
                "P2AVisibility id={id} visible={visible}"
            );
        }
        let mut alpha = None;
        if let Some(raw) = tag.attr("alpha") {
            // The handler parses the sheet through one shared reader, not per
            // field: `alpha` is looked up by name (push 0x7d8060 at 0x169de2,
            // map read 0x582730 at 0x169e0b), the value goes through `atof`
            // (0x6c879f, call 0x169e1f), the quotient is divided by the
            // 255.0 constant at 0x85bd48 (0x169e24) and stored as a float
            // (0x169e31). So the field is a float with `atof`'s tolerance,
            // not an integer: `mw_alpha` sends `alpha=(p)` where `p` is
            // `repercent(conf.mw_alpha, 255)` and can be `false`
            // (`system/extend/adv_mw.lua:85-91`), which `atof` reads as 0.
            let value = atof(&raw).round();
            ensure!(
                (0.0..=255.0).contains(&value),
                "{}: tag `lyprop`: `alpha={value}` is outside 0..=255 \
                 (the handler divides alpha by 255.0 at 0x85bd48 and the shared \
                 tint is one byte per channel)",
                tag.origin()
            );
            alpha = Some(value as u8);
        }
        let node_key = self.node_key(&id);
        let Some(layer) = self.layers.get_mut(&node_key) else {
            // The native walk over an absent node applies nothing (the node
            // vector is tested at 0x569067) and never fails; keep the same
            // tolerance as `lydel`. The sheet is still recorded because the
            // native tree *does* hold the parent a dotted id names (see
            // `detached_sheets`): the button placement `csvbtn3` tags on
            // `500.bt.2` is the only origin its image child has.
            let sheet = self.detached_sheets.entry(id).or_default();
            for (name, value) in &tag.attrs {
                sheet.values.insert(
                    name.clone(),
                    value
                        .as_deref()
                        .map(|bytes| String::from_utf8_lossy(bytes).into_owned())
                        .unwrap_or_default(),
                );
            }
            return Ok(false);
        };
        for (name, value) in &tag.attrs {
            layer.properties.values.insert(
                name.clone(),
                value
                    .as_deref()
                    .map(|bytes| String::from_utf8_lossy(bytes).into_owned())
                    .unwrap_or_default(),
            );
        }
        let is_text = !layer.text.is_empty()
            || layer
                .node
                .as_ref()
                .is_some_and(|node| matches!(node.visual, Visual::Text(_)));
        if is_text {
            return self.publish_message_text(host, tag, &id);
        } else if let Some(alpha) = alpha {
            if let Some(node) = layer.node.as_ref() {
                let mut node = node.clone();
                if let Visual::Sprite(sprite) = &mut node.visual {
                    sprite.tint.0[3] = alpha;
                }
                let handle = layer.handle;
                host.submit(self.client, &[Command::PutVisual { id: handle, node }])
                    .with_context(|| format!("{}: tag `lyprop` scene submission", tag.origin()))?;
            }
        }
        Ok(false)
    }

    /// Starts one `lytween` animation (handler RVA 0x16c600).
    ///
    /// The body reads exactly the literals listed in [`Tween`] plus the
    /// framework's own transport fields: `sys` (set by `systween`,
    /// `system/adv/image.lua:449-453`) and `event` (read by
    /// `get_tweentime`, `image.lua:502-506`) ride the tag because `tween`
    /// hands `tcopy(param)` on unchanged, and the native body has no literal
    /// for either. A field outside that set fails by name: the adapter does
    /// not drop an animation instruction it has not established, and the
    /// title path needs none of the loop/repeat/callback fields.
    fn begin_tween(&mut self, tag: &Tag) -> Result<()> {
        tag.only(TWEEN_ATTRIBUTES)?;
        let id = tag.required_attr("id")?.into_owned();
        let param = tag.required_attr("param")?.into_owned();
        ensure!(
            TWEEN_PARAMS.contains(&param.as_str()),
            "{}: tag `lytween`: `param=\"{param}\"` is none of {TWEEN_PARAMS:?}; the handler \
             folds exactly those six names into the `lyprop` sheet (0x7d8060/0x7d8008/0x7d8010/\
             0x7d8110/0x7d8118/0x7d8068)",
            tag.origin()
        );
        let from = self.tween_number(tag, "from")?;
        let to = self.tween_number(tag, "to")?;
        // `time` and `msec` are two keys of one duration: the body reads
        // `time` (0x7de434) and falls back to `msec` (0x7de780) when it is
        // absent, then parses the chosen key with `atoi` (0x6cbcef).
        let time = match (tag.int("time")?, tag.int("msec")?) {
            (Some(value), _) => value,
            (None, Some(value)) => value,
            (None, None) => 0,
        };
        ensure!(
            time >= 0,
            "{}: tag `lytween`: `time`/`msec` {time} is negative; the native reader parses an \
             unsigned millisecond count",
            tag.origin()
        );
        let delay = tag.int("delay")?.unwrap_or(0);
        ensure!(
            delay >= 0,
            "{}: tag `lytween`: `delay` {delay} is negative",
            tag.origin()
        );
        let ease = match tag.attr("ease").as_deref() {
            None | Some("none") => TweenEase::Linear,
            Some("easeout_quad") => TweenEase::OutQuad,
            Some(other) => bail!(
                "{}: tag `lytween`: `ease=\"{other}\"` is not modelled; the handler compares \
                 thirty curve names at 0x3de59c..0x3de76c and this build states only the \
                 linear shape and `easeout_quad` (SATD-artemis-tween-easing)",
                tag.origin()
            ),
        };
        // The completion command is captured from the same record: the body
        // checks `file` (0x3d8a68), `label` (0x3de200) and `handler`
        // (0x3de208) at 0x16e828..0x16e8a6 and, when one is set, builds the
        // deferred tag at 0x16e8eb..0x16e920. The tag name is the wrapper's
        // `handler='calllua'` (`system/adv/system.lua:205,217`), so the
        // callback cannot dispatch without it.
        let completion = match tag.attr("handler") {
            Some(handler) => {
                ensure!(
                    !handler.is_empty(),
                    "{}: tag `lytween`: `handler` is empty; the native body stores the tag name \
                     the completion dispatches (0x3de208) and an empty one resolves no handler",
                    tag.origin()
                );
                let mut attrs = Vec::new();
                for key in ["file", "label", "function", "sys"] {
                    if let Some(value) = tag.attr_bytes(key) {
                        attrs.push((key.to_string(), Some(value.to_vec())));
                    }
                }
                Some(TweenCompletion {
                    handler: handler.into_owned(),
                    attrs,
                })
            }
            None => {
                for key in ["file", "label", "function"] {
                    ensure!(
                        tag.attr(key).is_none(),
                        "{}: tag `lytween`: `{key}` names a completion callback but the record \
                         has no `handler` to dispatch it through; the native body captures the \
                         command when any of `file`/`label`/`handler` is present \
                         (0x16e828..0x16e8a6), and only the wrapper's `handler='calllua'` \
                         supplies the tag name (SATD-artemis-tween-completion)",
                        tag.origin()
                    );
                }
                None
            }
        };
        let record = Tween {
            id,
            param,
            from,
            to,
            start: self.now,
            delay: delay as u64,
            time: time as u64,
            ease,
            completion,
        };
        // The native record is built and validated the same way on both
        // paths; only the destination differs. With the set open the record
        // joins `[engine+0x3608]` (0x16de96 links it into the set, 0x16e6b2
        // records its id in `[engine+0x360c]`) and the node's own start call
        // at vtable `+0x50` is skipped; otherwise it starts on the node.
        if self.tween_set {
            self.deferred_tweens.push(record);
        } else {
            self.tweens.push(record);
        }
        Ok(())
    }
    /// One `from`/`to` value of a tween, parsed the way the native body does.
    ///
    /// The handler calls `atof` (0x6c879f) on both literals, so a trailing
    /// fraction is accepted.
    fn tween_number(&self, tag: &Tag, key: &str) -> Result<f64> {
        let raw = tag.required_attr(key)?;
        raw.trim().parse::<f64>().with_context(|| {
            format!(
                "{}: tag `lytween`: `{key}=\"{raw}\"` is not a number (the handler reads it with \
                 atof at 0x6c879f)",
                tag.origin()
            )
        })
    }

    /// Removes the animations of one layer (`lytweendel`, handler 0x16eb50).
    fn end_tweens(&mut self, tag: &Tag) -> Result<()> {
        tag.only(&["id"])?;
        let id = tag.required_attr("id")?.into_owned();
        self.tweens.retain(|tween| tween.id != id);
        self.deferred_tweens.retain(|tween| tween.id != id);
        Ok(())
    }

    /// Opens the native tween set (handler 0x16f140, 0xc0 bytes, `ret 8`).
    ///
    /// The body reads no attribute: when `[engine+0x3608]` is null it
    /// allocates a 0x18-byte record (vtable 0x7d734c, an empty list sentinel
    /// at `+4`, the sentinel self-linked at 0x16f1de/0x16f1e0) and stores it.
    /// A second `tweenset` while it exists is the same state, so the call is
    /// idempotent. The framework uses the pair to run several tweens on one
    /// property at once (`system/extend/image_fg.lua:296-300`,
    /// `system/adv/image.lua:522-545`).
    fn open_tween_set(&mut self, tag: &Tag) -> Result<()> {
        tag.only(&[])?;
        self.tween_set = true;
        Ok(())
    }

    /// Closes the native tween set (handler 0x16f200).
    ///
    /// The body reads `[engine+0x3608]`; with the cell clear it returns at
    /// 0x16f238 without doing anything. Otherwise it destroys the record
    /// (`0x1356c0`), clears the cell (0x16f243) and walks the id list at
    /// `[engine+0x360c]`. The adapter keeps the same two cells: the close
    /// starts the records the set accumulated, all at the close's clock, so a
    /// batch animates together.
    fn close_tween_set(&mut self, tag: &Tag) -> Result<()> {
        tag.only(&[])?;
        if !self.tween_set {
            return Ok(());
        }
        self.tween_set = false;
        let now = self.now;
        for mut tween in std::mem::take(&mut self.deferred_tweens) {
            tween.start = now;
            self.tweens.push(tween);
        }
        Ok(())
    }

    /// The message-text line break (`rt`, handler 0x15d3a0, 0x200 bytes).
    ///
    /// It is `改行` in the framework (`system/adv/message.lua:166-168`
    /// `rt2()` tags `rt` with `omitblankline="1"`; `system/adv/adv.lua:487-489`
    /// prints a line and then breaks it). The handler reads one literal,
    /// `omitblankline` (0x7de4c4): when it is present and its text differs from
    /// `"0"` (0x4aa770 against 0x7d7f1c, negated at 0x15d457) it calls
    /// `[engine+0x10]+0x5c` through vtable `+0xd4` with `true`, and with
    /// `false` in every other case. It then appends a copy of its own tag to
    /// the current container's command vector
    /// (`[[engine+0x74]+4][[engine+0x3450]]`, 0x40-byte records built with
    /// vtable 0x7d7148), i.e. the break is a queued command for the container
    /// the adapter's `MessageText` already models.
    fn break_text_line(&mut self, host: &mut dyn HostServices, tag: &Tag) -> Result<bool> {
        tag.only(host_map::RT_ATTRIBUTES)?;
        self.omit_blank_line = match tag.attr("omitblankline") {
            Some(value) => value != "0",
            None => false,
        };
        let container = self.current_container(tag)?;
        self.ensure_layer(tag, &container)?;
        let key = self.node_key(&container);
        self.layers
            .get_mut(&key)
            .expect("the container node was ensured above")
            .text
            .push_plain("\n");
        self.publish_message_text(host, tag, &container)
    }

    /// Advances every running animation by the current frame.
    ///
    /// Each sampled value is published the way the animation's own completion
    /// does it: the native body synthesises a `lyprop` for the layer (the
    /// literal at 0x16e969) and dispatches it, so the sheet write, the sprite
    /// tint and the shared `PutVisual` all go through one path. A record that
    /// captured a completion command dispatches it once, on the frame the
    /// interpolation reaches its end (0x16e8eb..0x16e920).
    fn advance_tweens(&mut self, host: &mut dyn HostServices) -> Result<Option<VmYield>> {
        if self.tweens.is_empty() {
            return Ok(None);
        }
        let now = self.now;
        // The list is cloned before the writes: publishing a value is a
        // `&mut self` operation (it re-`PutVisual`s the node), so the running
        // records cannot be borrowed across it.
        let running: Vec<(usize, Tween)> = self.tweens.iter().cloned().enumerate().collect();
        let mut finished = Vec::new();
        for (index, tween) in running {
            let (value, done) = tween.sample(now);
            let tag = Tag {
                name: "lyprop".to_string(),
                attrs: vec![
                    ("id".to_string(), Some(tween.id.clone().into_bytes())),
                    (
                        tween.param.clone(),
                        Some(tween.publish(value).into_bytes()),
                    ),
                ],
                source: "lytween".to_string(),
                line: None,
                index: self.queued_index,
                label: self.label.clone(),
            };
            self.apply_layer_properties(host, &tag)?;
            if done {
                finished.push((index, tween));
            }
        }
        // The records retire before their completions dispatch, so a callback
        // that starts or deletes an animation sees the finished one gone.
        for (index, _) in finished.iter().rev() {
            self.tweens.remove(*index);
        }
        for (_, tween) in finished {
            let Some(completion) = tween.completion else {
                continue;
            };
            let tag = Tag {
                name: completion.handler,
                attrs: completion.attrs,
                source: format!("lytween `{}` completion", tween.param),
                line: None,
                index: self.queued_index,
                label: self.label.clone(),
            };
            if let Some(yielded) = self.run_tag(host, tag, Origin::Queue)? {
                return Ok(Some(yielded));
            }
        }
        Ok(None)
    }

    /// Runs the input pump: layer hits, then the `setonpush` records.
    ///
    /// Native shape: the tick samples input every frame and dispatches the
    /// registrations the script stored. A pointer move sends `rollout` to the
    /// layer it left and `rollover` to the layer it entered; a press sends
    /// `click` to the layer under it; a key press sends the `setonpush` record
    /// of that key code. The order matters and is what the framework's own
    /// guards encode: `btn_clickex` records the pressed button in
    /// `flg.btnclick` (`system/ui/button.lua:159-172`) and
    /// `setonpush_calllua` refuses a click key with no `flg.btnclick`
    /// (`system/adv/keyconfig.lua:147-151`), so the layer event has to run
    /// before the key push. The hit test itself is the pump's model
    /// (`SATD-artemis-event-callbacks`): the native walk is not located, so a
    /// candidate layer contributes the rectangle its sheet states — `clip`'s
    /// width and height at the origin of its nearest ancestor with `left`/`top`.
    fn pump_input(&mut self) -> Result<()> {
        if self.layer_events.is_empty() && self.callbacks.is_empty() {
            return Ok(());
        }
        let hit = self.hit_test(self.input.pointer_x, self.input.pointer_y)?;
        if hit != self.hover {
            if let Some(left) = self.hover.clone() {
                self.fire_layer_event(host_map::NativeEvent::Rollout, &left)?;
            }
            if let Some(entered) = hit.clone() {
                self.fire_layer_event(host_map::NativeEvent::Rollover, &entered)?;
            }
            self.hover = hit.clone();
        }
        if self.input.buttons_pressed & POINTER_BUTTON != 0 {
            if let Some(pressed) = hit {
                self.fire_layer_event(host_map::NativeEvent::Click, &pressed)?;
            }
        }
        // The key family fires the records of the keys pressed this step; a
        // record whose code has no shared button (`124`/`125`, the touch and
        // pad blocks) cannot be pressed through `InputFrame` and is skipped.
        let pressed = self.input.buttons_pressed;
        let codes: Vec<i64> = self
            .callbacks
            .keys()
            .filter(|(event, _)| *event == host_map::NativeEvent::Push)
            .map(|(_, code)| *code)
            .collect();
        for code in codes {
            // The canonical bit and any host surrogate press the code
            // (`host_map::SURROGATE_KEYS`: TAB→F7 SAVE, SHIFT→F8 LOAD).
            if host_map::key_press_mask(code).is_some_and(|bit| pressed & bit != 0) {
                self.fire_key_push(code)?;
            }
        }
        Ok(())
    }

    /// Dispatches one registered `lyevent` handler with the tag it stored.
    ///
    /// The native registration publishes the tag copy on the layer object
    /// (0x16a9b7); the pump hands that copy back to the dispatcher, whose
    /// `handler="calllua"` names the route. Calling the function directly is
    /// the same body: `calllua` reads one field, `function`, and passes the
    /// whole table (0x158080).
    fn fire_layer_event(
        &mut self,
        event: host_map::NativeEvent,
        id: &str,
    ) -> Result<()> {
        let Some(record) = self.layer_events.get(&(event, id.to_string())).cloned() else {
            return Ok(());
        };
        let tag = Tag {
            name: "calllua".to_string(),
            attrs: record.attrs,
            source: format!("lyevent `{}`", event.stem()),
            line: None,
            index: self.queued_index,
            label: self.label.clone(),
        };
        log::debug!(
            target: "crysirror_artemis",
            "lyevent `{}`: dispatching layer {id} to handler {}",
            event.stem(),
            record.handler
        );
        self.invoke_lua_handler(&record.handler, &tag)
    }

    /// Dispatches the `setonpush` record of one Artemis key code.
    fn fire_key_push(&mut self, code: i64) -> Result<()> {
        let Some(record) = self
            .callbacks
            .get(&(host_map::NativeEvent::Push, code))
            .cloned()
        else {
            return Ok(());
        };
        let Some(function) = record
            .attrs
            .iter()
            .find(|(name, _)| name.as_str() == "function")
            .and_then(|(_, value)| value.as_deref())
            .map(|value| String::from_utf8_lossy(value).into_owned())
        else {
            bail!(
                "setonpush key {code}: the record names no `function`; the native pump hands the \
                 stored tag to the dispatcher, whose `handler` field needs one"
            );
        };
        let tag = Tag {
            name: "calllua".to_string(),
            attrs: record.attrs,
            source: format!("setonpush key {code}"),
            line: None,
            index: self.queued_index,
            label: self.label.clone(),
        };
        self.invoke_lua_handler(&function, &tag)
    }

    /// One Lua function by the name a `function` attribute carries.
    ///
    /// A dotted name is a table path, not a global key. The scenario executor
    /// writes `["function"] = "tags."..p[1]`
    /// (`system/adv/mainloop.lua:186-190`) and `tags` is a plain Lua table
    /// (`system/extend/script.lua:80` `function tags.ex`), so `tags.ex` can
    /// only resolve by walking `tags` then `ex`. The engine resolves it that
    /// way: the shared name-to-function helper (RVA 0x1bc7a0) builds the
    /// one-character string `.` (literal 0x3d1f90, `push 1` / `push 0x7d1f90`
    /// at 0x1bc80e/0x1bc810) and hands the name to the split at 0x1bc84d; the
    /// `calllua` handler calls the same helper (0x1580f1) and the event
    /// trigger does too (0x14698f). An unresolvable path answers `Nil` and the
    /// caller reports it by name.
    fn lua_function(&self, name: &str) -> Value {
        let mut parts = name.split('.');
        let Some(first) = parts.next() else {
            return Value::Nil;
        };
        let mut value = self.lua.global(first);
        for part in parts {
            let Value::Table(table) = value else {
                return Value::Nil;
            };
            match self.lua.get_field(table, part) {
                Ok(next) => value = next,
                Err(_) => return Value::Nil,
            }
        }
        value
    }

    /// Calls one Lua function with the tag table, as the `calllua` handler
    /// does (RVA 0x158080): one attribute is read — `function` — and the tag's
    /// own map becomes the call's table argument.
    fn invoke_lua_handler(&mut self, name: &str, tag: &Tag) -> Result<()> {
        let function = self.lua_function(name);
        ensure!(
            matches!(function, Value::Function(_)),
            "{}: `handler` names `{name}`, which is not a Lua function",
            tag.origin()
        );
        let command = self.command_table(tag)?;
        self.sync_host_state();
        self.lua
            .call(
                &function,
                vec![self.bindings.object(), command],
                &mut self.bindings,
            )
            .with_context(|| format!("{}: handler `{name}` failed", tag.origin()))?;
        self.drain_host_requests()?;
        Ok(())
    }

    /// The registered layer under one stage point, if any.
    ///
    /// Candidates are the layers with a `lyevent` registration; the topmost is
    /// the one with the greatest draw order and, on a tie, the greatest id.
    /// The native sibling order of a path tree is not established
    /// (`SATD-artemis-layer-path`), so a tie is broken by the key instead of
    /// guessed at.
    ///
    /// A layer the tree switched off is not a candidate. `title_page`
    /// (`system/ui/title.lua:96-107`) toggles `visible` on the two parents
    /// `500.bt`/`500.ex` only, while `csvbtn3` registers every row of
    /// `csv.ui_title` on its own child layer (`system/ui/button.lua:100`), so
    /// both pages stay registered and their rectangles overlap: `bt_load` is
    /// `497,628 200x67` and the other page's `bt_cg` is `512,628 168x67`
    /// (`system/csv_android.tbl:589`, `:596`). Without the inherited
    /// `visible`, a press meant for one page lands on the hidden page's
    /// button. The retail data fixes the inheritance: the parent is the only
    /// node the page switch writes.
    fn hit_test(&self, x: i32, y: i32) -> Result<Option<String>> {
        let mut ids: BTreeSet<&String> = BTreeSet::new();
        for (_, id) in self.layer_events.keys() {
            ids.insert(id);
        }
        let mut best: Option<(&String, i32)> = None;
        for id in ids {
            if self.layer_hidden(id) {
                continue;
            }
            let Some((left, top, width, height)) = self.layer_rect(id)? else {
                continue;
            };
            if i64::from(x) < left
                || i64::from(y) < top
                || i64::from(x) >= left + width
                || i64::from(y) >= top + height
            {
                continue;
            }
            let z = self
                .layers
                .get(&self.node_key(id))
                .map(|layer| layer.z)
                .unwrap_or(0);
            let better = match best {
                None => true,
                Some((chosen, chosen_z)) => (z, id.as_str()) > (chosen_z, chosen.as_str()),
            };
            if better {
                best = Some((id, z));
            }
        }
        Ok(best.map(|(id, _)| id.clone()))
    }

    /// Whether a layer or one of its ancestors states `visible="0"`.
    ///
    /// `lyprop visible` writes the parent a page switch toggles
    /// (`system/ui/title.lua:96-107`); a child inherits it, which is the only
    /// shape the retail page switch can mean.
    fn layer_hidden(&self, id: &str) -> bool {
        let hidden = |key: &str| {
            self.sheet(key)
                .and_then(|sheet| sheet.get("visible"))
                .is_some_and(|value| value.trim() == "0")
        };
        if hidden(id) {
            return true;
        }
        let mut current = id;
        while let Some((parent, _)) = current.rsplit_once('.') {
            if hidden(parent) {
                return true;
            }
            current = parent;
        }
        false
    }

    /// The property sheet of one id: a live layer's, or the one `lyprop`
    /// stored for an id that has no node (`detached_sheets`).
    fn sheet(&self, key: &str) -> Option<&PropertySheet> {
        self.layers
            .get(&self.node_key(key))
            .map(|layer| &layer.properties)
            .or_else(|| self.detached_sheets.get(key))
    }

    /// The stage rectangle of one layer.
    ///
    /// The origin is the layer's own `left`/`top` or, when it has none, the
    /// nearest ancestor path that states one: `csvbtn3` places a button by
    /// tagging the parent (`system/ui/button.lua:63`) while the image child
    /// (`500.bt.2.0`) carries only `clip`. The extent is the `clip` rectangle's
    /// width and height — the source-image crop the button image is drawn
    /// through (`clip="0,0,136,66"`, `csv_android.tbl:586`) — or the uploaded
    /// image size when no clip is stated.
    ///
    /// A layer with neither an origin nor an extent has no established hit
    /// area and is skipped, not silently treated as a point at the origin.
    fn layer_rect(&self, id: &str) -> Result<Option<(i64, i64, i64, i64)>> {
        let value = |key: &str, name: &str| -> Option<i64> {
            self.sheet(key)?
                .get(name)
                .and_then(|raw| raw.trim().parse::<i64>().ok())
        };
        let Some(left) = value(id, "left").or_else(|| self.ancestor_value(id, "left")) else {
            return Ok(None);
        };
        let Some(top) = value(id, "top").or_else(|| self.ancestor_value(id, "top")) else {
            return Ok(None);
        };
        let clip = self
            .sheet(id)
            .and_then(|sheet| sheet.get("clip"))
            .map(str::trim)
            .filter(|clip| !clip.is_empty());
        let (width, height) = match clip {
            Some(clip) => {
                let parts: Vec<i64> = clip
                    .split(',')
                    .filter_map(|part| part.trim().parse::<i64>().ok())
                    .collect();
                ensure!(
                    parts.len() == 4,
                    "layer `{id}`: `clip=\"{clip}\"` is not `x,y,width,height`; the hit area needs \
                     the crop's extent"
                );
                (parts[2], parts[3])
            }
            None => {
                let Some(node) = self
                    .layers
                    .get(&self.node_key(id))
                    .and_then(|layer| layer.node.as_ref())
                else {
                    return Ok(None);
                };
                match &node.visual {
                    Visual::Sprite(sprite) => {
                        (i64::from(sprite.bounds.width), i64::from(sprite.bounds.height))
                    }
                    _ => return Ok(None),
                }
            }
        };
        Ok((width > 0 && height > 0).then_some((left, top, width, height)))
    }

    /// The first `left`/`top` a dotted id's ancestors state.
    fn ancestor_value(&self, id: &str, name: &str) -> Option<i64> {
        let mut current = id;
        while let Some((parent, _)) = current.rsplit_once('.') {
            if let Some(value) = self
                .sheet(parent)
                .and_then(|sheet| sheet.get(name))
                .and_then(|raw| raw.trim().parse::<i64>().ok())
            {
                return Some(value);
            }
            current = parent;
        }
        None
    }

    fn remove_layer(&mut self, host: &mut dyn HostServices, tag: &Tag) -> Result<()> {
        tag.only(&["id"])?;
        let Some(id) = tag.attr("id").map(|id| id.into_owned()) else {
            return Ok(());
        };
        // The native `lydel` handler (RVA 0x167e80) does not parse `id` with
        // `atoi`: it hands the string to the layer-tree walker (0x1dc890),
        // which resolves the id path against the native layer tree and erases
        // the named node's subtree. The retail corpus measures that range:
        // `ui.asb` `game_start` (items 236-240) deletes `1`, `500`, `600`,
        // `ui` and `titlecache` to clear the whole per-name namespaces — the
        // title's `500.*` buttons/logo and the scene's `1.*` layers — before
        // `reset2` starts the game, and `title_page`
        // (`system/ui/title.lua:96-107`) toggles the parent layers `500.bt`/
        // `500.ex` that exist here only as dotted prefixes. A path that names
        // no node erases nothing. Whether the erase also spans *siblings* of
        // the named node (if the walker collects a chain) is still not
        // established (`SATD-artemis-layer-path`).
        let key = self.node_key(&id);
        let prefix = format!("{key}.");
        let doomed: Vec<String> = self
            .layers
            .keys()
            .filter(|candidate| *candidate == &key || candidate.starts_with(&prefix))
            .cloned()
            .collect();
        for doomed_key in doomed {
            let layer = self
                .layers
                .remove(&doomed_key)
                .expect("the key was collected from the layer map");
            // The message-container record is not part of the layer tree. Its
            // face marks a text container (`font` writes it,
            // `system/init.lua:443`); park the sheet so a later `font`/`print`
            // on the same id reads the record the framework's one-time
            // `set_textfont` guard assumes is still there
            // (`system/adv/system.lua:189-216`).
            if layer.properties.values.contains_key("face") {
                self.text_container_records
                    .insert(doomed_key.clone(), layer.properties.clone());
            }
            // The node is gone, so every second key `lyrename` gave it names
            // nothing any more; the adapter keeps the store consistent instead
            // of leaving a dangling alias.
            self.layer_aliases.retain(|_, target| *target != doomed_key);
            host.submit(self.client, &[Command::RemoveVisual { id: layer.handle }])
                .with_context(|| format!("{}: tag `lydel` scene submission", tag.origin()))?;
        }
        // The nodes carry their events and their parent property sheets; the
        // subtree erase takes those too (the sheets feed the hit test's
        // ancestor origins and `visible` inheritance).
        self.detached_sheets
            .retain(|candidate, _| candidate != &key && !candidate.starts_with(&prefix));
        self.layer_events
            .retain(|(_, candidate), _| candidate != &key && !candidate.starts_with(&prefix));
        Ok(())
    }

    /// Stores one `lyevent` registration.
    ///
    /// The native tag carries **one** event per tag: `type` names it and
    /// `function` names the Lua handler the engine would `calllua`. The retail
    /// writer is the framework wrapper `lyevent(param)`
    /// (`system/adv/keyconfig.lua:442-498`), which expands one call into a tag
    /// per present `click`/`over`/`out`/`drag` key with
    /// `handler="calllua"`, `mode = param.mode or "init"` and
    /// `["function"] = p.click`/`p.over`/`p.out` (bracket form: `function` is a
    /// Lua keyword). The handler body (RVA 0x16a460, registered for the name at
    /// 0x14ad41) pushes exactly four attribute names: `id` (0x3de38c), `type`
    /// (0x3de37c) matched against the six event names (0x3deb54..0x3deb80),
    /// `mode` (0x3de2b0) and `penetration` (0x3deb88); it copies the whole tag
    /// (`0x16aa71` reserves 0x40 bytes and `0x5510c0` takes the tag) before it
    /// publishes the event on the layer's vtable `+0x80` (0x16a9b7), so
    /// `function` and the framework's own `name`/`key`/`no` ride along in the
    /// record untouched.
    ///
    /// The wrapper hands on `local p = tcopy(param)` (`system/adv/func.lua:
    /// 211-217`), so a retail tag also carries the caller's sibling
    /// `click`/`over`/`out`/`dragin`/`drag`/`dragout` keys (`csvbtn3` sends
    /// all three event keys, `system/ui/button.lua:100`); they are the
    /// wrapper's input fields, never handler fields, and are accepted here for
    /// that reason. `mode` has four established values — `init` (0x3de518),
    /// `reset` (0x3d8538), `enable` (0x3deb94), `disable` (0x3deb9c) — and only
    /// the `init` registration is modelled; the other three fail by name
    /// (`SATD-artemis-event-callbacks`).
    fn register_layer_event(&mut self, tag: &Tag) -> Result<()> {
        tag.only(&[
            "id",
            "type",
            "function",
            "handler",
            "mode",
            "penetration",
            "name",
            "key",
            "no",
            "click",
            "over",
            "out",
            "dragin",
            "drag",
            "dragout",
        ])?;
        let id = tag.required_attr("id")?.into_owned();
        let kind = tag.required_attr("type")?.into_owned();
        let event = LAYER_EVENT_ATTRIBUTES
            .iter()
            .find(|(name, _)| *name == kind)
            .map(|(_, event)| *event)
            .with_context(|| {
                format!(
                    "{}: tag `lyevent`: `type=\"{kind}\"` is none of {}",
                    tag.origin(),
                    LAYER_EVENT_ATTRIBUTES
                        .iter()
                        .map(|(name, _)| format!("`{name}`"))
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            })?;
        let handler = tag.required_attr("function")?.into_owned();
        let mode = tag.attr("mode").map(|mode| mode.into_owned()).unwrap_or_default();
        ensure!(
            mode.is_empty() || mode == "init",
            "{}: tag `lyevent`: `mode=\"{mode}\"` is not the `init` registration shape \
             (`btnstat`'s enable/disable form is not established)",
            tag.origin()
        );
        let penetration = tag
            .attr("penetration")
            .map(|value| value != "0")
            .unwrap_or(false);
        self.layer_events.insert(
            (event, id),
            LayerEvent {
                handler,
                penetration,
                attrs: tag.attrs.clone(),
            },
        );
        Ok(())
    }

    /// The native sound records.
    ///
    /// `splay` (handler RVA 0x173bd0) reads `loop`, `buffer`, `file`, `gain`,
    /// `pan` and `time`. `loop` is compared as text with `"0"` (0x4aa770
    /// against the 0x7d7f1c literal), so an absent key and every text other
    /// than `"0"` loop; `gain` is the per-mille amplitude
    /// `system/media/sound.lua:125-133` produces (0..1000, 1000 = unity) and
    /// `pan` the -1000..1000 position `sound_pan` (`...:99-122`, 0 = centre).
    /// Both are installed on the sound object through 0x53d080 / 0x53d210 only
    /// when the key is present, so an absent key keeps the loader default
    /// (unity / centre). `time` is `atoi` (0x6cbcef) and reaches the play call
    /// 0x6146c0 as its fade; `buffer` is `atoi` and reaches the loader
    /// 0x614230 as its third argument, defaulting to 0.
    ///
    /// `seplay` (0x175280, shared by `voice` through the 0x176e17 call) reads
    /// the same `loop`/`buffer`/`file`/`gain` and adds `id`/`skippable`; it
    /// has no `pan` and no `time` literal, so `time` is wrapper transport
    /// there (`system/media/sound.lua:91`).
    ///
    /// `sxfade` (0x174490) is the same file/loop/gain/pan/time record as
    /// `splay` with the previous voice still live
    /// (`system/media/bgm.lua:36-38` picks it over `splay` while `scr.bgm.file`
    /// is set), so it runs here with the cross-fade reading as the `time`
    /// fade-in the shared `PlayResource` already carries.
    fn play_audio(&mut self, host: &mut dyn HostServices, tag: &Tag) -> Result<()> {
        let (channel, vocabulary) = match tag.name.as_str() {
            "splay" => (BGM_CHANNEL, host_map::SPLAY_ATTRIBUTES),
            "sxfade" => (BGM_CHANNEL, host_map::SXFADE_ATTRIBUTES),
            "seplay" => (SFX_CHANNEL, host_map::SEPLAY_ATTRIBUTES),
            _ => (VOICE_CHANNEL, host_map::SEPLAY_ATTRIBUTES),
        };
        tag.only(vocabulary)?;
        let file = tag.required_attr("file")?.into_owned();
        let file = self.resolve_pack_path(tag, &file)?;
        let bytes = self.pack.open(&file).with_context(|| {
            format!(
                "{}: tag `{}`: the pack holds no `{file}`",
                tag.origin(),
                tag.name
            )
        })?;
        let looping = tag.attr("loop").map(|value| value != "0").unwrap_or(true);
        let gain = tag.int("gain")?.unwrap_or(1000);
        ensure!(
            (0..=1000).contains(&gain),
            "{}: tag `{}`: `gain` {gain} is outside the native per-mille range 0..=1000 \
             (`system/media/sound.lua:125-133` answers 0..1000 with 1000 = unity)",
            tag.origin(),
            tag.name
        );
        let pan = tag.int("pan")?.unwrap_or(0);
        ensure!(
            (-1000..=1000).contains(&pan),
            "{}: tag `{}`: `pan` {pan} is outside the native range -1000..=1000 \
             (`system/media/sound.lua:99-122` answers -1000..1000 with 0 centred)",
            tag.origin(),
            tag.name
        );
        let time = tag.int("time")?.unwrap_or(0);
        ensure!(
            time >= 0,
            "{}: tag `{}`: `time` {time} is negative; the handler feeds it to the \
             play call as a millisecond fade",
            tag.origin(),
            tag.name
        );
        if let Some(buffer) = tag.int("buffer")? {
            // The handler hands `buffer` to the loader (0x614230); the shared
            // decoder has no streaming-buffer parameter, so the field is
            // accepted and recorded rather than silently dropped.
            log::debug!(
                target: "crysirror_artemis",
                "{}: tag `{}`: `buffer` {buffer} has no shared decoder counterpart; \
                 the resource decodes whole",
                tag.origin(),
                tag.name
            );
        }
        // `seplay`'s two registry fields: the handler reads `id` (0x7de38c) and
        // `skippable` (0x7ded6c) into the SE object it plays. The shared mixer
        // has no id-keyed SE registry and no skip-time gate, so the values are
        // accepted and recorded (`SATD-artemis-audio-record`); refusing them
        // would fail every framework SE, whose own writer sends `id`
        // (`system/ui/button.lua:202` → `se_active()`).
        for field in ["id", "skippable"] {
            if let Some(value) = tag.attr(field) {
                log::debug!(
                    target: "crysirror_artemis",
                    "{}: tag `{}`: `{field}` \"{value}\" has no shared counterpart; \
                     the SE plays on the shared channel without it",
                    tag.origin(),
                    tag.name
                );
            }
        }
        let mut parameters = AudioParameters {
            gain: sound_gain(gain),
            pan: sound_pan(pan),
            looping,
            fade_ms: time as f32,
            ..AudioParameters::default()
        };
        if channel == VOICE_CHANNEL {
            parameters.bus = crysirror_core::service::PcmBus::Voice;
        } else if channel == BGM_CHANNEL {
            parameters.bus = crysirror_core::service::PcmBus::Music;
        }
        let playing = host
            .audio_playing(self.client, channel)
            .with_context(|| format!("{}: tag `{}` channel {channel}", tag.origin(), tag.name))?;
        if playing {
            let replaced = host
                .audio_info(self.client, channel)
                .with_context(|| format!("{}: tag `{}` channel {channel}", tag.origin(), tag.name))?;
            log::debug!(
                target: "crysirror_artemis",
                "channel {channel} replaced; previous transport observed: {}",
                replaced.is_some()
            );
        }
        let ticket = host
            .begin_encoded_audio_resource(
                self.client,
                &file,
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
            deferred_pan: None,
            deferred_gain: None,
            resource: None,
        });
        Ok(())
    }

    /// The native stereo positions: `span` (RVA 0x174f30) on the BGM handle the
    /// last `splay` stored at `[engine+0x3958]`, and `sepan` (0x1768a0) on the
    /// SE record its `id` resolves.
    ///
    /// `span`'s body reads `time` (0x7de434) first and then `pan` (0x7ded68)
    /// into 0x53d210, the same setter `splay` uses, with `time` as the fade. It
    /// fetches `pan` without a presence test, so an absent key would parse as
    /// `atoi("") = 0` and hard-pan left; the adapter requires the key instead
    /// of reproducing that default. `sepan` reads `id`, `time` and `pan` in the
    /// same order and applies the position to the record it looked up; the
    /// shared mixer has no id-keyed SE registry, so `id` is recorded and the
    /// position targets the one SFX channel (`SATD-artemis-audio-record`). The
    /// shared `SetPan` is a no-op on a channel with no playing voice, so a pan
    /// that arrives while the play is still preparing waits on that entry and
    /// is submitted once the voice is live (the native order is play-then-pan
    /// as well).
    fn pan_audio(&mut self, host: &mut dyn HostServices, tag: &Tag) -> Result<()> {
        let (channel, vocabulary) = match tag.name.as_str() {
            "span" => (BGM_CHANNEL, host_map::SPAN_ATTRIBUTES),
            _ => (SFX_CHANNEL, host_map::SEPAN_ATTRIBUTES),
        };
        tag.only(vocabulary)?;
        let pan = tag.int("pan")?.with_context(|| {
            format!(
                "{}: tag `{}` requires `pan`: the handler reads it without a presence \
                 test, so an absent key would parse as 0 and hard-pan left",
                tag.origin(),
                tag.name
            )
        })?;
        ensure!(
            (-1000..=1000).contains(&pan),
            "{}: tag `{}`: `pan` {pan} is outside the native range -1000..=1000 \
             (`system/media/sound.lua:99-122` answers -1000..1000 with 0 centred)",
            tag.origin(),
            tag.name
        );
        let time = tag.int("time")?.unwrap_or(0);
        ensure!(
            time >= 0,
            "{}: tag `{}`: `time` {time} is negative; the handler feeds it to the pan \
             setter as a millisecond fade",
            tag.origin(),
            tag.name
        );
        if channel == SFX_CHANNEL
            && let Some(id) = tag.attr("id")
        {
            log::debug!(
                target: "crysirror_artemis",
                "{}: tag `sepan`: `id` \"{id}\" has no shared SE registry; the pan targets \
                 the shared SFX channel",
                tag.origin()
            );
        }
        let pan = sound_pan(pan);
        let fade_ms = time as f32;
        if let Some(pending) = self
            .pending_audio
            .iter_mut()
            .find(|pending| pending.channel == channel)
        {
            pending.deferred_pan = Some((pan, fade_ms));
            return Ok(());
        }
        let playing = host
            .audio_playing(self.client, channel)
            .with_context(|| format!("{}: tag `{}` channel {channel}", tag.origin(), tag.name))?;
        if !playing {
            log::debug!(
                target: "crysirror_artemis",
                "{}: tag `{}`: channel {channel} has no live voice, so there is no shared \
                 pan target; the native handle exists but is silent",
                tag.origin(),
                tag.name
            );
            return Ok(());
        }
        // Channel controls are immediate requests, not prepared playback: the
        // shared `submit` path applies them to the live voice (the prepared
        // path only admits Play-family requests and rejects this one by name).
        host.submit_audio(
            self.client,
            AudioRequest::SetPan {
                channel,
                pan,
                fade_ms,
            },
        )
        .with_context(|| format!("{}: tag `{}` channel {channel}", tag.origin(), tag.name))?;
        Ok(())
    }

    /// The native gain fades: `sfade` (RVA 0x174be0) on the BGM handle and
    /// `sefade` (0x176360) on the SE record.
    ///
    /// Both read `gain` and `time` and nothing else (`pan` and `loop` sit in
    /// the neighbouring `span` body, not in `sfade`). `gain` is the same
    /// per-mille value `splay` installs through 0x53d080 and `time` the
    /// millisecond ramp both handlers hand to their fade call, so the shared
    /// `AudioRequest::FadeGain` carries the pair unchanged. The retail writers
    /// are `bgm_fade` (`system/media/bgm.lua:76-86`) and the SE/voice fades
    /// (`system/media/se.lua:68`, `sound.lua:151`, `voice.lua:58`).
    ///
    /// A fade that arrives while the channel's play is still preparing waits on
    /// that entry and is submitted once the voice is live, after the play — the
    /// native handle it ramps is the one the play creates.
    fn fade_audio(&mut self, host: &mut dyn HostServices, tag: &Tag) -> Result<()> {
        let (channel, vocabulary) = match tag.name.as_str() {
            "sfade" => (BGM_CHANNEL, host_map::SFADE_ATTRIBUTES),
            _ => (SFX_CHANNEL, host_map::SEFADE_ATTRIBUTES),
        };
        tag.only(vocabulary)?;
        let gain = tag.int("gain")?.with_context(|| {
            format!(
                "{}: tag `{}` requires `gain`: the handler reads it as the fade \
                 target, so an absent key would parse as 0 and fade to silence",
                tag.origin(),
                tag.name
            )
        })?;
        ensure!(
            (0..=1000).contains(&gain),
            "{}: tag `{}`: `gain` {gain} is outside the native per-mille range 0..=1000 \
             (`system/media/sound.lua:125-133` answers 0..1000 with 1000 = unity)",
            tag.origin(),
            tag.name
        );
        let time = tag.int("time")?.unwrap_or(0);
        ensure!(
            time >= 0,
            "{}: tag `{}`: `time` {time} is negative; the handler feeds it to the fade \
             as milliseconds",
            tag.origin(),
            tag.name
        );
        if channel == SFX_CHANNEL
            && let Some(id) = tag.attr("id")
        {
            log::debug!(
                target: "crysirror_artemis",
                "{}: tag `sefade`: `id` \"{id}\" has no shared SE registry; the fade targets \
                 the shared SFX channel",
                tag.origin()
            );
        }
        let gain = sound_gain(gain);
        let fade_ms = time as f32;
        if let Some(pending) = self.pending_audio.iter_mut().find(|pending| {
            pending.channel == channel && matches!(pending.stage, Stage::Resource | Stage::Voice)
        }) {
            pending.deferred_gain = Some((gain, fade_ms));
            return Ok(());
        }
        let playing = host
            .audio_playing(self.client, channel)
            .with_context(|| format!("{}: tag `{}` channel {channel}", tag.origin(), tag.name))?;
        if !playing {
            log::debug!(
                target: "crysirror_artemis",
                "{}: tag `{}`: channel {channel} has no live voice, so there is no shared \
                 amplitude to ramp",
                tag.origin(),
                tag.name
            );
            return Ok(());
        }
        // Immediate control, the same reason as `span` above.
        host.submit_audio(
            self.client,
            AudioRequest::FadeGain {
                channel,
                gain,
                fade_ms,
                stop_after: false,
            },
        )
        .with_context(|| format!("{}: tag `{}` channel {channel}", tag.origin(), tag.name))?;
        Ok(())
    }

    /// The native stop records: `sstop` (handler RVA 0x174320), `sestop`
    /// (0x175fb0) and `/voice` (0x176ec0).
    ///
    /// `sstop` reads `time` (0x7de434) through the same presence test `splay`
    /// uses (0x17437b), parses it with `atoi` (0x1743c1 → 0x6cbcef) and hands
    /// it to 0x53cbb0 with the BGM handle at `[engine+0x3958]`; it is a
    /// millisecond fade, the pair `splay` stores as `parameters.fade_ms`.
    /// `bgm_stop` is the retail writer (`system/media/bgm.lua:55-67`):
    /// `e:tag{"sstop", time=(time)}`, and the deferred
    /// `e:enqueueTag{"sstop", time="0"}` once the wait passes.
    ///
    /// `sestop` resolves `id` (0x7de38c) in two SE registries
    /// (`[engine+0x3968]` via 0x52bd10, then `[[engine+0x74]+0x3c]` via
    /// 0x57e250) and then reads `time` (0x7de434) as the fade. The shared
    /// mixer has no id-keyed SE registry, so the id is recorded, not mapped
    /// (`SATD-artemis-audio-record`), and the stop targets the one SFX channel.
    ///
    /// `/voice` reads no attribute at all: its body (0x176ec0-0x176f89) copies
    /// the tag into the voice queue and returns.
    fn stop_audio(&mut self, host: &mut dyn HostServices, tag: &Tag) -> Result<()> {
        let channel = match tag.name.as_str() {
            "sstop" => BGM_CHANNEL,
            "sestop" => SFX_CHANNEL,
            _ => VOICE_CHANNEL,
        };
        // `only` has already refused every name outside the vocabulary, so a
        // present `time` is one the handler reads.
        let fade_ms = tag.int("time")?.unwrap_or(0);
        ensure!(
            fade_ms >= 0,
            "{}: tag `{}`: `time` {fade_ms} is negative; the handler feeds it to the \
             stop call (0x53cbb0) as a millisecond fade",
            tag.origin(),
            tag.name
        );
        if let Some(id) = tag.attr("id") {
            log::debug!(
                target: "crysirror_artemis",
                "{}: tag `{}`: `id` \"{id}\" has no shared SE registry; the stop targets \
                 the shared SFX channel instead",
                tag.origin(),
                tag.name
            );
        }
        let playing = host
            .audio_playing(self.client, channel)
            .with_context(|| format!("{}: tag `{}` channel {channel}", tag.origin(), tag.name))?;
        if !playing {
            return Ok(());
        }
        // Immediate control, the same reason as `span`.
        host.submit_audio(
            self.client,
            AudioRequest::Stop {
                channel,
                fade_ms: fade_ms as f32,
            },
        )
        .with_context(|| format!("{}: tag `{}` channel {channel}", tag.origin(), tag.name))?;
        Ok(())
    }

    /// The native `var` tag: writes one variable of the engine's own table.
    ///
    /// The handler at RVA 0x178380 reads `name`, `data` and `system`
    /// (`data`/`name`/`system` literals at 0x1784be/0x178514/0x178599; the
    /// `writelocal` and `var_exist` branches are not established). A `data`
    /// attribute stores its value; a `system` attribute stores the answer of
    /// one query listed in [`host_map::SYSTEM_QUERIES`], whose comparison and
    /// value come from the handler body. Any other query fails visibly with its
    /// key and the handler RVA instead of inventing a value. `unixtime` is the
    /// one query the host answers asynchronously: the sample starts here and
    /// [`Machine::poll_pending_variable`] writes it before the stream moves.
    fn set_variable(&mut self, host: &mut dyn HostServices, tag: &Tag) -> Result<()> {
        tag.only(&["name", "data", "system", "id"])?;
        let name = tag.required_attr("name")?.to_string();
        if let Some(data) = tag.attr_bytes("data") {
            self.bindings.set_variable(&name, data);
            return Ok(());
        }
        let Some(query) = tag.attr("system") else {
            bail!(
                "{}: tag `var`: one of `data` or `system` is required (handler {:#x})",
                tag.origin(),
                host_map::VAR_HANDLER
            )
        };
        let Some(entry) = host_map::system_query(&query) else {
            bail!(
                "{}: tag `var`: `system=\"{query}\"` is Open: only `os`, `screen_width`, \
                 `screen_height`, `fullscreen` and `unixtime` are established system queries \
                 (handler {:#x})",
                tag.origin(),
                host_map::VAR_HANDLER
            )
        };
        let value = match entry.value {
            host_map::SystemValue::UnixSeconds => {
                // The native branch (0x17a88f) reads the CRT clock and writes
                // the decimal seconds in the same call. The shared clock is a
                // host worker dependency, so the answer is pending: the tag
                // starts the sample and the stream is held until it lands.
                ensure!(
                    self.pending_variable.is_none(),
                    "{}: tag `var`: an earlier `system=\"unixtime\"` sample is still \
                     pending; the native handler reads the clock synchronously (0x21d160) \
                     and cannot overlap two answers",
                    tag.origin()
                );
                let clock = host.begin_civil_time(self.client).with_context(|| {
                    format!(
                        "{}: tag `var`: `system=\"unixtime\"` needs the host civil clock \
                         (handler {:#x})",
                        tag.origin(),
                        host_map::VAR_HANDLER
                    )
                })?;
                self.pending_variable = Some(PendingVariable {
                    name,
                    origin: tag.origin(),
                    query: clock,
                });
                return Ok(());
            }
            host_map::SystemValue::Text(text) => text.to_string(),
            host_map::SystemValue::Integer => match query.as_ref() {
                "screen_width" => self.boot.canvas[0].to_string(),
                "screen_height" => self.boot.canvas[1].to_string(),
                other => bail!(
                    "{}: tag `var`: `system=\"{other}\"` is recorded as an integer query but \
                     has no dispatcher (handler {:#x})",
                    tag.origin(),
                    host_map::VAR_HANDLER
                ),
            },
            host_map::SystemValue::Flag => match query.as_ref() {
                // The native branch reads the window's fullscreen flag (vtable
                // slot +0x54, `mov al, [ecx+0x5c]`). The host owns the window,
                // so its observation is the value; an unpublished observation
                // is a named failure, never an assumed windowed mode.
                "fullscreen" => match host.window_fullscreen(self.client).with_context(|| {
                    format!("{}: tag `var`: `system=\"fullscreen\"`", tag.origin())
                })? {
                    Some(true) => "1".to_string(),
                    Some(false) => "0".to_string(),
                    None => bail!(
                        "{}: tag `var`: `system=\"fullscreen\"` is Open: the host publishes no \
                         fullscreen observation (handler {:#x})",
                        tag.origin(),
                        host_map::VAR_HANDLER
                    ),
                },
                other => bail!(
                    "{}: tag `var`: `system=\"{other}\"` is recorded as a flag query but has \
                     no dispatcher (handler {:#x})",
                    tag.origin(),
                    host_map::VAR_HANDLER
                ),
            },
        };
        self.bindings.set_variable(&name, &value);
        Ok(())
    }

    /// The native `chgmsg` / `/chgmsg` pair (handlers RVA 0x162590 / 0x162ba0).
    ///
    /// `chgmsg` selects the engine's current message container: it pushes the
    /// previous id on the container stack unless `stack="0"`, then publishes
    /// the new id as `s.current_message_layer`. `/chgmsg` pops the stack and
    /// republishes the restored id; an empty stack is the native logged error,
    /// which leaves the selection unchanged and continues.
    ///
    /// The container record itself (position, size, face, text area) is not
    /// created here: the original copies its default record and the text tags
    /// inside the container write the layout, and those tags stay Open. The
    /// `layered` attribute stores the container's draw mode (-1/0/+1); the
    /// draw path that consumes it is part of the same Open layout contract.
    /// The `id`-less minting is not established and fails by name.
    fn select_message_layer(&mut self, tag: &Tag) -> Result<()> {
        if tag.name == "/chgmsg" {
            tag.only(&[])?;
            let Some(previous) = self.message_layers.pop() else {
                // The native handler logs the mismatched-tag message
                // (file 0x3de870) and returns without touching the selection.
                return Ok(());
            };
            self.message_layer = if previous.is_empty() {
                None
            } else {
                Some(previous.clone())
            };
            self.bindings
                .set_variable(host_map::MESSAGE_LAYER_VARIABLE, &previous);
            return Ok(());
        }
        tag.only(host_map::CHGMSG_ATTRIBUTES)?;
        let Some(id) = tag.attr("id") else {
            bail!(
                "{}: tag `chgmsg`: `id` is absent; the native handler mints an integer \
                 through the engine generator 0x57ed00 and copies the default container, \
                 which is not established (handler {:#x})",
                tag.origin(),
                host_map::CHGMSG_HANDLER
            )
        };
        if tag.attr("stack").as_deref() != Some("0") {
            self.message_layers
                .push(self.message_layer.clone().unwrap_or_default());
        }
        self.message_layer = Some(id.to_string());
        // Opening a container starts a fresh message: the framework prints
        // every line into the same container (`system/adv/message.lua`
        // `message_control` opens it, prints, and closes with `/chgmsg`), and
        // the native message layer draws the block's own text. Without this
        // clear the TextRun accumulates every previous line and only the
        // first line can ever match the translation table (2026-12-09 device
        // run: `#971` hit once, later runs were line1+line2+…).
        let key = self.node_key(&id);
        if let Some(layer) = self.layers.get_mut(&key) {
            layer.text = MessageText::default();
        }
        // The native helper `0x5dca30` adjusts the selected container
        // record's draw mode: `layered="0"` stores -1, any other value +1,
        // and an absent attribute leaves the record's mode at its default 0.
        if let Some(layered) = tag.attr("layered") {
            let mode = if layered == "0" { -1 } else { 1 };
            self.message_layer_modes.insert(id.to_string(), mode);
        }
        self.bindings
            .set_variable(host_map::MESSAGE_LAYER_VARIABLE, id.as_bytes());
        Ok(())
    }

    /// Records one `glyph` call on the current message container (handler RVA
    /// 0x164000).
    ///
    /// The native body reads seven literals and writes one record in the map
    /// at `[engine+0x35dc]` keyed by the container selection
    /// `[engine+0x3450]`: `layer` copies the name into the record and sets
    /// its enabled byte, while `left`/`top`/`rplayer`/`rpleft`/`rptop`/
    /// `homing` write the record's fields. A call without `layer` is the
    /// framework's `glyph_del` and only clears that byte
    /// (`system/extend/adv_mw.lua:199-201`). No draw path lives in the
    /// handler; the per-frame pointer placement that reads the record stays
    /// Open (`SATD-artemis-message-text`).
    fn record_glyph(&mut self, tag: &Tag) -> Result<()> {
        tag.only(&["layer", "left", "top", "rplayer", "rpleft", "rptop", "homing"])?;
        let key = self.message_layer.clone().unwrap_or_default();
        let record = self.glyphs.entry(key).or_default();
        record.enabled = tag.attr("layer").is_some();
        if let Some(layer) = tag.attr("layer") {
            record.layer = layer.to_string();
        }
        if let Some(left) = tag.attr("left") {
            record.left = Some(atoi(&left));
        }
        if let Some(top) = tag.attr("top") {
            record.top = Some(atoi(&top));
        }
        if let Some(rplayer) = tag.attr("rplayer") {
            record.rplayer = Some(rplayer.to_string());
        }
        if let Some(rpleft) = tag.attr("rpleft") {
            record.rpleft = Some(atoi(&rpleft));
        }
        if let Some(rptop) = tag.attr("rptop") {
            record.rptop = Some(atoi(&rptop));
        }
        if let Some(homing) = tag.attr("homing") {
            // 0x164952 compares the string against the literal `"0"`.
            record.homing = homing != "0";
        }
        Ok(())
    }

    /// The native `anime` handler (RVA 0x16f560).
    ///
    /// The mode word decides the branch: `init` (0x3dd118), `add` (0x3d6d98)
    /// or `end` (0x3dd804). `init` and `add` run the shared file block first,
    /// whose `file` lookup is the only existence test in the body — a null
    /// result logs `0x3dd624` and returns without touching a record — and
    /// which reads `mask`. The `end` branch never opens a file.
    ///
    /// The two logged misses are native no-ops, not failures: an `add`/`end`
    /// naming a timeline the map does not hold logs `0x3dd808`, and an
    /// unrecognised `mode` logs `0x3dd834`. Both leave the map untouched and
    /// are mirrored here as `log::warn!`, because the engine's own log is the
    /// only place the original reports them.
    fn record_animation(&mut self, tag: &Tag) -> Result<()> {
        tag.only(host_map::ANIME_ATTRIBUTES)?;
        let mode = tag.attr("mode").unwrap_or_default().into_owned();
        let id = tag.attr("id").unwrap_or_default().into_owned();
        match mode.as_str() {
            "init" | "add" => {
                let Some(file) = tag.attr("file").map(|file| file.into_owned()) else {
                    log::warn!(
                        "{}: tag `anime`: `mode=\"{mode}\"` without `file`; the native body \
                         logs 0x3dd624 (file not found or unsupported) and creates no timeline",
                        tag.origin()
                    );
                    return Ok(());
                };
                let mask = tag.attr("mask").map(|mask| mask.into_owned());
                if mode == "init" {
                    // The init frame sits at 0 ms: the body reads `time` only
                    // after the `add`/`end` lookup (0x17030b), never here.
                    let loop_count = tag.int("loop")?.unwrap_or(0);
                    self.animations.insert(
                        id,
                        Animation {
                            file: file.clone(),
                            loop_count,
                            frames: vec![AnimationFrame {
                                file,
                                time_ms: 0,
                                mask,
                            }],
                            finish_ms: None,
                        },
                    );
                    return Ok(());
                }
                let frame = AnimationFrame {
                    file,
                    time_ms: self.animation_time(tag)?,
                    mask,
                };
                match self.animations.get_mut(&id) {
                    Some(record) => record.frames.push(frame),
                    None => log::warn!(
                        "{}: tag `anime`: `mode=\"add\"` names no timeline `{id}`; the native \
                         body logs 0x3dd808 and appends nothing",
                        tag.origin()
                    ),
                }
            }
            "end" => {
                let time_ms = self.animation_time(tag)?;
                match self.animations.get_mut(&id) {
                    Some(record) => record.finish_ms = Some(time_ms),
                    None => log::warn!(
                        "{}: tag `anime`: `mode=\"end\"` names no timeline `{id}`; the native \
                         body logs 0x3dd808 and closes nothing",
                        tag.origin()
                    ),
                }
            }
            _ => log::warn!(
                "{}: tag `anime`: `mode=\"{mode}\"` is none of \"init\"/\"add\"/\"end\"; the \
                 native body logs 0x3dd834 and returns",
                tag.origin()
            ),
        }
        Ok(())
    }

    /// One `anime` frame time: `time` through `atoi` (0x6cbcef), absent is the
    /// empty string. The native stores an unsigned millisecond count.
    fn animation_time(&self, tag: &Tag) -> Result<u64> {
        let time = tag.int("time")?.unwrap_or(0);
        ensure!(
            time >= 0,
            "{}: tag `anime`: `time` {time} is negative; the native reader parses an unsigned \
             millisecond count",
            tag.origin()
        );
        Ok(time as u64)
    }

    /// The native `animedel` handler.
    ///
    /// `animedel` is registered on `0x567e80`, the body `lydel` uses: it hands
    /// the id string to the layer-tree walker and erases the named node. The
    /// timeline is reached through the same id, so the erase drops it with the
    /// node; that the native node owns the record is this adapter's model of
    /// the shared body, not a separately observed field.
    fn delete_animation(&mut self, host: &mut dyn HostServices, tag: &Tag) -> Result<()> {
        if let Some(id) = tag.attr("id").map(|id| id.into_owned()) {
            self.animations.remove(&id);
        }
        self.remove_layer(host, tag)
    }

    /// The native `scetween` handler (RVA 0x15e2c0).
    ///
    /// `mode="init"` clears the transition list selected by `type`; `mode="add"`
    /// parses one track and appends it to the same list. The lists are the
    /// per-container maps at `[engine+0x3550]`..`[engine+0x3568]`, keyed by the
    /// current container id `[engine+0x3450]`, and the renderer backlog vectors
    /// at `[[engine+0x6c]+0x2bc]`..`+0x2e0`. Any other `mode` or `type` is the
    /// native epilogue at 0x16053d, i.e. a no-op. The draw path that plays the
    /// stored tracks is not established; only the parsed spec is state here.
    fn update_scene_tween(&mut self, tag: &Tag) -> Result<()> {
        tag.only(host_map::SCETWEEN_ATTRIBUTES)?;
        match tag.attr("mode").as_deref().unwrap_or_default() {
            "init" => self.init_scene_tween(tag),
            "add" => self.add_scene_tween(tag),
            _ => Ok(()),
        }
    }

    /// The transition record of the container selected by `[engine+0x3450]`,
    /// created on first use exactly like the native map `operator[]`.
    fn current_transitions(&mut self) -> &mut MessageTransitions {
        let container = self.message_layer.clone().unwrap_or_default();
        self.message_transitions.entry(container).or_default()
    }

    fn init_scene_tween(&mut self, tag: &Tag) -> Result<()> {
        let Some(kind) = tag.attr("type") else {
            return Ok(());
        };
        match TransitionList::from_type(&kind) {
            Some(TransitionList::Enter) => self.current_transitions().enter.clear(),
            Some(TransitionList::Exit) => self.current_transitions().exit.clear(),
            Some(TransitionList::Show) => self.current_transitions().show.clear(),
            Some(TransitionList::Hide) => self.current_transitions().hide.clear(),
            Some(TransitionList::DownIn) => self.backlog_transitions.down_in.clear(),
            Some(TransitionList::DownOut) => self.backlog_transitions.down_out.clear(),
            Some(TransitionList::UpIn) => self.backlog_transitions.up_in.clear(),
            Some(TransitionList::UpOut) => self.backlog_transitions.up_out.clear(),
            None => {}
        }
        Ok(())
    }

    fn add_scene_tween(&mut self, tag: &Tag) -> Result<()> {
        let Some(kind) = tag.attr("type") else {
            return Ok(());
        };
        let Some(list) = TransitionList::from_type(&kind) else {
            // The handler matches `type` again before appending; a value
            // outside the eight names falls to the epilogue at 0x16053d.
            return Ok(());
        };
        let (param, entire) =
            scene_tween_param(tag.attr("param").as_deref().unwrap_or_default());
        // Every native `ease` compare falls through to the same default when
        // none matches, and that slot is only ever written on a match: the
        // track would carry an uninitialized ordinal. Refuse the branch.
        let Some(ease) = host_map::SCETWEEN_EASES
            .iter()
            .copied()
            .find(|name| tag.attr("ease").as_deref() == Some(*name))
        else {
            bail!(
                "{}: tag `scetween`: `ease` is absent or not one of the 31 native names; an \
                 unmatched value leaves the handler's stored ordinal uninitialized \
                 (comparisons 0x15f030..0x15fd74, handler {:#x})",
                tag.origin(),
                host_map::SCETWEEN_HANDLER
            )
        };
        let mut diff = atof(tag.attr("diff").as_deref().unwrap_or_default());
        diff = match param {
            SceneTweenParam::Alpha => diff / 255.0,
            SceneTweenParam::XScale | SceneTweenParam::YScale => diff / 100.0,
            SceneTweenParam::Left | SceneTweenParam::Top | SceneTweenParam::Rotate | SceneTweenParam::Unknown => diff,
        };
        let tween = SceneTween {
            param,
            entire,
            ease,
            diff,
            time: atoi(
                tag.attr("time")
                    .or_else(|| tag.attr("msec"))
                    .as_deref()
                    .unwrap_or_default(),
            ),
            delay: atoi(tag.attr("delay").as_deref().unwrap_or_default()),
            random_delay: tag
                .attr("randomdelay")
                .is_some_and(|value| value.as_ref() != "0"),
        };
        match list {
            TransitionList::Enter => self.current_transitions().enter.push(tween),
            TransitionList::Exit => self.current_transitions().exit.push(tween),
            TransitionList::Show => self.current_transitions().show.push(tween),
            TransitionList::Hide => self.current_transitions().hide.push(tween),
            TransitionList::DownIn => self.backlog_transitions.down_in.push(tween),
            TransitionList::DownOut => self.backlog_transitions.down_out.push(tween),
            TransitionList::UpIn => self.backlog_transitions.up_in.push(tween),
            TransitionList::UpOut => self.backlog_transitions.up_out.push(tween),
        }
        Ok(())
    }

    /// The native `caption` handler (RVA 0x159700).
    ///
    /// It reads one attribute, `data` (literal file 0x3d7d6c), and writes it
    /// as the OS window title: `[engine+0x10]` → window object → vtable
    /// `+0x3c` (the HWND) → `USER32!SetWindowTextW` (IAT slot 0x7023b4). An
    /// absent `data` clears the title; `[engine+0xa70]` selects the engine's
    /// charset conversion before the wide call.
    ///
    /// `HostServices` publishes no window-title surface, so the adapter
    /// publishes the title through the canonical engine log as the temporary
    /// equivalent (SATD-artemis-window-caption); the log line keeps the
    /// exact text so a host title surface can replace it without changing
    /// this dispatcher.
    fn set_caption(&mut self, host: &mut dyn HostServices, tag: &Tag) -> Result<()> {
        tag.only(host_map::CAPTION_ATTRIBUTES)?;
        let text = match tag.attr_bytes("data") {
            Some(bytes) => std::str::from_utf8(bytes)
                .with_context(|| {
                    format!(
                        "{}: tag `caption`: `data` is not UTF-8 ({} bytes); the native \
                         handler converts it with the engine charset flag [engine+0xa70] \
                         before USER32!SetWindowTextW",
                        tag.origin(),
                        bytes.len()
                    )
                })?
                .to_string(),
            None => String::new(),
        };
        host.append_log(self.client, &format!("window-caption: {text}"))
            .with_context(|| format!("{}: tag `caption` title `{text}`", tag.origin()))?;
        self.caption = text;
        Ok(())
    }

    /// The mode-flag tags: `alreadyread`/`writebacklog`/`backlog`/`hide`/
    /// `skip`/`automode`/`rclick`.
    ///
    /// Each reads the attribute set in [`host_map::FLAG_ATTRIBUTES`] and
    /// stores the engine cell. The mode/allow word is assigned on every call
    /// (the native body reads the attribute value without an existence test,
    /// so an absent value is the empty string and therefore not `"0"`);
    /// `writebacklog` is the one handler with an explicit existence test, so
    /// its absent case leaves the cell unchanged. Presence-tested fields keep
    /// their previous value when the attribute is absent.
    fn apply_flag_tag(&mut self, tag: &Tag) -> Result<()> {
        let attrs = host_map::FLAG_ATTRIBUTES
            .iter()
            .find(|(name, _)| *name == tag.name)
            .map(|(_, attrs)| *attrs)
            .with_context(|| {
                format!(
                    "{}: tag `{}` has no recorded attribute vocabulary",
                    tag.origin(),
                    tag.name
                )
            })?;
        tag.only(attrs)?;
        let flag = |key: &str| tag.attr(key).is_some_and(|value| value.as_ref() != "0");
        let list = |key: &str| {
            tag.attr(key).map(|value| {
                value
                    .split(',')
                    .filter(|item| !item.is_empty())
                    .map(str::to_string)
                    .collect::<Vec<_>>()
            })
        };
        match tag.name.as_str() {
            "alreadyread" => self.flags.already_read = tag.attr("mode").is_none_or(|v| v != "0"),
            "writebacklog" => {
                if let Some(mode) = tag.attr("mode") {
                    self.flags.write_backlog = mode != "0";
                }
            }
            "backlog" => {
                self.flags.backlog.allowed =
                    tag.attr("allow").is_none_or(|value| value != "0");
                if tag.attr("includefont").is_some() {
                    self.flags.backlog.include_font = flag("includefont");
                }
                if let Some(layer) = tag.attr("messagelayer") {
                    self.flags.backlog.message_layer = Some(layer.into_owned());
                }
                if let Some(layer) = tag.attr("layer") {
                    self.flags.backlog.layer = Some(layer.into_owned());
                }
                if let Some(hide) = list("hide") {
                    self.flags.backlog.hide = hide;
                }
                if tag.attr("clear").is_some() {
                    self.flags.backlog.clear = flag("clear");
                }
            }
            "hide" => {
                self.flags.hide.allowed = tag.attr("allow").is_none_or(|value| value != "0");
                if let Some(window) = list("window") {
                    self.flags.hide.window = window;
                }
            }
            "skip" => {
                self.flags.skip.allowed = tag.attr("allow").is_none_or(|value| value != "0");
                if tag.attr("unread").is_some() {
                    self.flags.skip.unread = flag("unread");
                }
            }
            "automode" => {
                self.flags.automode.allowed = tag.attr("allow").is_none_or(|value| value != "0");
                if let Some(layer) = tag.attr("layer") {
                    self.flags.automode.layer = Some(layer.into_owned());
                }
                if tag.attr("stopbyclick").is_some() {
                    self.flags.automode.stop_by_click = flag("stopbyclick");
                }
                if tag.attr("stopbystop").is_some() {
                    self.flags.automode.stop_by_stop = flag("stopbystop");
                }
                if let Some(sync) = list("syncse") {
                    self.flags.automode.sync_se = sync;
                }
            }
            "rclick" => {
                self.flags.rclick.allowed = tag.attr("allow").is_none_or(|value| value != "0");
                if let Some(file) = tag.attr("file") {
                    self.flags.rclick.file = Some(file.into_owned());
                }
            }
            other => bail!(
                "{}: tag `{other}` has a flag contract but no field mapping",
                tag.origin()
            ),
        }
        Ok(())
    }

    /// The native `keyconfig` handler (RVA 0x1599a0).
    ///
    /// `role` is required; an absent role is the native message
    /// 「roleの指定が存在しません」 (file 0x7de330). Both values are parsed
    /// with the engine's `atoi` (0x6cbcef): `role` to an integer and `keys` as
    /// a comma-separated integer list (`"124"`, `"1,13"`, or empty). The map
    /// lives at `[engine+0x40]` and is consumed by the input pump, which is
    /// not modelled.
    fn set_key_config(&mut self, tag: &Tag) -> Result<()> {
        tag.only(&["role", "keys"])?;
        let Some(role) = tag.attr("role") else {
            bail!(
                "{}: tag `keyconfig`: `role` is absent; the native handler logs \
                 「roleの指定が存在しません」 (file 0x7de330) and returns (handler 0x1599a0)",
                tag.origin()
            )
        };
        let role = i64::from(atoi(&role));
        if let Some(keys) = tag.attr("keys") {
            let codes = keys
                .split(',')
                .filter(|item| !item.trim().is_empty())
                .map(|item| i64::from(atoi(item)))
                .collect();
            self.flags.key_config.insert(role, codes);
        }
        Ok(())
    }

    /// The native `mouse` handler (RVA 0x159db0).
    ///
    /// `left` and `top` both present call window vtable `+0x70` (a pointer
    /// warp), which maps onto `HostServices::warp_pointer`. `hide` and
    /// `autohide` set the cursor policy; the host publishes no
    /// cursor-visibility surface, so those two are adapter state
    /// ([`SATD-artemis-input-keys`]).
    fn move_mouse(&mut self, host: &mut dyn HostServices, tag: &Tag) -> Result<()> {
        tag.only(&["left", "top", "hide", "autohide"])?;
        if let (Some(left), Some(top)) = (tag.int("left")?, tag.int("top")?) {
            let x = i32::try_from(left)
                .with_context(|| format!("{}: tag `mouse`: `left` out of range", tag.origin()))?;
            let y = i32::try_from(top)
                .with_context(|| format!("{}: tag `mouse`: `top` out of range", tag.origin()))?;
            host.warp_pointer(self.client, x, y)
                .with_context(|| format!("{}: tag `mouse` warp to ({x}, {y})", tag.origin()))?;
            self.flags.mouse.x = Some(left);
            self.flags.mouse.y = Some(top);
        }
        if let Some(hide) = tag.attr("hide") {
            self.flags.mouse.hide = hide != "0";
        }
        if let Some(autohide) = tag.int("autohide")? {
            self.flags.mouse.autohide = autohide;
        }
        Ok(())
    }

    /// The native `autosave` handler (RVA 0x15a5d0).
    ///
    /// It reads one attribute, `allow`, and stores the mode cell
    /// `[engine+0xbb4]`: `"0"` → 0, `"1"` → 1, `"2"` → 2; any other value
    /// leaves the cell untouched (the handler compares exactly those three
    /// literals). It is a flag setter, not a save operation.
    fn set_autosave(&mut self, tag: &Tag) -> Result<()> {
        tag.only(&["allow"])?;
        if let Some(allow) = tag.attr("allow") {
            let mode = match allow.as_ref() {
                "0" => Some(0),
                "1" => Some(1),
                "2" => Some(2),
                _ => None,
            };
            if let Some(mode) = mode {
                self.flags.autosave_mode = mode;
            }
        }
        Ok(())
    }

    /// The native `exec` handler (RVA 0x166870).
    ///
    /// It reads `command` and dispatches: `automode`/`skip` take a `mode`
    /// attribute and call the engine switch 0x145d20 (`auto mode`/`skip mode`
    /// on or off; absent `mode` means on). The other commands in the body —
    /// `rclick`, `hide`, `backlog`, `fullscreen`, `minimize` — need a window
    /// request surface the host does not publish, so they fail by name with
    /// the command and handler RVA. `exec` starts no process.
    fn run_command(&mut self, tag: &Tag) -> Result<()> {
        tag.only(host_map::EXEC_ATTRIBUTES)?;
        let command = tag.required_attr("command")?.into_owned();
        let enable = tag.attr("mode").is_none_or(|mode| mode != "0");
        match command.as_str() {
            "automode" => self.flags.automode.engaged = enable,
            "skip" => self.flags.skip.engaged = enable,
            other => bail!(
                "{}: tag `exec`: command `{other}` needs a window request surface \
                 (fullscreen/minimize), the message window (hide/backlog) or the \
                 right-click menu (rclick); the host publishes none of them \
                 (handler 0x166870)",
                tag.origin()
            ),
        }
        Ok(())
    }

    /// The message-layout spec tags `prohibit`/`indent`/`wordparts`
    /// (handlers 0x1605b0/0x160bf0/0x1615c0).
    ///
    /// Each reads its literal set ([`host_map::LAYOUT_ATTRIBUTES`]) and
    /// stores it on the message container selected by `[engine+0x3450]`.
    /// The text-layer consumer of these specs stays Open with the rest of the
    /// message layout; only the parsed spec is state here.
    fn set_message_layout(&mut self, tag: &Tag) -> Result<()> {
        let attrs = host_map::LAYOUT_ATTRIBUTES
            .iter()
            .find(|(name, _)| *name == tag.name)
            .map(|(_, attrs)| *attrs)
            .with_context(|| {
                format!(
                    "{}: tag `{}` has no recorded layout vocabulary",
                    tag.origin(),
                    tag.name
                )
            })?;
        tag.only(attrs)?;
        let container = self.message_layer.clone().unwrap_or_default();
        let layout = self.message_layouts.entry(container).or_default();
        match tag.name.as_str() {
            "prohibit" => {
                if let Some(head) = tag.attr("head") {
                    layout.prohibit_head = Some(head.into_owned());
                }
                if let Some(foot) = tag.attr("foot") {
                    layout.prohibit_foot = Some(foot.into_owned());
                }
            }
            "indent" => {
                if let Some(pair) = tag.attr("pair") {
                    layout.indent_pair = Some(pair.into_owned());
                }
                if let Some(nest) = tag.attr("nest") {
                    layout.indent_nest = Some(nest.into_owned());
                }
                if let Some(range) = tag.attr("logicalrange") {
                    layout.indent_logical_range = Some(range.into_owned());
                }
                if let Some(range) = tag.attr("range") {
                    layout.indent_range = Some(range.into_owned());
                }
            }
            "wordparts" => {
                if let Some(parts) = tag.attr("parts") {
                    layout.word_parts = Some(parts.into_owned());
                }
            }
            other => bail!(
                "{}: tag `{other}` has a layout contract but no field mapping",
                tag.origin()
            ),
        }
        Ok(())
    }

    /// The `font` handler (RVA 0x15dca0): stores the parsed font property
    /// sheet on the message container selected by `[engine+0x3450]`.
    ///
    /// The handler parses [`host_map::FONT_ATTRIBUTES`] into the container
    /// record, which is the same native record `lyprop` modifies; the adapter
    /// keeps that one sheet on the container's layer node. The face stack,
    /// glyph style and draw path stay Open (`SATD-artemis-message-text`).
    fn set_message_font(&mut self, tag: &Tag) -> Result<()> {
        tag.only(host_map::FONT_ATTRIBUTES)?;
        let container = self.message_layer.clone().unwrap_or_default();
        self.ensure_layer(tag, &container)?;
        let layer = self
            .layers
            .get_mut(&container)
            .expect("the container node was ensured above");
        for (name, value) in &tag.attrs {
            layer.properties.values.insert(
                name.clone(),
                value
                    .as_deref()
                    .map(|bytes| String::from_utf8_lossy(bytes).into_owned())
                    .unwrap_or_default(),
            );
        }
        Ok(())
    }

    /// The message text family: `print` (handler RVA 0x15ccb0), `ruby`
    /// (0x1618d0) and `/ruby` (0x161a60).
    ///
    /// `print` reads exactly one attribute literal, `data` (file 0x3d7d6c).
    /// With an open `ruby` block (`[engine+0x3570]` set) the data joins the
    /// block's base buffer `[engine+0x3574]` and nothing draws yet; otherwise
    /// it belongs to the current message container's text and the native
    /// handler hands it to the window's fitting entry (vtable `+0xc8`). That
    /// fitting call has two branches — a block that does not fit one line
    /// (message 0x7de448) or a layer overflow (message 0x7de48c, which also
    /// writes `s.overflowed` and queues `@`/`rp`). Both depend on the native
    /// layout engine and are not modelled (`SATD-artemis-message-text`); the
    /// adapter appends the text and draws it through the shared `TextRun`
    /// surface instead of a private renderer.
    fn print_text(&mut self, host: &mut dyn HostServices, tag: &Tag) -> Result<bool> {
        tag.only(&["data"])?;
        let data = tag
            .attr("data")
            .map(|value| value.into_owned())
            .unwrap_or_default();
        if let Some(ruby) = self.ruby.as_mut() {
            ruby.base.push_str(&data);
            return Ok(false);
        }
        let container = self.current_container(tag)?;
        self.ensure_layer(tag, &container)?;
        let key = self.node_key(&container);
        self.layers
            .get_mut(&key)
            .expect("the container node was ensured above")
            .text
            .push_plain(&data);
        self.publish_message_text(host, tag, &container)
    }

    /// The native `ruby` handler (RVA 0x1618d0).
    ///
    /// It reads one attribute literal, `text` (0x7de7f4). A second `ruby`
    /// while one is open is the native logged error 「rubyタグは二重にできません。」
    /// (0x7de7d4) and the handler returns without touching the buffers; this
    /// adapter logs the ignored block and keeps the open one. Starting a block
    /// clears the base buffer `[engine+0x3574]` and stores the ruby text at
    /// `[engine+0x358c]`; the base+ruby draw happens at `/ruby`.
    fn open_ruby(&mut self, tag: &Tag) -> Result<()> {
        tag.only(&["text"])?;
        if self.ruby.is_some() {
            log::warn!(
                target: "crysirror_artemis",
                "{}: tag `ruby`: the native handler refuses a nested ruby block \
                 (message 0x7de7d4); the open block is kept",
                tag.origin()
            );
            return Ok(());
        }
        let ruby = tag
            .attr("text")
            .map(|value| value.into_owned())
            .unwrap_or_default();
        self.ruby = Some(OpenRuby {
            base: String::new(),
            ruby,
        });
        Ok(())
    }

    /// The native `/ruby` handler (RVA 0x161a60).
    ///
    /// It reads no attribute. Without an open block it is the native logged
    /// error 「対になるrubyタグが見つかりません。」(0x7de7fc) and a no-op.
    /// Otherwise it draws base+ruby through the window entry (vtable `+0xd0`)
    /// and clears `[engine+0x3570]`; the block joins the current container's
    /// text. The `-1`/`-2` fitting outcomes and the `@`/`rp` commands they
    /// queue on the script queue (`[engine+0xb0c]`) are unmodelled with the
    /// native layout.
    fn close_ruby(&mut self, host: &mut dyn HostServices, tag: &Tag) -> Result<bool> {
        tag.only(&[])?;
        let Some(open) = self.ruby.take() else {
            log::warn!(
                target: "crysirror_artemis",
                "{}: tag `/ruby`: the native handler reports a missing opener \
                 (message 0x7de7fc); nothing is drawn",
                tag.origin()
            );
            return Ok(false);
        };
        let container = self.current_container(tag)?;
        self.ensure_layer(tag, &container)?;
        let key = self.node_key(&container);
        self.layers
            .get_mut(&key)
            .expect("the container node was ensured above")
            .text
            .push_ruby(open.base, open.ruby);
        self.publish_message_text(host, tag, &container)
    }

    /// The selected message container (`[engine+0x3450]`).
    ///
    /// A text tag without a selection would write into the engine default
    /// record `[this+0x347c]`, whose text target is not established, so the
    /// adapter refuses by name instead of guessing a container.
    fn current_container(&self, tag: &Tag) -> Result<String> {
        self.message_layer.clone().with_context(|| {
            format!(
                "{}: tag `{}`: no message container is selected; run `chgmsg` first \
                 (the default record at [engine+0x347c] is not established)",
                tag.origin(),
                tag.name
            )
        })
    }

    /// Publishes one text container through the shared `TextRun` surface.
    ///
    /// The native draw path lays the text out itself (window vtable
    /// `+0xc8`/`+0xd0`); the shared `simple-horizontal-v1` profile is the
    /// closest shared policy, bounded by the record's `width`/`height`. The
    /// record fields are the same sheet `font`/`lyprop` write: `face`, `size`,
    /// `left`, `top`, `width` and `height` must be present (they arrive with
    /// the framework's `set_textfont` record). An absent `color` falls back to
    /// opaque white and an absent `alpha` to 255 — the engine's default
    /// container record `[this+0x347c]` is not established, so a record
    /// without those keys is a named boundary, not a silent style.
    ///
    /// The record's `face` names a `fontinit` binding (the tag's `name`, else
    /// its `file`) or, when no such binding exists, one pack face path. The
    /// retail framework resolves `csv.font`'s symbolic face through its `init`
    /// table before the tag (`system/init.lua:443` → `system/csv_windows.tbl:29`
    /// `font01 = "font/VL-Gothic-Regular.ttf"`), and the boot's first text
    /// draws into `basefont.font01` from `system/adv/cache.lua:290-304` with no
    /// `fontinit` anywhere in the corpus: the native `font` handler opens the
    /// path through its font cache. This adapter opens the same pack entry
    /// through the shared `font_library`; the run carries the canonical alias
    /// the worker published, never the raw record string, and a face the pack
    /// cannot open fails here by name instead of reaching the shared alias
    /// check.
    ///
    /// Returns true when the face is still on the worker and the publication
    /// moved to [`Machine::retry_deferred_text`] on a later frame.
    fn publish_message_text(
        &mut self,
        host: &mut dyn HostServices,
        tag: &Tag,
        id: &str,
    ) -> Result<bool> {
        let node_key = self.node_key(id);
        let Some(layer) = self.layers.get(&node_key) else {
            return Ok(false);
        };
        if layer.text.is_empty() {
            return Ok(false);
        }
        if let Some(node) = &layer.node {
            ensure!(
                matches!(node.visual, Visual::Text(_)),
                "{}: tag `{}`: container `{id}` already publishes an image visual; \
                 text into an image layer is not established (SATD-artemis-message-text)",
                tag.origin(),
                tag.name
            );
        }
        let text = layer.text.text();
        let sheet = layer.properties.clone();
        let handle = layer.handle;
        let z = layer.z;
        let field = |name: &str| -> String {
            sheet
                .get(name)
                .filter(|value| !value.is_empty())
                .unwrap_or_default()
                .to_string()
        };
        let face = field("face");
        ensure!(
            !face.is_empty(),
            "{}: tag `{}`: container `{id}` has no `face` in its record; the font \
             record must set it before the text draws (the default container record \
             at [engine+0x347c] is not established)",
            tag.origin(),
            tag.name
        );
        // The shared text layer resolves the canonical alias the worker
        // published (`__font/<client>/…`) and reports an unbound one as a bare
        // alias miss. A `fontinit` earlier in this queue drain has only queued
        // the worker job (the native handler loads the face synchronously), so
        // flush the receipt before the lookup and keep every unresolved face
        // here, by name.
        self.poll_fonts(host)?;
        let font = match self.fonts.get(&face) {
            Some(alias) => alias.clone(),
            None => {
                let loaded = self.loaded_faces();
                if self
                    .pending_fonts
                    .iter()
                    .find(|pending| pending.alias == face)
                    .is_some_and(|pending| pending.face)
                {
                    // This draw already started the face job; a second print
                    // before it lands reuses that job instead of queueing a
                    // duplicate.
                    self.defer_message_text(tag, id);
                    return Ok(true);
                }
                if self
                    .pending_fonts
                    .iter()
                    .any(|pending| pending.alias == face)
                {
                    bail!(
                        "{}: tag `{}`: container `{id}` face `{face}` is still loading: \
                         the font worker has not published it (loaded: {loaded})",
                        tag.origin(),
                        tag.name
                    );
                }
                // No binding and no job: the retail boot draws this very path
                // with no `fontinit` in the corpus, so the native opens it
                // itself through its font cache (engine strings `font_cache`,
                // `loadFontCache`, `index.dat`; RTTI `CRenderedFontFile`). Open
                // the same pack entry through the shared worker and bind it
                // under the path.
                let bytes = match self.pack.open(&face) {
                    Ok(bytes) => bytes,
                    Err(error) => bail!(
                        "{}: tag `{}`: container `{id}` face `{face}` was never loaded \
                         through `fontinit` (loaded: {loaded}) and the pack cannot open \
                         it as a face path: {error:#}",
                        tag.origin(),
                        tag.name
                    ),
                };
                let library = host.font_library(self.client).with_context(|| {
                    format!("{}: tag `{}` face `{face}`", tag.origin(), tag.name)
                })?;
                let job = library
                    .begin(FontLoadSpec {
                        name: face.clone(),
                        source: FontLoadSource::Bytes(bytes.into()),
                        face_index: 0,
                    })
                    .with_context(|| {
                        format!("{}: tag `{}` face `{face}`", tag.origin(), tag.name)
                    })?;
                self.pending_fonts.push(PendingFont {
                    job,
                    alias: face.clone(),
                    face: true,
                });
                self.defer_message_text(tag, id);
                return Ok(true);
            }
        };
        let size = field("size");
        ensure!(
            !size.is_empty(),
            "{}: tag `{}`: container `{id}` has no `size` in its record",
            tag.origin(),
            tag.name
        );
        let size_px = u16::try_from(atoi(&size)).with_context(|| {
            format!(
                "{}: tag `{}`: container `{id}` `size=\"{size}\"` is outside the \
                 shared 16-bit text size",
                tag.origin(),
                tag.name
            )
        })?;
        let left = atoi(&field("left"));
        let top = atoi(&field("top"));
        let width = u32::try_from(atoi(&field("width"))).with_context(|| {
            format!(
                "{}: tag `{}`: container `{id}` has no positive `width` in its record",
                tag.origin(),
                tag.name
            )
        })?;
        let height = u32::try_from(atoi(&field("height"))).with_context(|| {
            format!(
                "{}: tag `{}`: container `{id}` has no positive `height` in its record",
                tag.origin(),
                tag.name
            )
        })?;
        ensure!(
            width > 0 && height > 0,
            "{}: tag `{}`: container `{id}` text area is {width}x{height}",
            tag.origin(),
            tag.name
        );
        let color = match sheet.get("color").filter(|value| !value.is_empty()) {
            Some(raw) => {
                let [red, green, blue] = text_color(raw).with_context(|| {
                    format!(
                        "{}: tag `{}`: container `{id}` `color=\"{raw}\"` is not a \
                         `0xRRGGBB` record color",
                        tag.origin(),
                        tag.name
                    )
                })?;
                Color([red, green, blue, 255])
            }
            None => Color([255, 255, 255, 255]),
        };
        let alpha = sheet
            .get("alpha")
            .filter(|value| !value.is_empty())
            .map_or(255, |raw| atoi(raw).clamp(0, 255) as u8);
        let run = TextRun {
            text,
            font,
            size_px,
            bounds: Rect {
                x: left,
                y: top,
                width,
                height,
            },
            color: Color([color.0[0], color.0[1], color.0[2], alpha]),
            layout_profile: SIMPLE_TEXT_LAYOUT.to_string(),
        };
        let node = VisualNode {
            z,
            visual: Visual::Text(run),
        };
        if let Some(layer) = self.layers.get_mut(&node_key) {
            layer.node = Some(node.clone());
        }
        host.submit(self.client, &[Command::PutVisual { id: handle, node }])
            .with_context(|| format!("{}: tag `{}` text submission", tag.origin(), tag.name))?;
        Ok(false)
    }

    /// The binding names the draw can resolve, for a named failure.
    fn loaded_faces(&self) -> String {
        if self.fonts.is_empty() {
            "none".to_string()
        } else {
            self.fonts.keys().cloned().collect::<Vec<_>>().join(", ")
        }
    }

    /// Leaves one container's publication for the next frame, when
    /// [`Machine::poll_fonts`] has read the face job the draw started.
    fn defer_message_text(&mut self, tag: &Tag, container: &str) {
        self.deferred_text.insert(
            self.node_key(container),
            DeferredText {
                tag: tag.clone(),
                container: container.to_string(),
            },
        );
    }

    /// Republishes the containers whose face the draw had to wait for.
    ///
    /// The frame's `poll_fonts` runs first: a face that landed binds here and
    /// the container's accumulated text reaches the host with the canonical
    /// alias. A face still on the worker re-inserts its own entry through
    /// [`Machine::publish_message_text`], so the frame boundary holds again.
    fn retry_deferred_text(&mut self, host: &mut dyn HostServices) -> Result<()> {
        if self.deferred_text.is_empty() {
            return Ok(());
        }
        let deferred = std::mem::take(&mut self.deferred_text);
        for pending in deferred.into_values() {
            let _ = self.publish_message_text(host, &pending.tag, &pending.container)?;
        }
        Ok(())
    }

    /// The native `trans` handler (RVA 0x172830) on its three forms.
    ///
    /// The body opens with the debug-skip cell `[engine+0x33d0]` (0x172867):
    /// a non-zero cell returns without a transition at all. Otherwise:
    /// - `type` is the first lookup (0x1728ab). `"0"` takes the instant path:
    ///   it writes status 4 unless the status cell already holds 13
    ///   (0x172915), stores the dispatch clock in the deadline cell
    ///   `[engine+0xacc]` (0x17295c) and jumps to the shared tail (0x172962),
    ///   whose timed-form byte is still 0, so it returns without reading
    ///   `input`.
    /// - `"1"` reads `time` with C `atoi` (0x172a5e), allocates the fade
    ///   object (0x90 bytes, 0x1729fe) and stores its id at `[engine+0x3604]`
    ///   (0x172ad0).
    /// - `"2"` reads `rule` (0x172c49) and `vague` (0x172e05) and builds the
    ///   rule transition from the rule sheet (0x173380); that branch reads
    ///   `time` too (0x172eab) for the duration.
    /// - Both timed forms reach the tail with the timed-form byte set and read
    ///   `input` last (0x173124). That step is a presence find (0x12bd10,
    ///   whose null answer is the absent key) followed by text compares, not an
    ///   integer read: an absent key takes 0x173287 and writes 2 (0x173296),
    ///   the text `"0"` (0x7d7f1c) writes 4 (0x1731f2..0x173205), the text
    ///   `"2"` (0x7de378) takes the same engine-byte gate as the `wait` tag
    ///   (0x1434f0 reads `[engine+0x24]..[engine+0x26]` and the debug-skip
    ///   cell) and writes 4 when the gate is clear or 2 when it holds, and
    ///   every other text writes 2. Both status writes store the old value at
    ///   `[engine+0xb64]` (0x1732a0, 0x172924) and skip a cell already holding
    ///   13 (0x173287, 0x1731f2).
    ///
    /// The adapter keeps the request and writes the same status. The pixel
    /// transition has no shared surface (`SATD-artemis-screen-transition`).
    /// The timed forms arm no native clock cell — the only `[engine+0xacc]`
    /// write in the body is the instant form's 0x17295c — so they return to
    /// the stream with the status they wrote and no VM wait: the visible
    /// duration is the retail framework's own queued `eqwait{time=p.wait or 1}`
    /// (`system/extend/image_sys.lua:90`) and the `trans_clear` window
    /// (`...:102`), not this handler's. The transition record stays for the
    /// renderer's pacing. `input=2` gates on engine bytes this machine does
    /// not keep, so that value fails by name like the `wait` tag's
    /// (`SATD-artemis-wait-predicates`), and the status 13 skip is unreachable
    /// because the adapter never writes 13.
    fn begin_transition(&mut self, tag: &Tag) -> Result<Option<VmYield>> {
        tag.only(host_map::TRANS_ATTRIBUTES)?;
        let Some(raw) = tag.attr("type") else {
            // A missing `type` answers the empty string, which matches none of
            // the three literals: the tail returns at 0x17311a with neither a
            // status nor a wait.
            return Ok(None);
        };
        let kind = match raw.as_ref() {
            "0" => TransitionKind::Instant,
            "1" => TransitionKind::Fade,
            "2" => TransitionKind::Rule {
                rule: tag
                    .attr("rule")
                    .map(|rule| rule.into_owned())
                    .unwrap_or_default(),
                vague: tag
                    .attr("vague")
                    .map(|vague| vague.into_owned())
                    .unwrap_or_default(),
            },
            other => bail!(
                "{}: tag `trans`: `type=\"{other}\"` is none of the established \
                 literals `0`/`1`/`2` (handler {:#x})",
                tag.origin(),
                host_map::TRANS_HANDLER
            ),
        };
        let instant = matches!(kind, TransitionKind::Instant);
        // The instant form returns from the tail before the `time`/`input`
        // reads, so a value on those keys is not read there.
        let time = if instant {
            0
        } else {
            tag.attr("time")
                .map(|raw| crate::expr::atoi(&raw))
                .unwrap_or(0)
        };
        let input_text = if instant {
            None
        } else {
            tag.attr("input").map(|raw| raw.into_owned())
        };
        // The `"2"` text is the gate branch this machine cannot decide.
        ensure!(
            input_text.as_deref() != Some("2"),
            "{}: tag `trans`: the `input=2` text gates on engine bytes \
             [engine+0x24..0x26] and the debug-skip cell [engine+0x33d0], neither \
             of which the adapter keeps (handler {:#x}, 0x17327a, \
             SATD-artemis-wait-predicates)",
            tag.origin(),
            host_map::TRANS_HANDLER
        );
        let input = input_text.as_deref().map(crate::expr::atoi).unwrap_or(0);
        // The tail's status write: `"0"` is the 4 branch (0x1731f2..0x173205),
        // an absent key or any other text is 2 (0x173287..0x173296), and the
        // instant form already wrote 4 at 0x17292a.
        let status = if instant || input_text.as_deref() == Some("0") {
            4
        } else {
            2
        };
        self.transition = Some(Transition { kind, time, input });
        self.set_script_status(status)?;
        if instant {
            // The instant form writes the dispatch clock into the deadline
            // cell (0x17295c), so its window is the zero-length native one.
            self.clock_wait = Some(ClockWait { deadline: self.now });
            return Ok(Some(VmYield::WaitUntil(self.now)));
        }
        Ok(None)
    }

    /// The native `wait` handler (RVA 0x15c480).
    ///
    /// The handler reads exactly five attribute literals — `input`
    /// (0x7de428), `se` (0x7de430), `time` (0x7de434), `video` (0x7d8a44) and
    /// `scenario` (0x7de43c) — and engages one predicate cell, then writes
    /// the script status through 0x1558a0: `1` for `input=1` (the click-wait
    /// status), else `4`. The per-frame tick (0x1507d4) clears the status
    /// once the predicate holds, and `e:getScriptWaitReason` (body 0x1c1830)
    /// reports the cell as one of `time`/`textTween`/`textClearTween`/
    /// `sound`/`video`.
    ///
    /// Precedence and the branches this adapter establishes:
    /// - `input` 0 or 1 selects the status value only; `input=2` gates on
    ///   engine bytes `[engine+0x24..0x26]` and the debug-skip cell
    ///   `[engine+0x33d0]`, which the adapter does not keep, so it fails by
    ///   name.
    /// - `se` needs the engine SE table `[engine+0x3968]` keyed by the
    ///   `seplay` `id`; the adapter's play path does not record that key, so
    ///   the `se` wait fails by name (`SATD-artemis-wait-predicates`).
    /// - `video` engages the video wait; the `video` tag itself is
    ///   Unsupported here, so the native completion ("not playing") holds at
    ///   the first tick.
    /// - `scenario` 1 is the `textTween` wait and 2 the `textClearTween`
    ///   wait; the adapter draws message text statically (no tween path), so
    ///   their completion test ("no active tween", window vtable
    ///   `+0xf0`/`+0xf4`) also holds at the first tick. Any other value falls
    ///   through to the clock wait, exactly as the handler's `scenario`
    ///   comparison does.
    /// - the clock wait stores `time + clock()` in `[engine+0xacc]`; the
    ///   tick expires it strictly after the deadline. The adapter keeps the
    ///   deadline and resumes at the host clock (`WaitUntil`). The tick's
    ///   pending-voice prolongation is gated on `[engine+0x1b]`, which is not
    ///   established, so it is not claimed here.
    /// - `eq` is not read natively: the framework's `tag()` routes `p.eq` to
    ///   `e:enqueueTag` (`system/adv/func.lua:4-9`), so the key is accepted
    ///   and changes nothing at the handler.
    fn begin_wait(&mut self, tag: &Tag) -> Result<Option<VmYield>> {
        tag.only(host_map::WAIT_ATTRIBUTES)?;
        let input = tag.int("input")?.unwrap_or(0);
        ensure!(
            (0..=1).contains(&input),
            "{}: tag `wait`: `input={input}` is outside the established 0..=1 modes; \
             the `input=2` branch gates on engine bytes [engine+0x24..0x26] and the \
             debug-skip cell [engine+0x33d0], neither of which the adapter keeps \
             (handler {:#x}, SATD-artemis-wait-predicates)",
            tag.origin(),
            host_map::WAIT_HANDLER
        );
        if tag.attr("se").is_some() {
            bail!(
                "{}: tag `wait`: the `se` wait keys the engine SE table [engine+0x3968] \
                 by the `seplay` id and waits for its play state to reach 0 \
                 ([engine+0xad3]/[engine+0xad4]); this adapter's play path does not \
                 record the id, so the registered-SE branch is not established \
                 (handler {:#x}, SATD-artemis-wait-predicates)",
                tag.origin(),
                host_map::WAIT_HANDLER
            );
        }
        let scenario = tag.int("scenario")?.unwrap_or(0);
        let time = tag.int("time")?.unwrap_or(0);
        // `video` and the two tween scenarios engage their cells with a
        // deadline of the dispatch moment: their completion test holds at the
        // first tick because no video pipeline or text tween exists here.
        let deadline = if tag.attr("video").is_some() || matches!(scenario, 1 | 2) {
            self.now
        } else if time <= 0 {
            // A zero (or negative) `time` still engages the clock cell: the
            // deadline is the dispatch clock, and the tick expires it at the
            // next frame (handler 0x15c480 sets [engine+0xacc] unconditionally
            // on this branch).
            self.now
        } else {
            self.now.saturating_add(time as u64)
        };
        let status = if input == 1 { 1 } else { 4 };
        self.set_script_status(status)?;
        self.clock_wait = Some(ClockWait { deadline });
        Ok(Some(VmYield::WaitUntil(deadline)))
    }

    /// The native `rp` handler (RVA 0x15d5a0) on its queue path.
    ///
    /// With no `backlog` attribute it uses the `writebacklog` flag
    /// `[engine+0x35c8]`; when that is clear the body returns without doing
    /// anything (the boot path reaches exactly this case: `writebacklog
    /// mode="0"` ran first). When the annotation path is active it renders
    /// `s.backlog.annotation` through the renderer entry 0x1b1e40, which is
    /// not modelled.
    fn run_backlog_annotation(&mut self, tag: &Tag) -> Result<()> {
        tag.only(&["backlog"])?;
        let active = tag
            .attr("backlog")
            .map(|value| value != "0")
            .unwrap_or(self.flags.write_backlog);
        if active {
            bail!(
                "{}: tag `rp`: the backlog annotation path renders \
                 `s.backlog.annotation` through 0x1b1e40, which is not modelled \
                 (handler 0x15d5a0)",
                tag.origin()
            );
        }
        Ok(())
    }

    /// One `seton*`/`delon*` registration (handlers 0x1708b0 / 0x171b00).
    ///
    /// The registration stores the callback's `file`/`label` and the event
    /// selector; the removal drops the record with the same selector. The
    /// attribute union is the handler's literal set
    /// ([`host_map::CALLBACK_SET_ATTRIBUTES`]); the framework's
    /// `handler`/`function`/`adv`/`ui`/`btn` keys are carried but never read
    /// by the native body. The event pump that would fire a record is not
    /// modelled (SATD-artemis-event-callbacks).
    fn update_callback(&mut self, tag: &Tag) -> Result<()> {
        let Some((event, side)) = host_map::callback_tag(&tag.name) else {
            bail!(
                "{}: tag `{}` reached the callback dispatcher without an event mapping",
                tag.origin(),
                tag.name
            )
        };
        let flag = |key: &str| tag.attr(key).is_some_and(|value| value.as_ref() != "0");
        let selector = |tag: &Tag| -> Result<i64> {
            for key in ["key", "id", "button"] {
                if let Some(value) = tag.int(key)? {
                    return Ok(value);
                }
            }
            Ok(0)
        };
        match side {
            host_map::CallbackSide::Set => {
                tag.only(host_map::CALLBACK_SET_ATTRIBUTES)?;
                let selector = selector(tag)?;
                let record = CallbackRecord {
                    file: tag.attr("file").map(|value| value.into_owned()),
                    label: tag.attr("label").map(|value| value.into_owned()),
                    key: tag.int("key")?,
                    id: tag.int("id")?,
                    button: tag.int("button")?,
                    penetration: flag("penetration"),
                    key_repeat: flag("keyrepeat"),
                    attrs: tag.attrs.clone(),
                };
                self.callbacks.insert((event, selector), record);
            }
            host_map::CallbackSide::Del => {
                tag.only(host_map::CALLBACK_DEL_ATTRIBUTES)?;
                let selector = selector(tag)?;
                self.callbacks.remove(&(event, selector));
            }
        }
        Ok(())
    }

    /// The native `save` tag (handler RVA 0x15a800).
    ///
    /// The handler reads one attribute, `file` (literal 0x7d8a68). The
    /// variable manager it delegates to (RVA 0x1cd3c0) writes the named file
    /// under `SaveDataPath` as a `BOWS` container and then always refreshes
    /// `saveg.dat` (`BOWG`, the global store) and `system.dat` (`BOWX`, the
    /// system store) — `push 0x47`/`push 0x58` beside those two name literals
    /// at RVA 0x1cd77d..0x1cd82b. Without a name only the two default files
    /// are written. `eq` is not read by the native handler: it is the Lua
    /// `tag()` helper's queue selector (`system/adv/func.lua:4-7`) and travels
    /// inside the command table.
    ///
    /// Variables split by the two-character prefixes `g.`, `s.` and `t.`
    /// (adjacent literals at file 0x3d6f04): `g.*` go to the global store,
    /// `s.*` to the system store, `t.*` are temporary and never persisted, and
    /// every other name is slot ("data") store content. The writes go to the
    /// client Save capability under `SAVEPATH`, never to the game install.
    ///
    /// The record section is the established part of the payload; the native
    /// script-position section is read back by [`Self::load_save`] and left
    /// empty by this writer, and the stream tail is not established. Both are
    /// registered in `SATD.md`, so this writer does not fabricate them.
    fn write_save(&mut self, host: &mut dyn HostServices, tag: &Tag) -> Result<()> {
        tag.only(host_map::SAVE_ATTRIBUTES)?;
        // The native save routine fires `onSave` from inside the variable
        // manager's save entry (0x1cd42a) with `{file=…}` before the
        // containers are written; the registration is one-shot. The retail
        // registration is `onSave = "store"` (`system/init.lua:219`), and
        // `store` runs `saveconv(true)`, whose `e:tag{"var"}` writes are what
        // the manager then reads. The native `e:tag` dispatches immediately
        // (0x1c0691), so those writes land in the store before the write; the
        // adapter's `e:tag` is a queue append, so the queue the handler just
        // filled is drained here, ahead of the store snapshot.
        let pending = self.bindings.queued().len();
        let file = tag.attr("file").map(|value| value.into_owned()).unwrap_or_default();
        self.fire_event_with(EventSlot::Save, Some(&file))?;
        self.drain_host_requests()?;
        if self.bindings.queued().len() > pending {
            ensure!(
                self.run_pump_tags(host, pending, 100_000)?.is_none(),
                "{}: tag `save`: the onSave handler parked on a wait; the native save entry \
                 (0x1cd3c0) cannot stall inside its own store call",
                tag.origin()
            );
        }
        let mut data = Vec::new();
        let mut global = Vec::new();
        let mut system = Vec::new();
        for (name, value) in self.bindings.variables() {
            let record = (name.clone(), value.clone());
            match save::classify(name) {
                save::Store::Global => global.push(record),
                save::Store::System => system.push(record),
                save::Store::Temp => {}
                save::Store::Data => data.push(record),
            }
        }
        let storage = host.storage(self.client).map_err(|error| {
            anyhow::anyhow!(
                "{}: tag `save`: the client Save capability is unavailable: {error}",
                tag.origin()
            )
        })?;
        if let Some(file) = tag.attr("file") {
            let file = save::file_name(&file)?;
            self.store_save(
                storage.as_ref(),
                tag,
                file,
                save::Container::Slot,
                &data,
            )?;
        }
        self.store_save(
            storage.as_ref(),
            tag,
            save::GLOBAL_FILE,
            save::Container::Global,
            &global,
        )?;
        self.store_save(
            storage.as_ref(),
            tag,
            save::SYSTEM_FILE,
            save::Container::System,
            &system,
        )?;
        Ok(())
    }

    /// Writes one container below `SAVEPATH` in the client Save mount.
    fn store_save(
        &self,
        storage: &dyn ClientStorage,
        tag: &Tag,
        file: &str,
        container: save::Container,
        records: &[(String, Vec<u8>)],
    ) -> Result<()> {
        let relative = format!("{}/{}", self.boot.save_path, file);
        let path = VfsPath::new(Mount::Save, &relative).map_err(|error| {
            anyhow::anyhow!(
                "{}: tag `save`: `{relative}` is not a client Save path: {error}",
                tag.origin()
            )
        })?;
        let bytes = save::encode(container, records)
            .with_context(|| format!("{}: tag `save`: `{relative}`", tag.origin()))?;
        storage.write_atomic(&path, &bytes).map_err(|error| {
            anyhow::anyhow!(
                "{}: tag `save`: writing `{relative}` to the client Save mount failed: {error}",
                tag.origin()
            )
        })?;
        log::debug!(
            target: "crysirror_artemis",
            "saved {relative}: {} records, {} bytes container {:?}",
            records.len(),
            bytes.len(),
            container
        );
        Ok(())
    }

    /// The native `load` tag (handler RVA 0x15aa80): the save manager's read
    /// path.
    ///
    /// The wrapper is `sv.loadstart` (`system/adv/fsave.lua`): the load screen
    /// (`ui.asb` label `load`, items 100-108) calls it and it queues
    /// `tag{"load", file=(file..".dat")}`. The manager fires `onLoad` with
    /// `{file=…}` right after the containers are read (`0x1ce3d9`; the retail
    /// registration is `onLoad = "restore"`, `system/init.lua:219`, which runs
    /// `loadconv(true)` and issues the jump to `ui.asb` label `load_next`).
    ///
    /// What this layer does: reads the named `BOWS` slot (when `file` is
    /// present) plus the manager's two defaults `saveg.dat` (`BOWG`) and
    /// `system.dat` (`BOWX`) through the client Save capability, parses the
    /// established envelope (`crate::save`), installs every record's raw bytes
    /// into the variable store, then fires `onLoad`. What it does not do, by
    /// name: apply the `saveg.dat` script-position frames (the eight words per
    /// frame are not established — the reader keeps them verbatim and this
    /// arm logs them), interpret the container tails (reported, not restored),
    /// and rewind the script stream (the retail `restore` continues through
    /// Lua `scriptLoad(scr.ip)`, so the adapter does not invent a cursor
    /// move). A duplicate name across containers takes the last read (named
    /// slot, then `saveg.dat`, then `system.dat` — the writer's own file
    /// order); the native read order is not established and no retail file
    /// carries a duplicate.
    fn load_save(&mut self, host: &mut dyn HostServices, tag: &Tag) -> Result<()> {
        tag.only(host_map::SAVE_ATTRIBUTES)?;
        let storage = host.storage(self.client).map_err(|error| {
            anyhow::anyhow!(
                "{}: tag `load`: the client Save capability is unavailable: {error}",
                tag.origin()
            )
        })?;
        let mut loaded = Vec::new();
        if let Some(file) = tag.attr("file") {
            let file = save::file_name(&file)?.to_string();
            loaded.push((file, save::Container::Slot, true));
        }
        loaded.push((save::GLOBAL_FILE.to_string(), save::Container::Global, false));
        loaded.push((save::SYSTEM_FILE.to_string(), save::Container::System, false));
        let mut installed = 0usize;
        for (file, container, required) in loaded {
            let relative = format!("{}/{}", self.boot.save_path, file);
            let path = VfsPath::new(Mount::Save, &relative).map_err(|error| {
                anyhow::anyhow!(
                    "{}: tag `load`: `{relative}` is not a client Save path: {error}",
                    tag.origin()
                )
            })?;
            let bytes = match storage.read(&path) {
                Ok(bytes) => bytes,
                Err(crysirror_core::Error::NotFound) if !required => {
                    // The manager's two defaults need not exist on a fresh
                    // profile; a named slot the caller asked for must.
                    log::debug!(
                        target: "crysirror_artemis",
                        "load: `{relative}` is not present; skipped"
                    );
                    continue;
                }
                Err(error) => {
                    bail!(
                        "{}: tag `load`: reading `{relative}` from the client Save mount failed: \
                         {error}",
                        tag.origin()
                    );
                }
            };
            let parsed = save::parse(&bytes)
                .with_context(|| format!("{}: tag `load`: `{relative}`", tag.origin()))?;
            ensure!(
                parsed.container == container,
                "{}: tag `load`: `{relative}` carries container {:?}, not {:?}",
                tag.origin(),
                parsed.container,
                container
            );
            if !parsed.frames.is_empty() {
                log::debug!(
                    target: "crysirror_artemis",
                    "load: `{relative}` carries {} script-position frame(s) ({}); the native \
                     cursor application is not established (SATD-artemis-native-save), the \
                     frames are read verbatim",
                    parsed.frames.len(),
                    parsed
                        .frames
                        .iter()
                        .map(|frame| frame.name.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                );
            }
            if !parsed.trailing.is_empty() {
                log::debug!(
                    target: "crysirror_artemis",
                    "load: `{relative}` carries {} trailing byte(s); the native tail is not \
                     established and is not applied",
                    parsed.trailing.len()
                );
            }
            for (name, value) in parsed.records {
                self.bindings.set_variable(&name, &value);
                installed += 1;
            }
        }
        let file = tag.attr("file").map(|value| value.into_owned()).unwrap_or_default();
        // `onLoad` fires after the read (`0x1ce3d9`; `system/init.lua:219`
        // registers `restore`, whose comment reads ロード直後に呼ばれる).
        self.fire_event_with(EventSlot::Load, Some(&file))?;
        self.drain_host_requests()?;
        log::debug!(
            target: "crysirror_artemis",
            "loaded `{file}`: {installed} records"
        );
        Ok(())
    }

    fn load_font(&mut self, host: &mut dyn HostServices, tag: &Tag) -> Result<()> {
        tag.only(&["file", "name"])?;
        let file = tag.required_attr("file")?.to_string();
        let alias = tag
            .attr("name")
            .map(|value| value.into_owned())
            .unwrap_or_else(|| file.clone());
        let bytes = self.pack.open(&file).with_context(|| {
            format!(
                "{}: tag `fontinit`: the pack holds no `{file}`",
                tag.origin()
            )
        })?;
        let library = host
            .font_library(self.client)
            .with_context(|| format!("{}: tag `fontinit`", tag.origin()))?;
        let job = library
            .begin(FontLoadSpec {
                name: alias.clone(),
                source: FontLoadSource::Bytes(bytes.into()),
                face_index: 0,
            })
            .with_context(|| format!("{}: tag `fontinit` face `{alias}`", tag.origin()))?;
        self.pending_fonts.push(PendingFont {
            job,
            alias,
            face: false,
        });
        Ok(())
    }

    fn poll_audio(&mut self, host: &mut dyn HostServices) -> Result<()> {
        let mut index = 0;
        while index < self.pending_audio.len() {
            let pending = self.pending_audio[index].clone();
            let client = self.client;
            match pending.stage {
                Stage::Resource => {
                    let receipt = host.audio_resource_preparation(client, pending.ticket)?;
                    match receipt.phase {
                        AudioPreparePhase::Pending => {
                            index += 1;
                            continue;
                        }
                        AudioPreparePhase::Failed => {
                            let error = receipt
                                .error
                                .unwrap_or_else(|| "no error recorded".into());
                            // The cancelled receipt keeps its slot until
                            // released; a cancelled preparation needs no
                            // result.
                            host.release_audio_resource_preparation(client, pending.ticket)?;
                            // A later request on this channel replaced the
                            // play's preparation; the shared engine reports
                            // the replaced intent as this receipt
                            // (`channel_async.rs` "channel preparation
                            // superseded or stopped"). The native lets the
                            // newest request win and the replaced voice never
                            // starts, so the entry is dropped without an error.
                            if error.contains("superseded or stopped") {
                                log::debug!(
                                    target: "crysirror_artemis",
                                    "audio preparation on channel {} was superseded by a \
                                     later request; the replaced voice never starts",
                                    pending.channel
                                );
                                self.pending_audio.remove(index);
                                continue;
                            }
                            self.pending_audio.remove(index);
                            bail!(
                                "audio resource preparation failed on channel {}: {error}",
                                pending.channel
                            );
                        }
                        AudioPreparePhase::Ready => {
                            let Some(resource) = receipt.resource else {
                                // A later request on the same channel replaced
                                // this preparation; the shared engine reports
                                // the replaced voice as a Ready receipt with no
                                // handle. The native lets the newest request win
                                // and the replaced voice never starts.
                                let superseded = self
                                    .pending_audio
                                    .iter()
                                    .enumerate()
                                    .any(|(other, queued)| {
                                        other > index && queued.channel == pending.channel
                                    });
                                if superseded {
                                    log::debug!(
                                        target: "crysirror_artemis",
                                        "audio preparation on channel {} was replaced by a \
                                         later request; the stale receipt is dropped",
                                        pending.channel
                                    );
                                    self.pending_audio.remove(index);
                                    continue;
                                }
                                bail!(
                                    "audio resource ready without a handle on channel {}",
                                    pending.channel
                                );
                            };
                            host.release_audio_resource_preparation(client, pending.ticket)?;
                            let kept = resource;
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
                                deferred_pan: pending.deferred_pan,
                                deferred_gain: pending.deferred_gain,
                                resource: Some(kept),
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
                            let error = receipt
                                .error
                                .unwrap_or_else(|| "no error recorded".into());
                            // The result is retained until released; release
                            // first so failed and dropped receipts do not eat
                            // the shared preparation capacity.
                            host.release_audio(client, pending.ticket)?;
                            if let Some(resource) = pending.resource {
                                host.release_audio_resource(client, resource)?;
                            }
                            // The same supersession receipt as the resource
                            // stage: the replaced play never starts.
                            if error.contains("superseded or stopped") {
                                log::debug!(
                                    target: "crysirror_artemis",
                                    "audio publication on channel {} was superseded by a \
                                     later request; the replaced voice never starts",
                                    pending.channel
                                );
                                self.pending_audio.remove(index);
                                continue;
                            }
                            self.pending_audio.remove(index);
                            bail!(
                                "audio publication failed on channel {}: {error}",
                                pending.channel
                            );
                        }
                        AudioPreparePhase::Ready => {
                            // A pan or fade that waited for this play applies
                            // to the voice the play just published, in the
                            // native order (play, then the control) — as the
                            // immediate control requests they are.
                            if let Some((pan, fade_ms)) = pending.deferred_pan {
                                host.submit_audio(
                                    client,
                                    AudioRequest::SetPan {
                                        channel: pending.channel,
                                        pan,
                                        fade_ms,
                                    },
                                )?;
                            }
                            // A fade that waited for this play ramps the voice
                            // the play just published, in the native order
                            // (play, then the amplitude ramp).
                            if let Some((gain, fade_ms)) = pending.deferred_gain {
                                host.submit_audio(
                                    client,
                                    AudioRequest::FadeGain {
                                        channel: pending.channel,
                                        gain,
                                        fade_ms,
                                        stop_after: false,
                                    },
                                )?;
                            }
                            // The published play's receipt is retained until
                            // released; release it here so repeated plays do
                            // not exhaust the shared preparation capacity
                            // (32 per owner). The prepared resource handle
                            // goes the same way: the live voice keeps its own
                            // lease, so the table (256 per client) only needs
                            // it until the publication lands.
                            host.release_audio(client, pending.ticket)?;
                            if let Some(resource) = pending.resource {
                                host.release_audio_resource(client, resource)?;
                            }
                            self.pending_audio.remove(index);
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// Polls the `takess`/`savess` captures and drops each ready product.
    ///
    /// The renderer keeps a capture's frame texture alive while a reader
    /// holds it; the native screenshot bitmap's consumers are not modelled
    /// (SATD-artemis-capture-consumer), so the reader is released the moment
    /// the capture lands and the lease retires with the next frame.
    fn poll_captures(&mut self) -> Result<()> {
        let mut index = 0;
        while index < self.pending_captures.len() {
            let kind = self.pending_captures[index].0;
            match self.pending_captures[index].1.poll()? {
                ImageProcessState::Pending => index += 1,
                ImageProcessState::Failed(error) => {
                    self.pending_captures.remove(index);
                    bail!("{kind} capture failed: {error}");
                }
                ImageProcessState::Ready(image) => {
                    log::debug!(
                        target: "crysirror_artemis",
                        "{kind} capture ready ({}x{}); the native screenshot bitmap has no \
                         modelled consumer, so the frame lease is released",
                        image.size()[0],
                        image.size()[1]
                    );
                    self.pending_captures.remove(index);
                }
            }
        }
        Ok(())
    }

    fn poll_fonts(&mut self, host: &mut dyn HostServices) -> Result<()> {
        if self.pending_fonts.is_empty() {
            return Ok(());
        }
        let library = host.font_library(self.client)?;
        let mut index = 0;
        while index < self.pending_fonts.len() {
            let pending = self.pending_fonts[index].clone();
            match library.status(pending.job)? {
                crysirror_core::service::FontLoadState::Pending => index += 1,
                crysirror_core::service::FontLoadState::Ready(info) => {
                    self.fonts.insert(pending.alias, info.alias);
                    self.pending_fonts.remove(index);
                }
                crysirror_core::service::FontLoadState::Failed(error) => {
                    self.pending_fonts.remove(index);
                    bail!("font `{}` failed to load: {error}", pending.alias);
                }
            }
        }
        Ok(())
    }

    /// Applies a `var system="unixtime"` answer once the host clock worker
    /// produced it. The native body reads the clock synchronously
    /// (0x17a88f → 0x21d160) and writes the decimal seconds under `name`
    /// (`vtable+0x10` at 0x17a8a3); the shared sample is a worker dependency,
    /// so the write moves here and the step holds the stream until it lands.
    fn poll_pending_variable(&mut self) -> Result<()> {
        let Some(mut pending) = self.pending_variable.take() else {
            return Ok(());
        };
        match pending.query.poll()? {
            CivilTimeState::Pending => {
                self.pending_variable = Some(pending);
                Ok(())
            }
            CivilTimeState::Failed(error) => bail!(
                "{}: tag `var`: `system=\"unixtime\"` is unavailable: the host civil \
                 clock failed ({error})",
                pending.origin
            ),
            CivilTimeState::Ready(time) => {
                self.bindings
                    .set_variable(&pending.name, time.unix_ms.div_euclid(1000).to_string());
                Ok(())
            }
        }
    }

    /// The command table a `tags.<name>` handler receives.
    ///
    /// Element 1 is the tag name. A named attribute keeps its name; a bare
    /// word in `.iet` (`[loading off logo]`) is the positional argument at that
    /// slot, and the native readers key those `"0"`, `"1"`, … — `.asb` stores
    /// the same keys and `system/adv/func.lua` reads `p["0"]`/`p["1"]`.
    fn command_table(&mut self, tag: &Tag) -> Result<Value> {
        let command = self.lua.new_table();
        self.lua
            .table_mut(command)?
            .set_key(Key::Int(1), Value::str(&tag.name));
        let mut positional = 0usize;
        for (name, value) in &tag.attrs {
            match value {
                Some(value) => self.lua.set_field(command, name, Value::bytes(value))?,
                None => {
                    let key = positional.to_string();
                    positional += 1;
                    self.lua.set_field(command, &key, Value::str(name))?;
                }
            }
        }
        Ok(Value::Table(command))
    }

    fn run_lua_tag(&mut self, tag: Tag) -> Result<Option<VmYield>> {
        let Some(handler) = self.bindings.lua_tag(&self.lua, &tag.name) else {
            bail!(
                "{}: unknown tag `{}`: the native catalogue has no entry and the handler table \
                 installed by `e:setTagFilter` has no `{}` function",
                tag.origin(),
                tag.name,
                tag.name
            );
        };
        if !matches!(handler, Value::Function(_)) {
            bail!(
                "{}: unknown tag `{}`: the native catalogue has no entry and `tags.{}` is \
                 not a function",
                tag.origin(),
                tag.name,
                tag.name
            );
        }
        self.call_lua_tag(handler, &tag)?;
        Ok(None)
    }

    /// Calls one `tags.<name>` handler and reports whether it consumed the tag.
    ///
    /// The game's handlers are declared `function tags.<name>(e, param)`
    /// (`system/extend/script.lua`, 112 definitions) and return `1` for
    /// "handled" and `0` for "let the native handler run"
    /// (`system/adv/system.lua:248-304`: `tags.jump`/`tags.call` return 0
    /// unless `cond` suppresses the command, `tags.stop` returns 0 unless the
    /// skip must be cancelled). A handler that returns nothing (like
    /// `tags.wt`) counts as consumed: the script did its work.
    fn call_lua_tag(&mut self, handler: Value, tag: &Tag) -> Result<bool> {
        let command = self.command_table(tag)?;
        self.sync_host_state();
        let returned = self
            .lua
            .call(
                &handler,
                vec![self.bindings.object(), command],
                &mut self.bindings,
            )
            .with_context(|| {
                format!("{}: Lua handler `tags.{}` failed", tag.origin(), tag.name)
            })?;
        self.drain_host_requests()?;
        Ok(match returned.first() {
            Some(Value::Bool(value)) => *value,
            Some(Value::Int(value)) => *value != 0,
            Some(Value::Num(value)) => *value != 0.,
            _ => true,
        })
    }

    /// Bounded JSON diagnostics for the runtime's inspection surface.
    pub fn diagnostics(&self) -> Vec<u8> {
        let unlisted: serde_json::Map<String, serde_json::Value> = self
            .bindings
            .diagnostics()
            .iter()
            .map(|(name, count)| (name.clone(), serde_json::Value::from(*count)))
            .collect();
        let report = serde_json::json!({
            "engine": "artemis",
            "boot": self.boot.script,
            "canvas": self.boot.canvas,
            "fps": self.boot.fps,
            "labels": self.frames.last().map(|frame| frame.labels.keys().cloned().collect::<Vec<_>>()).unwrap_or_default(),
            "frame": self.frame,
            "queued": self.bindings.queued().len(),
            "layers": self.layers.keys().cloned().collect::<Vec<_>>(),
            "image_misses": self.image_misses.iter().cloned().collect::<Vec<_>>(),
            "degraded": self.degraded.iter().cloned().collect::<Vec<_>>(),
            "pending_audio": self.pending_audio.len(),
            "fonts": self.fonts.keys().cloned().collect::<Vec<_>>(),
            "unlisted_methods": unlisted,
        });
        serde_json::to_vec(&report).unwrap_or_default()
    }
}
