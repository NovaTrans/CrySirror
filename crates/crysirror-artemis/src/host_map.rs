//! Native API contract inventory for Artemis Rev.3083.
//!
//! The denominator is unknown and is marked as such in
//! `docs/native-api/artemis.md`: `macroadd`/`macrodel` register tags at run
//! time, the game's Lua framework adds its own `tags.*` handlers and luabind
//! builds the `CLua` registry at run time. This table is the static lower bound
//! the executable exposes (146 native tag names, 44 `CLua` bound methods) plus
//! the five `e:<name>` calls the scripts make that the static table does not
//! hold.
//!
//! Every entry carries one [`Route`], which is a decided contract:
//!
//! * [`State::Handled`] — the adapter implements the native semantics and
//!   forwards the capability to a shared service. Attributes outside the
//!   accepted vocabulary fail visibly, so a handled tag cannot silently drop a
//!   native field.
//! * [`State::Unsupported`] — a deliberate refusal with a reason. The call
//!   fails visibly and issues no network, process or platform side effect.
//! * [`State::Open`] — the contract is not established. The call fails
//!   visibly; the entry is registered in `SATD.md`.
//!
//! `OriginalNoop` is not used: no native call in this sample was confirmed to
//! be a no-op.

/// Shared capability a decided contract forwards to, or a refusal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    /// Adapter-local control flow and VM state (`jump`, `calllua`, `e:now`,
    /// `e:var`, `chgmsg`'s container selection); Lua execution goes through
    /// shared `crysirror-lua`.
    Control,
    /// Retained layer state plus shared scene commands: encoded pack images
    /// are published with `upload_encoded_image` and the layer is submitted
    /// with `HostServices::submit`.
    Layer,
    /// The capture family: `begin_canvas_image` / `begin_canvas_region_image`
    /// / `begin_layer_prefix_image` / `begin_layer_prefix_image_over` /
    /// `begin_layer_target_image` / `begin_frame_capture`.
    Capture,
    /// Shared audio: `begin_audio_resource` / `begin_encoded_audio_resource`
    /// to prepare, `audio_playing` / `audio_info` for channel transport.
    Audio,
    /// Shared text: `font_library` for faces and `text_measurement` for
    /// metrics; the adapter never shapes glyphs itself.
    Text,
    /// `InputFrame` only; the host owns the event loop.
    Input,
    /// One presented frame: the native `flip` swaps buffers, and the host
    /// presents at the step boundary (`VmAdapter::step`), so the adapter only
    /// names that boundary. The native handler (RVA 0x172810) reads no
    /// attribute: it tests the engine's stop flag and calls the renderer's
    /// present, nothing else.
    Present,
    /// Game framework `tags.<name>` handler, run unchanged on the shared Lua
    /// VM. The adapter supplies the dispatch point only.
    LuaSide,
    /// Native `BOWG`/`BOWX` save containers: `export_original_save` /
    /// `import_original_save` keep their default `Unsupported`.
    Save,
    /// Deliberate refusal with the reason carried inline.
    Unsupported(&'static str),
    /// Contract not established: the call fails visibly and the entry is
    /// self-admitted technical debt.
    Open(&'static str),
}

/// Whether an entry is a decided contract or still open.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum State {
    Handled,
    Unsupported,
    Open,
}

impl Route {
    pub const fn state(self) -> State {
        match self {
            Route::Control
            | Route::Layer
            | Route::Capture
            | Route::Audio
            | Route::Text
            | Route::Input
            | Route::Present
            | Route::LuaSide => State::Handled,
            Route::Save | Route::Unsupported(_) => State::Unsupported,
            Route::Open(_) => State::Open,
        }
    }

    /// Shared capability family this route forwards to. Empty for refusals.
    pub const fn capability(self) -> &'static str {
        match self {
            Route::Control => "adapter control flow over shared crysirror-lua",
            Route::Layer => "upload_encoded_image + HostServices::submit scene commands",
            Route::Capture => "begin_canvas_image / begin_layer_prefix_image family",
            Route::Audio => {
                "begin_audio_resource / begin_encoded_audio_resource + audio_playing / audio_info"
            }
            Route::Text => "font_library / text_measurement",
            Route::Input => "InputFrame",
            Route::Present => "host presents one frame at the VmAdapter::step boundary",
            Route::LuaSide => "game framework tags.<name> on shared crysirror-lua",
            Route::Save => "export_original_save / import_original_save (default Unsupported)",
            Route::Unsupported(_) | Route::Open(_) => "",
        }
    }

    /// Why a route refuses the call, if it does.
    pub const fn reason(self) -> Option<&'static str> {
        match self {
            Route::Unsupported(reason) | Route::Open(reason) => Some(reason),
            _ => None,
        }
    }
}

/// One name from the static native surface and its contract.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry {
    pub name: &'static str,
    pub route: Route,
}

/// Which static surface a name came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Namespace {
    /// Native tag catalogue, 146 names at `exe` 0x3d7058-0x3d76b3.
    Tag,
    /// `CLua` bound methods: the contiguous 44-name table at 0x3e0308 plus the
    /// five names the scripts call that the table does not hold.
    Method,
    /// `.ast` command vocabulary; these are Lua-side, not native.
    AstCommand,
}

/// One inventory row: the name, its namespace and its contract.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Row {
    pub namespace: Namespace,
    pub entry: Entry,
}

/// The full contract inventory, built deterministically in table order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Inventory {
    rows: Vec<Row>,
}

