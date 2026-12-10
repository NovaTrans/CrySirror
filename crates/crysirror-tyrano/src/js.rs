// SPDX-License-Identifier: MPL-2.0
//! The script side: game variables and JavaScript evaluation.
//!
//! TyranoScript's variables are JavaScript objects: `f` (game,
//! `TYRANO.kag.stat.f`), `sf` (system, `TYRANO.kag.variable.sf`), `tf`
//! (temporary) and `mp` (the running macro's parameters). `[eval]`,
//! `[iscript]` and `&` entities run game JavaScript with those names in
//! scope (`kag.evalScript`, `kag.embScript`), so they live in a Boa
//! context with a `TYRANO`/`TG` object carrying the parts of the engine
//! state scripts read. Calls from scripts into the engine (`startTag`,
//! jumps, saves) are queued as [`Request`]s and run by the VM when the
//! script returns. Everything a script touches that this module does
//! not provide is undefined, so a game relying on it fails with the
//! script error it would raise.
use anyhow::{Result, anyhow};
use boa_engine::object::FunctionObjectBuilder;
use boa_engine::property::Attribute;
use boa_engine::{Context, JsResult, JsString, JsValue, NativeFunction, Source};
use serde_json::Value as J;
use std::cell::RefCell;

/// An engine call made by a script, run after it returns.
#[derive(Clone, Debug, PartialEq)]
pub enum Request {
    /// `kag.ftag.startTag(name, pm)` (and the `nextOrder…` helpers mapped
    /// onto `jump`).
    Tag(String, Vec<(String, String)>),
    /// `kag.ftag.nextOrder()`.
    NextOrder,
    /// `menu.doSave(slot)`, `menu.loadGame(slot)`, … by name.
    Menu(String, Vec<J>),
    /// `console.log`/`alert` output.
    Log(String),
    /// A `<script>` of an HTML fragment, run after the current script.
    Script(String),
    /// Page work needing the VM (`animate`, `stop`, `timer`, …).
    Page(String, J),
}

thread_local! {
    static REQUESTS: RefCell<Vec<Request>> = const { RefCell::new(Vec::new()) };
}

pub(crate) fn push(r: Request) {
    REQUESTS.with(|q| q.borrow_mut().push(r));
}

