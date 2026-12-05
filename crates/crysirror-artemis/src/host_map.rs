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
    /// `e:var`); Lua execution goes through shared `crysirror-lua`.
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
            NATIVE_TAGS.len() + CLUA_METHODS.len() + OFF_TABLE_METHODS.len() + AST_COMMANDS.len(),
        );
        for entry in NATIVE_TAGS {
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
    Entry { name: "scetween", route: Route::Open("message-container layout policy not established") },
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
    Entry { name: "chgmsg", route: Route::Open("message-container layout policy not established") },
    Entry { name: "/chgmsg", route: Route::Open("message-container layout policy not established") },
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
    Entry { name: "flip", route: Route::Open("screen transition API not established") },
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
    Entry { name: "setTagFilter", route: Route::Open("filter semantics not established") },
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

/// Looks up a native tag name.
pub fn native_tag(name: &str) -> Option<&'static Entry> {
    NATIVE_TAGS.iter().find(|entry| entry.name == name)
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
    missing
}