impl Inventory {
    pub fn build() -> Self {
        let mut rows = Vec::with_capacity(
            NATIVE_TAGS.len()
                + EXTRA_TAGS.len()
                + CLUA_METHODS.len()
                + OFF_TABLE_METHODS.len()
                + AST_COMMANDS.len(),
        );
        for entry in NATIVE_TAGS.iter().chain(EXTRA_TAGS) {
            rows.push(Row {
                namespace: Namespace::Tag,
                entry: *entry,
            });
        }
        for entry in CLUA_METHODS.iter().chain(OFF_TABLE_METHODS) {
            rows.push(Row {
                namespace: Namespace::Method,
                entry: *entry,
            });
        }
        for entry in AST_COMMANDS {
            rows.push(Row {
                namespace: Namespace::AstCommand,
                entry: *entry,
            });
        }
        Self { rows }
    }

    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    pub fn count(&self, state: State) -> usize {
        self.rows
            .iter()
            .filter(|row| row.entry.route.state() == state)
            .count()
    }

    pub fn find(&self, namespace: Namespace, name: &str) -> Option<&Row> {
        self.rows
            .iter()
            .find(|row| row.namespace == namespace && row.entry.name == name)
    }
}

/// Native tag catalogue: 146 names, `exe` 0x3d7058-0x3d76b3.
///
/// `macroadd`/`macrodel` add more names at run time, so this is a lower
/// bound, not the accepted command set.
pub const NATIVE_TAGS: &[Entry] = &[
    Entry { name: "backlog", route: Route::Open("backlog storage model not established") },
    Entry { name: "goto", route: Route::Open("`goto` vs `jump` distinction not established") },
    Entry { name: "tag", route: Route::Open("native `tag` vs `e:tag` relationship not established") },
    Entry { name: "stop", route: Route::Control },
    Entry { name: "jump", route: Route::Control },
    Entry { name: "call", route: Route::Control },
    Entry { name: "return", route: Route::Control },
    Entry { name: "exit", route: Route::Control },
    Entry { name: "calllua", route: Route::Control },
    Entry { name: "callnative", route: Route::Open("native function registry lives in .data and cannot be separated statically") },
    Entry { name: "debug", route: Route::Open("debug channel semantics not established") },
    Entry { name: "debugprint", route: Route::Open("debug channel semantics not established") },
    Entry { name: "debugreload", route: Route::Open("debug channel semantics not established") },
    Entry { name: "dialog", route: Route::Open("dialog host surface not established") },
    Entry { name: "caption", route: Route::Open("window caption ownership not established") },
    Entry { name: "statusbar", route: Route::Open("status-bar host surface not established") },
    Entry { name: "openbrowser", route: Route::Unsupported("external browser process") },
    Entry { name: "keyconfig", route: Route::Open("key configuration model not established") },
    Entry { name: "mouse", route: Route::Open("pointer mode model not established") },
    Entry { name: "rclick", route: Route::Open("pointer mode model not established") },
    Entry { name: "avoid", route: Route::Open("native input-wait grammar not established") },
    Entry { name: "autosave", route: Route::Save },
    Entry { name: "save", route: Route::Save },
    Entry { name: "load", route: Route::Save },
    Entry { name: "unison", route: Route::Open("native input-wait grammar not established") },
    Entry { name: "reset", route: Route::Open("native reset semantics not established") },
    Entry { name: "slider", route: Route::Open("UI widget model not established") },
    Entry { name: "uidel", route: Route::Open("UI widget model not established") },
    Entry { name: "@", route: Route::Open("click-wait grammar not established") },
    Entry { name: "wait", route: Route::Input },
    Entry { name: "rt", route: Route::Open("real-time wait grammar not established") },
    Entry { name: "scein", route: Route::Unsupported("PS Vita SCE platform API") },
    Entry { name: "sceout", route: Route::Unsupported("PS Vita SCE platform API") },
    Entry { name: "fontdefault", route: Route::Open("default-face binding not established") },
    Entry { name: "fontinit", route: Route::Text },
    Entry { name: "/font", route: Route::Open("font stack model not established") },
    Entry { name: "scetween", route: Route::Control },
    Entry { name: "prohibit", route: Route::Open("message-container layout policy not established") },
    Entry { name: "indent", route: Route::Open("message-container layout policy not established") },
    Entry { name: "wordparts", route: Route::Open("message-container layout policy not established") },
    Entry { name: "ruby", route: Route::Open("ruby layout model not established") },
    Entry { name: "/ruby", route: Route::Open("ruby layout model not established") },
    Entry { name: "link", route: Route::Open("link/hotspot model not established") },
    Entry { name: "/link", route: Route::Open("link/hotspot model not established") },
    Entry { name: "linkreset", route: Route::Open("link/hotspot model not established") },
    Entry { name: "linkenable", route: Route::Open("link/hotspot model not established") },
    Entry { name: "linkdisable", route: Route::Open("link/hotspot model not established") },
    Entry { name: "chgmsg", route: Route::Control },
    Entry { name: "/chgmsg", route: Route::Control },
    Entry { name: "backloglayer", route: Route::Open("backlog storage model not established") },
    Entry { name: "writebacklog", route: Route::Open("backlog storage model not established") },
    Entry { name: "glyph", route: Route::Open("glyph cache model not established") },
    Entry { name: "ime", route: Route::Open("IME session binding not established") },
    Entry { name: "automode", route: Route::Open("mode flag model not established") },
    Entry { name: "alreadyread", route: Route::Open("mode flag model not established") },
    Entry { name: "hide", route: Route::Open("mode flag model not established") },
    Entry { name: "exec", route: Route::Unsupported("external process") },
    Entry { name: "lyc", route: Route::Layer },
    Entry { name: "lydel", route: Route::Layer },
    Entry { name: "lyrename", route: Route::Open("attribute naming the new layer id not established") },
    Entry { name: "lyprop", route: Route::Open("layer property vocabulary has no shared mapping yet") },
    Entry { name: "lyshader", route: Route::Unsupported("D3DX9 custom shader profile has no shared shader path") },
    Entry { name: "lyevent", route: Route::Open("native editor model not established") },
    Entry { name: "lydrag", route: Route::Open("native editor model not established") },
    Entry { name: "lyedit", route: Route::Open("native editor model not established") },
    Entry { name: "lysave", route: Route::Capture },
    Entry { name: "lytween", route: Route::Open("tween model has no shared mapping yet") },
    Entry { name: "lytweendel", route: Route::Open("tween model has no shared mapping yet") },
    Entry { name: "tweenset", route: Route::Open("tween model has no shared mapping yet") },
    Entry { name: "/tweenset", route: Route::Open("tween model has no shared mapping yet") },
    Entry { name: "anime", route: Route::Open("animation model has no shared mapping yet") },
    Entry { name: "animedel", route: Route::Open("animation model has no shared mapping yet") },
    Entry { name: "setonclick", route: Route::Open("event-callback registration model not established") },
    Entry { name: "delonclick", route: Route::Open("event-callback registration model not established") },
    Entry { name: "setonrollover", route: Route::Open("event-callback registration model not established") },
    Entry { name: "delonrollover", route: Route::Open("event-callback registration model not established") },
    Entry { name: "setonrollout", route: Route::Open("event-callback registration model not established") },
    Entry { name: "delonrollout", route: Route::Open("event-callback registration model not established") },
    Entry { name: "setondragin", route: Route::Open("event-callback registration model not established") },
    Entry { name: "delondragin", route: Route::Open("event-callback registration model not established") },
    Entry { name: "setondrag", route: Route::Open("event-callback registration model not established") },
    Entry { name: "delondrag", route: Route::Open("event-callback registration model not established") },
    Entry { name: "setondragout", route: Route::Open("event-callback registration model not established") },
    Entry { name: "delondragout", route: Route::Open("event-callback registration model not established") },
    Entry { name: "setonpush", route: Route::Open("event-callback registration model not established") },
    Entry { name: "delonpush", route: Route::Open("event-callback registration model not established") },
    Entry { name: "setonautomodein", route: Route::Open("event-callback registration model not established") },
    Entry { name: "delonautomodein", route: Route::Open("event-callback registration model not established") },
    Entry { name: "setonautomodeout", route: Route::Open("event-callback registration model not established") },
    Entry { name: "delonautomodeout", route: Route::Open("event-callback registration model not established") },
    Entry { name: "setoncommandskipin", route: Route::Open("event-callback registration model not established") },
    Entry { name: "deloncommandskipin", route: Route::Open("event-callback registration model not established") },
    Entry { name: "setoncommandskipout", route: Route::Open("event-callback registration model not established") },
    Entry { name: "deloncommandskipout", route: Route::Open("event-callback registration model not established") },
    Entry { name: "setoncontrolskipin", route: Route::Open("event-callback registration model not established") },
    Entry { name: "deloncontrolskipin", route: Route::Open("event-callback registration model not established") },
    Entry { name: "setoncontrolskipout", route: Route::Open("event-callback registration model not established") },
    Entry { name: "deloncontrolskipout", route: Route::Open("event-callback registration model not established") },
    Entry { name: "setonhidein", route: Route::Open("event-callback registration model not established") },
    Entry { name: "delonhidein", route: Route::Open("event-callback registration model not established") },
    Entry { name: "setonhideout", route: Route::Open("event-callback registration model not established") },
    Entry { name: "delonhideout", route: Route::Open("event-callback registration model not established") },
    Entry { name: "setonbacklogin", route: Route::Open("event-callback registration model not established") },
    Entry { name: "delonbacklogin", route: Route::Open("event-callback registration model not established") },
    Entry { name: "setonbacklogout", route: Route::Open("event-callback registration model not established") },
    Entry { name: "delonbacklogout", route: Route::Open("event-callback registration model not established") },
    Entry { name: "setonwindowbutton", route: Route::Open("event-callback registration model not established") },
    Entry { name: "delonwindowbutton", route: Route::Open("event-callback registration model not established") },
    Entry { name: "setondirchg", route: Route::Open("event-callback registration model not established") },
    Entry { name: "delondirchg", route: Route::Open("event-callback registration model not established") },
    Entry { name: "setonvideofinish", route: Route::Unsupported("video completion callback has no shared decoder frame path") },
    Entry { name: "delonvideofinish", route: Route::Unsupported("video completion callback has no shared decoder frame path") },
    Entry { name: "setonsoundfinish", route: Route::Open("event-callback registration model not established") },
    Entry { name: "delonsoundfinish", route: Route::Open("event-callback registration model not established") },
    Entry { name: "flip", route: Route::Present },
    Entry { name: "trans", route: Route::Open("screen transition API not established") },
    Entry { name: "takess", route: Route::Capture },
    Entry { name: "savess", route: Route::Capture },
    Entry { name: "splay", route: Route::Audio },
    Entry { name: "sfadein", route: Route::Open("volume unit and fade curve not established") },
    Entry { name: "sfadeout", route: Route::Open("volume unit and fade curve not established") },
    Entry { name: "sstop", route: Route::Audio },
    Entry { name: "sxfade", route: Route::Open("volume unit and fade curve not established") },
    Entry { name: "sfade", route: Route::Open("volume unit and fade curve not established") },
    Entry { name: "span", route: Route::Open("pan has no shared channel property") },
    Entry { name: "seplay", route: Route::Audio },
    Entry { name: "sefadein", route: Route::Open("volume unit and fade curve not established") },
    Entry { name: "sefadeout", route: Route::Open("volume unit and fade curve not established") },
    Entry { name: "sestop", route: Route::Audio },
    Entry { name: "sefade", route: Route::Open("volume unit and fade curve not established") },
    Entry { name: "sepan", route: Route::Open("pan has no shared channel property") },
    Entry { name: "voice", route: Route::Audio },
    Entry { name: "/voice", route: Route::Audio },
    Entry { name: "video", route: Route::Unsupported("video frame presentation has no shared decoder frame path") },
    Entry { name: "vibrate", route: Route::Unsupported("device vibration outside the host contract") },
    Entry { name: "if", route: Route::Open("`estimate=` expression language not established") },
    Entry { name: "elseif", route: Route::Open("`estimate=` expression language not established") },
    Entry { name: "loop", route: Route::Open("`loop` grammar not established") },
    Entry { name: "file", route: Route::Open("script-file switching by a native tag not established") },
    Entry { name: "httpget", route: Route::Unsupported("network request") },
    Entry { name: "httppost", route: Route::Unsupported("network request") },
    Entry { name: "purchase", route: Route::Unsupported("storefront platform service") },
    Entry { name: "trophy", route: Route::Unsupported("trophy platform service") },
    Entry { name: "macroadd", route: Route::Open("macro registration grammar not established") },
    Entry { name: "macrodel", route: Route::Open("macro registration grammar not established") },
    Entry { name: "EXIT", route: Route::Control },
];