/// The scripts' view of the engine object. `TG` in `evalScript` is the
/// kag object; globally `TG` and `TYRANO` are the tyrano object, whose
/// `kag` is the kag object (and `kag.kag` itself).
const PRELUDE: &str = r#"
var TYRANO = { kag: {} };
(function () {
    var kag = TYRANO.kag;
    kag.kag = kag;
    kag.tyrano = TYRANO;
    kag.stat = { f: {}, mp: {}, stack: { if: [], call: [], macro: [] }, charas: {}, jcharas: {}, map_macro: {}, map_label: {}, font: {}, default_font: {} };
    kag.variable = { sf: {}, tf: { system: { backlog: [] } } };
    kag.config = {};
    kag.tmp = {};
    kag.define = { BASE_DIV_NAME: "tyrano_base" };
    kag.ftag = {
        startTag: function (name, pm) { __tyrano_tag(String(name), pm || {}); },
        nextOrder: function () { __tyrano_next(); },
        nextOrderWithLabel: function (label, storage) {
            var pm = {}; if (label) pm.target = label; if (storage) pm.storage = storage;
            __tyrano_tag("jump", pm);
        },
    };
    kag.menu = {};
    kag.layer = {};
    ["doSave", "loadGame", "showMenu", "displaySave", "displayLoad", "displayLog", "setQuickSave", "loadQuickSave", "doSetAutoSave", "loadAutoSave", "hideMenu", "resetSaveData"].forEach(function (n) {
        kag.menu[n] = function () { __tyrano_menu(n, Array.prototype.slice.call(arguments)); };
    });
    // `menu.getSaveData`: the slot list in localStorage, else empty slots.
    kag.menu.getSaveData = function () {
        var s = localStorage.getItem(kag.config.projectID + "_tyrano_data");
        if (s) return JSON.parse(s);
        var n = parseInt(kag.config.configSaveSlotNum) || 5, data = [];
        var title = window.tyrano_lang ? $.lang("not_saved") : "まだ、保存されているデータがありません";
        for (var i = 0; i < n; i++) data.push({ title: title, current_order_index: 0, save_date: "", img_data: "", stat: {} });
        return { kind: "save", version: "2", data: data };
    };
    kag.evalScript = function (s) { __tyrano_eval(s); };
    kag.embScript = function (s) { return __tyrano_emb(s); };
    kag.saveSystemVariable = function () {};
    kag.getStack = function (name) { var s = kag.stat.stack[name]; return s[s.length - 1]; };
    kag.log = function () {};
    kag.error = function (m) { throw new Error(String(m)); };
    kag.warning = function (m) { console.log("warning: " + m); };
    TYRANO.get = function (n) { return kag[n]; };
})();
var TG = TYRANO;
// The page's global object. Navigation and pop-ups belong to the browser
// host: they are reported, not performed.
var window = this;
window.open = function (url) { __tyrano_log("window.open(" + url + ") is not performed"); return null; };
var document = { title: "" };
var navigator = { userAgent: "CrySirror", language: "ja" };
var console = { log: function () { __tyrano_log(Array.prototype.join.call(arguments, " ")); } };
console.error = console.log; console.warn = console.log; console.info = console.log; console.debug = console.log;
var alert = function (m) { __tyrano_log("alert: " + m); };
function __tyrano_eval(__s) {
    var TG = TYRANO.kag;
    var f = TG.stat.f, sf = TG.variable.sf, tf = TG.variable.tf, mp = TG.stat.mp;
    eval(__s);
}
function __tyrano_emb(__s) {
    var f = TYRANO.kag.stat.f, sf = TYRANO.kag.variable.sf, tf = TYRANO.kag.variable.tf, mp = TYRANO.kag.stat.mp;
    try {
        return eval("(" + __s + ")");
    } catch (e) {
        try { return eval(__s); } catch (e2) { return undefined; }
    }
}
"#;

pub struct Js {
    pub ctx: Context,
}

fn arg(args: &[JsValue], i: usize) -> JsValue {
    args.get(i).cloned().unwrap_or_default()
}

fn to_json(v: &JsValue, ctx: &mut Context) -> J {
    v.to_json(ctx).ok().flatten().unwrap_or(J::Null)
}

/// `pm` of a `startTag` call: own enumerable properties as strings.
fn pm_pairs(v: &JsValue, ctx: &mut Context) -> JsResult<Vec<(String, String)>> {
    let mut out = Vec::new();
    if let Some(o) = v.as_object() {
        for k in o.own_property_keys(ctx)? {
            let key = k.to_string();
            let val = o.get(k, ctx)?;
            out.push((key, val.to_string(ctx)?.to_std_string_escaped()));
        }
    }
    Ok(out)
}