/// Native tags the engine registers outside the contiguous 146-name table.
///
/// The constructor (RVA 0x148a70) registers the 146 table names and six more by
/// literal: `lua` → 0xb7ee0 (the shared platform stub), `print` → 0x15ccb0,
/// `rp` → 0x15d5a0, `font` → 0x15dca0, `skip` → 0x165a20, `var` → 0x178380.
/// `var` and `skip` are issued by the shipped framework
/// (`system/init.lua:79-85,498`, `system/adv/system.lua:...`), so the accepted
/// command set is 152 names, not 146; the contiguous table is only its
/// largest contiguous run. The four remaining names keep no row: nothing in
/// the corpus issues them as tags.
pub const EXTRA_TAGS: &[Entry] = &[
    Entry { name: "var", route: Route::Control },
    Entry { name: "skip", route: Route::Open("native skip control semantics not established") },
];

/// The native `var` handler (RVA 0x178380); every unresolved `system=` query
/// names it so the contract gap is locatable in the executable.
pub const VAR_HANDLER: u32 = 0x178380;

/// The native `chgmsg` handler (RVA 0x162590, absolute 0x562590).
///
/// The constructor registers it beside the name literal at file 0x3d7200
/// (`mov edx, 0x562590` at RVA 0x14a67b, before the pair is built at
/// 0x5882f0 and inserted at 0x588300); `/chgmsg` is the literal at 0x3d7208
/// with RVA 0x162ba0 (`CHGMSG_END_HANDLER`). The handler reads exactly three
/// attribute literals: `stack` (file 0x3de4ec), `id` (0x3de38c) and `layered`
/// (0x3de820). It pushes the previous container id onto the engine's string
/// stack unless `stack="0"` (exact compare with file 0x3d7f1c), then selects
/// the container record for `id`, calls the per-layer draw-mode helper
/// `0x5dca30` (`layered="0"` → mode -1, other values → mode +1, absent →
/// mode 0, leave), and publishes the id through the engine's variable channel
/// as `s.current_message_layer` (file 0x3de828, vtable slot +0x14). No
/// position, size, style or text-area constant is read or compared here: the
/// container record is copied from the engine default at `[this+0x347c]`
/// (vtable 0x3d6754) and its geometry/style/text area are written by the layer
/// and text tags, which stay Open. An `id`-less call mints an integer through
/// the engine's generator `0x57ed00`; that rule is not established either.
pub const CHGMSG_HANDLER: u32 = 0x162590;

/// The `/chgmsg` handler (RVA 0x162ba0): pops the engine's container stack
/// (`[this+0x3468]`..`[this+0x3478]`) and republishes the restored id; an
/// empty stack logs the mismatched-tag message (file 0x3de870, it names the
/// current container) and leaves the selection unchanged.
pub const CHGMSG_END_HANDLER: u32 = 0x162ba0;

/// The native variable `chgmsg` writes for the selected container.
pub const MESSAGE_LAYER_VARIABLE: &str = "s.current_message_layer";

/// Attributes the native `chgmsg` handler reads.
pub const CHGMSG_ATTRIBUTES: &[&str] = &["id", "layered", "stack"];

/// The native `scetween` handler (RVA 0x15e2c0, absolute 0x55e2c0).
///
/// The tag constructor registers it beside the name literal at file 0x3d7190
/// (`push 0x7d8590` at RVA 0x14a1f8, `mov edx, 0x55e2c0` at 0x14a219, pair
/// built at 0x5882f0, inserted at 0x588300). The handler is a transition-spec
/// parser: it reads no position, size, face or text-area constant.
///
/// `mode="init"` selects one list by `type` and clears it. `in`, `out`, `show`
/// and `hide` select the per-container maps at `[this+0x3550]`, `+0x3558`,
/// `+0x3560`, `+0x3568`, keyed by the current container id `[this+0x3450]`
/// (0x57e8c0 is the map `operator[]`, then begin=end); `backlog_down_in`,
/// `backlog_down_out`, `backlog_up_in` and `backlog_up_out` select the renderer
/// vectors at `[[this+0x6c]+0x2bc]`, `+0x2c8`, `+0x2d4`, `+0x2e0`.
///
/// `mode="add"` parses one track and appends it to the same list:
/// `param` (left/top/alpha/xscale/yscale/rotate, each also with an `entire`
/// prefix), `ease` (the names in [`SCETWEEN_EASES`]), `diff` (parsed as
/// `atof` 0x6c879f; `alpha` divides by 255.0, `xscale`/`yscale` by 100.0 —
/// constants 0x85be00/0x85bde4), `time` falling back to `msec` and `delay`
/// (parsed as `atoi` 0x6cbcef), and `randomdelay` (`"0"` is false, any other
/// present value true; absent is false).
///
/// Any other `mode` and any other `type` are no-ops (the comparisons fall to
/// the epilogue at 0x16053d). An unlisted `param` keeps the handler's default
/// slot 6 and is still appended. An absent or unknown `ease` is not
/// established: the native slot `[ebp-0xb0]` is only written on a match, so
/// the appended track carries an uninitialized ordinal. The adapter refuses
/// that branch by name instead of inventing one.
pub const SCETWEEN_HANDLER: u32 = 0x15e2c0;