impl Js {
    pub fn new() -> Result<Self> {
        let mut ctx = Context::default();
        let reg = |ctx: &mut Context, name: &str, f: NativeFunction| -> Result<()> {
            let func = FunctionObjectBuilder::new(ctx.realm(), f).name(JsString::from(name)).build();
            ctx.register_global_property(JsString::from(name), func, Attribute::all()).map_err(|e| anyhow!("{e}"))
        };
        reg(
            &mut ctx,
            "__tyrano_tag",
            NativeFunction::from_fn_ptr(|_, args, ctx| {
                let name = arg(args, 0).to_string(ctx)?.to_std_string_escaped();
                let pm = pm_pairs(&arg(args, 1), ctx)?;
                push(Request::Tag(name, pm));
                Ok(JsValue::undefined())
            }),
        )?;
        reg(
            &mut ctx,
            "__tyrano_next",
            NativeFunction::from_fn_ptr(|_, _, _| {
                push(Request::NextOrder);
                Ok(JsValue::undefined())
            }),
        )?;
        reg(
            &mut ctx,
            "__tyrano_menu",
            NativeFunction::from_fn_ptr(|_, args, ctx| {
                let name = arg(args, 0).to_string(ctx)?.to_std_string_escaped();
                let list = match to_json(&arg(args, 1), ctx) {
                    J::Array(a) => a,
                    _ => Vec::new(),
                };
                push(Request::Menu(name, list));
                Ok(JsValue::undefined())
            }),
        )?;
        reg(
            &mut ctx,
            "__tyrano_log",
            NativeFunction::from_fn_ptr(|_, args, ctx| {
                let s = arg(args, 0).to_string(ctx)?.to_std_string_escaped();
                push(Request::Log(s));
                Ok(JsValue::undefined())
            }),
        )?;
        ctx.eval(Source::from_bytes(PRELUDE)).map_err(|e| anyhow!("TyranoScript prelude: {e}"))?;
        crate::jq::register(&mut ctx)?;
        Ok(Js { ctx })
    }

    pub fn take_requests() -> Vec<Request> {
        REQUESTS.with(|q| std::mem::take(&mut *q.borrow_mut()))
    }

    fn global_fn(&mut self, name: &str) -> Result<boa_engine::JsObject> {
        let g = self.ctx.global_object();
        let v = g.get(JsString::from(name), &mut self.ctx).map_err(|e| anyhow!("{e}"))?;
        v.as_object().ok_or_else(|| anyhow!("{name} is not a function"))
    }

    /// `kag.evalScript`: runs statements; the error text on failure.
    pub fn eval_script(&mut self, s: &str) -> std::result::Result<(), String> {
        let f = self.global_fn("__tyrano_eval").map_err(|e| e.to_string())?;
        match f.call(&JsValue::undefined(), &[JsValue::from(JsString::from(s))], &mut self.ctx) {
            Ok(_) => {
                let _ = self.ctx.run_jobs();
                Ok(())
            }
            Err(e) => Err(e.to_string()),
        }
    }

    /// `kag.embScript`: the expression's value (undefined on errors).
    pub fn emb(&mut self, s: &str) -> JsValue {
        let Ok(f) = self.global_fn("__tyrano_emb") else { return JsValue::undefined() };
        f.call(&JsValue::undefined(), &[JsValue::from(JsString::from(s))], &mut self.ctx).unwrap_or_default()
    }

    /// `String(value)`.
    pub fn string(&mut self, v: &JsValue) -> String {
        v.to_string(&mut self.ctx).map(|s| s.to_std_string_escaped()).unwrap_or_default()
    }

    pub fn emb_string(&mut self, s: &str) -> String {
        let v = self.emb(s);
        self.string(&v)
    }

    /// JS truthiness of the expression (`if (embScript(exp))`).
    pub fn truthy(&mut self, s: &str) -> bool {
        self.emb(s).to_boolean()
    }

    /// `embScript(cond) != true` is false: loose equality with `true`
    /// (`1`, `"1"` and `true` pass; `2` and `"yes"` do not).
    pub fn loosely_true(&mut self, s: &str) -> bool {
        let v = self.emb(s);
        v.equals(&JsValue::from(true), &mut self.ctx).unwrap_or(false)
    }

    /// Evaluate source in the global scope (plugins, `[loadjs]`).
    pub fn eval_global(&mut self, src: &str, path: &str) -> std::result::Result<(), String> {
        let p = std::path::Path::new(path);
        match self.ctx.eval(Source::from_bytes(src.as_bytes()).with_path(p)) {
            Ok(_) => {
                let _ = self.ctx.run_jobs();
                Ok(())
            }
            Err(e) => Err(e.to_string()),
        }
    }