/// Attributes the native `scetween` handler reads.
pub const SCETWEEN_ATTRIBUTES: &[&str] = &[
    "mode",
    "type",
    "param",
    "ease",
    "diff",
    "time",
    "msec",
    "delay",
    "randomdelay",
];

/// Easing names in the native compare order; the index is the ordinal the
/// handler stores in the track (first compare 0x15f01f, last 0x15fd74).
pub const SCETWEEN_EASES: &[&str] = &[
    "none",
    "easein_quad",
    "easeout_quad",
    "easeinout_quad",
    "easein_cubic",
    "easeout_cubic",
    "easeinout_cubic",
    "easein_quart",
    "easeout_quart",
    "easeinout_quart",
    "easein_quint",
    "easeout_quint",
    "easeinout_quint",
    "easein_expo",
    "easeout_expo",
    "easeinout_expo",
    "easein_circ",
    "easeout_circ",
    "easeinout_circ",
    "easein_sine",
    "easeout_sine",
    "easeinout_sine",
    "easein_back",
    "easeout_back",
    "easeinout_back",
    "easein_elastic",
    "easeout_elastic",
    "easeinout_elastic",
    "easein_bounce",
    "easeout_bounce",
    "easeinout_bounce",
];

/// Native answer shape of one `system=` query of the `var` tag.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SystemValue {
    /// A fixed text the handler pushes as the answer.
    Text(&'static str),
    /// A decimal integer read from engine state and stored under `name`.
    Integer,
    /// A window flag, stored as `1`/`0` because the framework compares the
    /// variable against the strings `"1"` and `"0"`
    /// (`system/adv/func.lua:99-108`, `system/adv/adv.lua:377-387`).
    Flag,
}

/// One established `system=` subquery, with the handler address that proves it.
///
/// The handler compares the `system` attribute against key literals in this
/// relative order (`call 0x52cc60` with the literal in `edx`); each entry
/// records the call that performs the comparison. The answer branches read:
///
/// * `os` — pushes the literal `windows` (file 0x3df088).
/// * `screen_width` / `screen_height` — call the stage extent fields, which are
///   `0x1434d0` → `[ecx+0x90]` and `0x1434e0` → `[ecx+0x94]`.
/// * `fullscreen` — virtual slot `+0x54` of the window object
///   (`[this+0x10]+0x80`, vtable `0x3d6668`, RTTI COL 0x863e88 →
///   `CMainWindow@artemis`) resolves to `0x126b90` (`mov al, [ecx+0x5c]; ret`),
///   the flag the same vtable's `+0x50` (0x1f32f0) toggles with `WS_POPUP` and
///   `SetWindowPos` in the `exec command="fullscreen"` path.
///
/// Any `system=` value outside this table stays Open: the handler's remaining
/// comparisons are not part of this contract and must not be answered by guess.
pub const SYSTEM_QUERIES: &[SystemQuery] = &[
    SystemQuery { key: "os", compare: 0x17a8d6, value: SystemValue::Text("windows") },
    SystemQuery { key: "screen_width", compare: 0x17a94b, value: SystemValue::Integer },
    SystemQuery { key: "screen_height", compare: 0x17a9be, value: SystemValue::Integer },
    SystemQuery { key: "fullscreen", compare: 0x17aa31, value: SystemValue::Flag },
];

/// One row of [`SYSTEM_QUERIES`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SystemQuery {
    /// Key compared against the `system` attribute.
    pub key: &'static str,
    /// Address of the equality call that accepts this key.
    pub compare: u32,
    /// Native answer shape.
    pub value: SystemValue,
}

/// The established answer for `key`, if the handler's proof is recorded.
pub fn system_query(key: &str) -> Option<&'static SystemQuery> {
    SYSTEM_QUERIES.iter().find(|query| query.key == key)
}

/// The contiguous `CLua` bound-method name table: 44 names at 0x3e0308.
pub const CLUA_METHODS: &[Entry] = &[
    Entry { name: "include", route: Route::Control },
    Entry { name: "setHttpResponse", route: Route::Unsupported("network response injection") },
    Entry { name: "debugSkip", route: Route::Open("debug channel semantics not established") },
    Entry { name: "now", route: Route::Control },
    Entry { name: "getFrameNumber", route: Route::Control },
    Entry { name: "isFileExists", route: Route::Control },
    Entry { name: "convertEncoding", route: Route::Open("charset conversion matrix not established") },
    Entry { name: "enqueueTag", route: Route::Control },
    Entry { name: "setMagicPath", route: Route::Open("asset-prefix directive semantics not established") },
    Entry { name: "setEventFilter", route: Route::Open("filter semantics not established") },
    Entry { name: "setTagFilter", route: Route::Control },
    Entry { name: "getScriptStatus", route: Route::Open("script status model not established") },
    Entry { name: "setLogFilter", route: Route::Open("filter semantics not established") },
    Entry { name: "getScriptWaitReason", route: Route::Open("wait-reason vocabulary not established") },
    Entry { name: "setScriptStatus", route: Route::Open("script status model not established") },
    Entry { name: "setScriptStack", route: Route::Open("script stack model not established") },
    Entry { name: "getScriptStack", route: Route::Open("script stack model not established") },
    Entry { name: "restoreFontCache", route: Route::Open("native font cache container not established") },
    Entry { name: "getScriptBlock", route: Route::Open("script block model not established") },
    Entry { name: "bindSurface", route: Route::Open("surface binding lifecycle not established") },
    Entry { name: "setEventHandler", route: Route::Open("event handler model not established") },
    Entry { name: "unbindSurface", route: Route::Open("surface binding lifecycle not established") },
    Entry { name: "bindSurfaceAsync", route: Route::Open("surface binding lifecycle not established") },
    Entry { name: "isLoadingSurface", route: Route::Open("surface binding lifecycle not established") },
    Entry { name: "clearSurfaceLoadQueue", route: Route::Open("surface binding lifecycle not established") },
    Entry { name: "isPush", route: Route::Input },
    Entry { name: "loadPngComments", route: Route::Open("native PNG comment container not established") },
    Entry { name: "isDownEdge", route: Route::Open("Artemis key-code table not established") },
    Entry { name: "isDown", route: Route::Open("Artemis key-code table not established") },
    Entry { name: "isDecide", route: Route::Input },
    Entry { name: "isUpEdge", route: Route::Open("Artemis key-code table not established") },
    Entry { name: "getTouchCount", route: Route::Input },
    Entry { name: "getMousePoint", route: Route::Input },
    Entry { name: "setUseMultiTouch", route: Route::Input },
    Entry { name: "getTouchPoint", route: Route::Input },
    Entry { name: "setFlickSensitivity", route: Route::Input },
    Entry { name: "setUseTouchHold", route: Route::Input },
    Entry { name: "setUseGlobalCapture", route: Route::Input },
    Entry { name: "overrideKey", route: Route::Open("Artemis key-code table not established") },
    Entry { name: "callShellExecute", route: Route::Unsupported("external process") },
    Entry { name: "initNis", route: Route::Unsupported("NIS middleware") },
    Entry { name: "dumpMemoryStatus", route: Route::Open("native memory report not established") },
    Entry { name: "writeClipboard", route: Route::Unsupported("host clipboard write outside the service contract") },
    Entry { name: "callOeAPI", route: Route::Unsupported("platform API") },
];

/// `e:<name>` calls the scripts make that the static table does not hold.
pub const OFF_TABLE_METHODS: &[Entry] = &[
    Entry { name: "var", route: Route::Control },
    Entry { name: "tag", route: Route::Control },
    Entry { name: "file", route: Route::Open("`e:file` path resolution not established") },
    Entry { name: "random", route: Route::Open("native random stream and range not established") },
    Entry { name: "debug", route: Route::Open("debug channel semantics not established") },
];

/// `.ast` command vocabulary (23 names). Every one is a Lua-side `tags.*`
/// handler: the adapter resolves the dispatch point and the game's own Lua
/// function does the work.
pub const AST_COMMANDS: &[Entry] = &[
    Entry { name: "text", route: Route::LuaSide },
    Entry { name: "name", route: Route::LuaSide },
    Entry { name: "vo", route: Route::LuaSide },
    Entry { name: "fg", route: Route::LuaSide },
    Entry { name: "rt2", route: Route::LuaSide },
    Entry { name: "msgoff", route: Route::LuaSide },
    Entry { name: "bg", route: Route::LuaSide },
    Entry { name: "se", route: Route::LuaSide },
    Entry { name: "ex", route: Route::LuaSide },
    Entry { name: "lvo", route: Route::LuaSide },
    Entry { name: "bgm", route: Route::LuaSide },
    Entry { name: "cgdel", route: Route::LuaSide },
    Entry { name: "extrans", route: Route::LuaSide },
    Entry { name: "excall", route: Route::LuaSide },
    Entry { name: "layer_reset", route: Route::LuaSide },
    Entry { name: "sceneend", route: Route::LuaSide },
    Entry { name: "scenestart", route: Route::LuaSide },
    Entry { name: "eval", route: Route::LuaSide },
    Entry { name: "gotitle", route: Route::LuaSide },
    Entry { name: "select", route: Route::LuaSide },
    Entry { name: "movie", route: Route::LuaSide },
    Entry { name: "quake2", route: Route::LuaSide },
    Entry { name: "msgon", route: Route::LuaSide },
];

/// Native tags the boot chain and framework are evidenced to issue.
///
/// Evidence: `docs/native-api/artemis.md` Execution and Shared services.
pub const USED_TAGS: &[&str] = &[
    "calllua",
    "jump",
    "stop",
    "tag",
    "if",
    "wait",
    "lyc",
    "lydel",
    "lyrename",
    "lyprop",
    "lytween",
    "anime",
    "trans",
    "flip",
    "splay",
    "sfadein",
    "sfadeout",
    "seplay",
    "span",
    "video",
    "save",
    "load",
    "autosave",
];

/// `e:` methods the scripts are evidenced to call.
pub const USED_METHODS: &[&str] = &[
    "include",
    "now",
    "enqueueTag",
    "var",
    "tag",
    "file",
    "random",
    "debug",
];

/// One name of the shipped corpus' used surface, with the evidence its
/// contract cites.
///
/// `evidence` names the engine artefact the contract stands on. Tag rows cite
/// the handler the engine constructor (RVA 0x148a70) registers for the name;
/// method rows cite the `CLua` name table (`exe` 0x3e0308–0x3e05d1, 44 names)
/// or, for the five names the table omits, the corpus call. `exe` offsets are
/// file offsets into `启动程序.exe`, the convention of
/// `docs/native-api/artemis.md`; handler addresses are image-relative RVAs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UsedName {
    pub namespace: Namespace,
    pub name: &'static str,
    pub evidence: &'static str,
}