    fn path_value(&mut self, path: &str) -> JsValue {
        let src = format!("(function(){{ try {{ return {path}; }} catch (e) {{ return undefined; }} }})()");
        self.ctx.eval(Source::from_bytes(src.as_bytes())).unwrap_or_default()
    }

    /// A JSON snapshot of a value reachable from the global scope.
    pub fn get_json(&mut self, path: &str) -> J {
        let v = self.path_value(path);
        to_json(&v, &mut self.ctx)
    }

    /// Assign JSON to a global path (`TYRANO.kag.stat.f = …`).
    pub fn set_json(&mut self, path: &str, value: &J) -> Result<()> {
        let src = format!("{path} = {};", serde_json::to_string(value)?);
        self.ctx.eval(Source::from_bytes(src.as_bytes())).map_err(|e| anyhow!("{path}: {e}"))?;
        Ok(())
    }

    /// Set a string property on a global object path.
    pub fn set_str(&mut self, path: &str, key: &str, value: &str) -> Result<()> {
        let src = format!("{path}[{}] = {};", serde_json::to_string(key)?, serde_json::to_string(value)?);
        self.ctx.eval(Source::from_bytes(src.as_bytes())).map_err(|e| anyhow!("{path}.{key}: {e}"))?;
        Ok(())
    }

    /// A config value as scripts left it (`TYRANO.kag.config[key]`).
    pub fn config(&mut self, key: &str) -> Option<String> {
        let o = self.path_value("TYRANO.kag.config");
        let o = o.as_object()?.clone();
        let v = o.get(JsString::from(key), &mut self.ctx).ok()?;
        if v.is_undefined() {
            return None;
        }
        Some(self.string(&v))
    }

    fn call(&mut self, f: &str, args: &[JsValue]) -> std::result::Result<JsValue, String> {
        let func = self.global_fn(f).map_err(|e| e.to_string())?;
        let r = func.call(&JsValue::undefined(), args, &mut self.ctx).map_err(|e| e.to_string());
        let _ = self.ctx.run_jobs();
        r
    }

    /// Run a JavaScript-defined tag.
    pub fn run_tag(&mut self, name: &str, pm: &[(String, String)]) -> std::result::Result<(), String> {
        let m: serde_json::Map<String, J> = pm.iter().map(|(k, v)| (k.clone(), J::String(v.clone()))).collect();
        let pm = JsValue::from_json(&J::Object(m), &mut self.ctx).map_err(|e| e.to_string())?;
        self.call("__tyrano_run_tag", &[JsValue::from(JsString::from(name)), pm]).map(|_| ())
    }

    /// Names of the JavaScript-defined tags.
    pub fn js_tags(&mut self) -> Vec<String> {
        match self.get_json("__tyrano_script_tags()") {
            J::Array(a) => a.into_iter().filter_map(|v| v.as_str().map(str::to_string)).collect(),
            _ => Vec::new(),
        }
    }

    /// The engine's tags as script-visible `master_tag` entries.
    pub fn register_builtins(&mut self, defs: &J) -> std::result::Result<(), String> {
        let v = JsValue::from_json(defs, &mut self.ctx).map_err(|e| e.to_string())?;
        self.call("__tyrano_register_builtins", &[v]).map(|_| ())
    }

    /// Dispatch a DOM event to jQuery handlers (bubbling); true when a
    /// handler stopped it.
    pub fn fire(&mut self, id: usize, ev: &str, x: f32, y: f32) -> std::result::Result<bool, String> {
        self.call("__dom_fire", &[JsValue::from(id as f64), JsValue::from(JsString::from(ev)), JsValue::from(x as f64), JsValue::from(y as f64)]).map(|v| v.to_boolean())
    }

    pub fn has_handler(&mut self, id: usize, ev: &str) -> bool {
        self.call("__dom_has", &[JsValue::from(id as f64), JsValue::from(JsString::from(ev))]).is_ok_and(|v| v.to_boolean())
    }