/// The used surface the 2026-12-05 census of the installed title recorded:
/// 20 native tags and 28 `e:` methods (`docs/validation/artemis.md`,
/// `native_tags_used=20`, `clua_used=28`).
///
/// Every one has an inventory row; the test
/// `artemis_used_surface_contract_complete` pins the state of each so a route
/// cannot be widened or silently dropped.
pub const USED_SURFACE: &[UsedName] = &[
    UsedName { namespace: Namespace::Tag, name: "@", evidence: "exe 0x3d7150; handler 0x15c320" },
    UsedName { namespace: Namespace::Tag, name: "call", evidence: "exe 0x3d707c; handler 0x157ad0" },
    UsedName { namespace: Namespace::Tag, name: "calllua", evidence: "exe 0x3d7094; handler 0x158080" },
    UsedName { namespace: Namespace::Tag, name: "dialog", evidence: "exe 0x3d70c8; handler 0x1590d0" },
    UsedName { namespace: Namespace::Tag, name: "exit", evidence: "exe 0x3d708c; handler 0x157f40" },
    UsedName { namespace: Namespace::Tag, name: "flip", evidence: "exe 0x3d75a0; handler 0x172810" },
    UsedName { namespace: Namespace::Tag, name: "if", evidence: "exe 0x3d7654; handler 0x17d3f0" },
    UsedName { namespace: Namespace::Tag, name: "jump", evidence: "exe 0x3d7074; handler 0x1577a0" },
    UsedName { namespace: Namespace::Tag, name: "load", evidence: "exe 0x3d7128; handler 0x15aa80" },
    UsedName { namespace: Namespace::Tag, name: "lyc", evidence: "exe 0x3d7264; handler 0x166f90" },
    UsedName { namespace: Namespace::Tag, name: "lydel", evidence: "exe 0x3d7268; handler 0x167e80" },
    UsedName { namespace: Namespace::Tag, name: "lyprop", evidence: "exe 0x3d727c; handler 0x168e50" },
    UsedName { namespace: Namespace::Tag, name: "lytweendel", evidence: "exe 0x3d72b8; handler 0x16eb50" },
    UsedName { namespace: Namespace::Tag, name: "reset", evidence: "exe 0x3d7138; handler 0x15afe0" },
    UsedName { namespace: Namespace::Tag, name: "return", evidence: "exe 0x3d7084; handler 0x157df0" },
    UsedName { namespace: Namespace::Tag, name: "seplay", evidence: "exe 0x3d75fc; handler 0x175280" },
    UsedName { namespace: Namespace::Tag, name: "sestop", evidence: "exe 0x3d761c; handler 0x175fb0" },
    UsedName { namespace: Namespace::Tag, name: "stop", evidence: "exe 0x3d706c; handler 0x157690" },
    UsedName { namespace: Namespace::Tag, name: "tag", evidence: "exe 0x3d7068; handler 0x157300" },
    UsedName { namespace: Namespace::Tag, name: "wait", evidence: "exe 0x3d7154; handler 0x15c480" },
    UsedName { namespace: Namespace::Method, name: "bindSurface", evidence: "exe 0x3e042c" },
    UsedName { namespace: Namespace::Method, name: "convertEncoding", evidence: "exe 0x3e0358" },
    UsedName { namespace: Namespace::Method, name: "debugSkip", evidence: "exe 0x3e0328" },
    UsedName { namespace: Namespace::Method, name: "enqueueTag", evidence: "exe 0x3e0368" },
    UsedName { namespace: Namespace::Method, name: "getMousePoint", evidence: "exe 0x3e04ec" },
    UsedName { namespace: Namespace::Method, name: "getScriptStack", evidence: "exe 0x3e03f8" },
    UsedName { namespace: Namespace::Method, name: "getScriptStatus", evidence: "exe 0x3e03a4" },
    UsedName { namespace: Namespace::Method, name: "getScriptWaitReason", evidence: "exe 0x3e03c4" },
    UsedName { namespace: Namespace::Method, name: "getTouchCount", evidence: "exe 0x3e04dc" },
    UsedName { namespace: Namespace::Method, name: "include", evidence: "exe 0x3e0308; def 0x1bc151" },
    UsedName { namespace: Namespace::Method, name: "isDown", evidence: "exe 0x3e04bc" },
    UsedName { namespace: Namespace::Method, name: "isDownEdge", evidence: "exe 0x3e04b0" },
    UsedName { namespace: Namespace::Method, name: "isFileExists", evidence: "exe 0x3e0348" },
    UsedName { namespace: Namespace::Method, name: "isUpEdge", evidence: "exe 0x3e04d0" },
    UsedName { namespace: Namespace::Method, name: "now", evidence: "exe 0x3e0334" },
    UsedName { namespace: Namespace::Method, name: "overrideKey", evidence: "exe 0x3e0558" },
    UsedName { namespace: Namespace::Method, name: "restoreFontCache", evidence: "exe 0x3e0408" },
    UsedName { namespace: Namespace::Method, name: "setEventHandler", evidence: "exe 0x3e0438" },
    UsedName { namespace: Namespace::Method, name: "setFlickSensitivity", evidence: "exe 0x3e0520" },
    UsedName { namespace: Namespace::Method, name: "setMagicPath", evidence: "exe 0x3e0374" },
    UsedName { namespace: Namespace::Method, name: "setScriptStatus", evidence: "exe 0x3e03d8" },
    UsedName { namespace: Namespace::Method, name: "setTagFilter", evidence: "exe 0x3e0394; def 0x1bc0c5/0x1c1640" },
    UsedName { namespace: Namespace::Method, name: "setUseMultiTouch", evidence: "exe 0x3e04fc" },
    UsedName { namespace: Namespace::Method, name: "var", evidence: "script usage only; the 44-name table omits it" },
    UsedName { namespace: Namespace::Method, name: "tag", evidence: "exe 0x3d7068; script usage only" },
    UsedName { namespace: Namespace::Method, name: "file", evidence: "exe 0x3d7668; script usage only" },
    UsedName { namespace: Namespace::Method, name: "random", evidence: "script usage only; the 44-name table omits it" },
    UsedName { namespace: Namespace::Method, name: "debug", evidence: "exe 0x3d70a8; script usage only" },
];