    /// A queued callback (`animate` completion, timers).
    pub fn callback_with(&mut self, cb: u64, args: &[J]) -> std::result::Result<(), String> {
        let mut vals = Vec::new();
        for a in args {
            vals.push(JsValue::from_json(a, &mut self.ctx).map_err(|e| e.to_string())?);
        }
        let arr = boa_engine::object::builtins::JsArray::from_iter(vals, &mut self.ctx);
        self.call("__tyrano_cb", &[JsValue::from(cb as f64), arr.into()]).map(|_| ())
    }

    pub fn callback(&mut self, cb: u64) -> std::result::Result<(), String> {
        self.call("__tyrano_cb", &[JsValue::from(cb as f64)]).map(|_| ())
    }

    pub fn set_storage(&mut self, store: &J) {
        if let Ok(v) = JsValue::from_json(store, &mut self.ctx) {
            let _ = self.call("__tyrano_set_storage", &[v]);
        }
    }

    /// `stat.mp` from macro parameters.
    pub fn set_mp(&mut self, pm: &[(String, String)]) -> Result<()> {
        let m: serde_json::Map<String, J> = pm.iter().map(|(k, v)| (k.clone(), J::String(v.clone()))).collect();
        self.set_json("TYRANO.kag.stat.mp", &J::Object(m))
    }

    pub fn mp(&mut self) -> Vec<(String, String)> {
        let o = self.path_value("TYRANO.kag.stat.mp");
        let Some(o) = o.as_object() else { return Vec::new() };
        let mut out = Vec::new();
        if let Ok(keys) = o.own_property_keys(&mut self.ctx) {
            for k in keys {
                let key = k.to_string();
                if let Ok(v) = o.get(k, &mut self.ctx) {
                    out.push((key, self.string(&v)));
                }
            }
        }
        out
    }

    /// `mp[key]` as a string when defined (`%key` entities).
    pub fn mp_get(&mut self, key: &str) -> Option<String> {
        let o = self.path_value("TYRANO.kag.stat.mp");
        let o = o.as_object()?.clone();
        if !o.has_own_property(JsString::from(key), &mut self.ctx).unwrap_or(false) {
            return None;
        }
        let v = o.get(JsString::from(key), &mut self.ctx).ok()?;
        Some(self.string(&v))
    }

    /// Mirror a scalar engine state field scripts read (`stat.current_scenario`, …).
    pub fn stat_set(&mut self, key: &str, value: J) {
        let g = self.path_value("TYRANO.kag.stat");
        if let Some(o) = g.as_object()
            && let Ok(v) = JsValue::from_json(&value, &mut self.ctx)
        {
            let _ = o.set(JsString::from(key), v, false, &mut self.ctx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn variables_entities_and_conditions() {
        let mut js = Js::new().unwrap();
        js.eval_script("f.a = 2; sf.b = 'x'; tf.c = [1, 2];").unwrap();
        assert_eq!(js.emb_string("f.a + 1"), "3");
        assert_eq!(js.emb_string("tf.c"), "1,2");
        assert!(js.truthy("f.a == 2"));
        assert!(!js.loosely_true("f.a"));
        assert!(js.loosely_true("f.a - 1"));
        assert_eq!(js.emb_string("nope.x"), "undefined");
        js.set_mp(&[("storage".into(), "a.png".into())]).unwrap();
        assert_eq!(js.mp_get("storage").as_deref(), Some("a.png"));
        js.eval_script("TG.kag.ftag.startTag('jump', {target: '*x'}); console.log('hi', 1)").unwrap();
        assert_eq!(Js::take_requests(), [Request::Tag("jump".into(), vec![("target".into(), "*x".into())]), Request::Log("hi 1".into())]);
        assert!(js.eval_script("undefined_fn()").is_err());
        assert_eq!(js.get_json("TYRANO.kag.variable.sf"), serde_json::json!({"b": "x"}));
    }
}