/// One name that both the native catalogue and the Lua `tags.*` set own.
///
/// The ruling is the framework's own: a script command whose name has a
/// `tags.<name>` handler is rewritten into `calllua tags.<name>`
/// (`system/adv/mainloop.lua:186-191`), so the Lua handler runs first and its
/// return value decides. `1` consumes the command; `0` lets the native handler
/// run. A queued tag (`e:tag`) is a native request the Lua side already issued,
/// so it dispatches natively — `syswait` queues `{"wait"}` from inside
/// `tags.wait`, which would otherwise re-enter that handler forever.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DualTag {
    pub name: &'static str,
    /// Native handler the engine constructor (RVA 0x148a70) registers.
    pub native: &'static str,
    /// The framework's handler and where it is defined.
    pub lua: &'static str,
    /// What that handler returns and what the return means.
    pub decision: &'static str,
}

/// The six names both tables own, with the static evidence that settles them.
pub const DUAL_PRECEDENCE: &[DualTag] = &[
    DualTag {
        name: "call",
        native: "0x157ad0",
        lua: "system/adv/system.lua:298 `function tags.call(e, param)`",
        decision: "returns 0 unless `cond` evaluates false, which returns 1 to skip the call; \
                   a 0 return lets the native label call run",
    },
    DualTag {
        name: "goto",
        native: "0x157230",
        lua: "system/extend/script.lua:109 `function tags.goto(e, p) gotoScript(p) return 1`",
        decision: "returns 1 unconditionally after `gotoScript`, so the native entry is \
                   unreachable from the framework path",
    },
    DualTag {
        name: "jump",
        native: "0x1577a0",
        lua: "system/adv/system.lua:287 `function tags.jump(e, param)`",
        decision: "returns 0 unless `cond` evaluates false, which returns 1 to skip the jump; \
                   a 0 return lets the native label jump run",
    },
    DualTag {
        name: "stop",
        native: "0x157690",
        lua: "system/adv/system.lua:268 `function tags.stop(e, param)`",
        decision: "returns 0 normally and 1 only to cancel a high-speed skip (`exskip`); \
                   a 0 return lets the native stop run",
    },
    DualTag {
        name: "trans",
        native: "0x172830",
        lua: "system/adv/system.lua:248 `function tags.trans(e, param)`",
        decision: "runs `trans(param)` or queues `{\"trans\"}` and returns 1; returns 0 only \
                   when the parameters name neither a fade/coma nor a type, which lets the \
                   native transition run",
    },
    DualTag {
        name: "wait",
        native: "0x15c480",
        lua: "system/adv/func.lua:466 `function tags.wait(e, p) eqwait(p) return 1`",
        decision: "returns 1 unconditionally after queueing `wait{time=…}`; the native wait \
                   is reached through the queue, which is why a queued tag skips the filter",
    },
];

/// Looks up a native tag name: the contiguous table first, then the six names
/// the constructor registers beside it.
pub fn native_tag(name: &str) -> Option<&'static Entry> {
    NATIVE_TAGS
        .iter()
        .chain(EXTRA_TAGS)
        .find(|entry| entry.name == name)
}

/// Looks up a `CLua` method the static table holds.
pub fn static_method(name: &str) -> Option<&'static Entry> {
    CLUA_METHODS.iter().find(|entry| entry.name == name)
}

/// Looks up a `CLua` method the scripts call but the static table omits.
pub fn off_table_method(name: &str) -> Option<&'static Entry> {
    OFF_TABLE_METHODS.iter().find(|entry| entry.name == name)
}

/// Looks up any `CLua` method: static table first, then the off-table names.
pub fn method(name: &str) -> Option<&'static Entry> {
    static_method(name).or_else(|| off_table_method(name))
}

/// Looks up an `.ast` command name.
pub fn ast_command(name: &str) -> Option<&'static Entry> {
    AST_COMMANDS.iter().find(|entry| entry.name == name)
}

/// Used-surface names that have no inventory row.
///
/// The empty result is the coverage claim: every name the sample's boot chain
/// and framework are known to reach is either handled, refused or open, and
/// never silently missing.
pub fn missing_used_names() -> Vec<(Namespace, &'static str)> {
    let mut missing = Vec::new();
    for name in USED_TAGS {
        if native_tag(name).is_none() {
            missing.push((Namespace::Tag, *name));
        }
    }
    for name in USED_METHODS {
        if method(name).is_none() {
            missing.push((Namespace::Method, *name));
        }
    }
    for entry in AST_COMMANDS {
        if ast_command(entry.name).is_none() {
            missing.push((Namespace::AstCommand, entry.name));
        }
    }
    for used in USED_SURFACE {
        let known = match used.namespace {
            Namespace::Tag => native_tag(used.name).is_some(),
            Namespace::Method => method(used.name).is_some(),
            Namespace::AstCommand => ast_command(used.name).is_some(),
        };
        if !known {
            missing.push((used.namespace, used.name));
        }
    }
    missing
}
