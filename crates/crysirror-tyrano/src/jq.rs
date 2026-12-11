// SPDX-License-Identifier: MPL-2.0
//! The page as game scripts see it: a jQuery subset over the element
//! tree.
//!
//! TyranoScript's own system-screen templates, `[iscript]` blocks and
//! game plugins drive the page with jQuery (`$(".menu_item img").hover`,
//! `$("<div>").css(...).appendTo(...)`) and define tags in JavaScript
//! (`tyrano.plugin.kag.tag.x = {start: …}`). While a script runs, the VM
//! lends its element tree to this thread ([`lend`]); the natives below
//! read and change it directly, and work needing the VM (tweens, timers,
//! storage, saving) is queued as [`crate::js::Request`]s. The jQuery
//! methods are a JS prelude over these natives; a method this prelude
//! does not define throws, so a script relying on it fails visibly.
use crate::dom::{Action, Dom, Id, Kind};
use crate::files::Files;
use crate::js::{Request, push};
use boa_engine::{Context, JsResult, JsValue, js_string};
use std::cell::RefCell;
use std::sync::Arc;

thread_local! {
    static DOM: RefCell<Option<Dom>> = const { RefCell::new(None) };
    static FILES: RefCell<Option<Arc<Files>>> = const { RefCell::new(None) };
}

pub fn lend(dom: Dom, files: Arc<Files>) {
    DOM.with(|d| *d.borrow_mut() = Some(dom));
    FILES.with(|f| *f.borrow_mut() = Some(files));
}

pub fn reclaim() -> Dom {
    DOM.with(|d| d.borrow_mut().take()).unwrap_or_default()
}

fn with_dom<R>(f: impl FnOnce(&mut Dom) -> R) -> Option<R> {
    DOM.with(|d| d.borrow_mut().as_mut().map(f))
}

fn arg(args: &[JsValue], i: usize) -> JsValue {
    args.get(i).cloned().unwrap_or_default()
}

fn s(args: &[JsValue], i: usize, ctx: &mut Context) -> JsResult<String> {
    let v = arg(args, i);
    if v.is_undefined() || v.is_null() {
        return Ok(String::new());
    }
    Ok(v.to_string(ctx)?.to_std_string_escaped())
}

fn id(args: &[JsValue], i: usize) -> Option<Id> {
    arg(args, i).as_number().filter(|n| *n >= 0.).map(|n| n as Id)
}

fn ids_value(ids: Vec<Id>, ctx: &mut Context) -> JsResult<JsValue> {
    let v = serde_json::Value::Array(ids.into_iter().map(|i| serde_json::Value::from(i as u64)).collect());
    JsValue::from_json(&v, ctx)
}

fn ids_arg(args: &[JsValue], i: usize, ctx: &mut Context) -> Vec<Id> {
    match arg(args, i).to_json(ctx).map(Option::unwrap_or_default) {
        Ok(serde_json::Value::Array(a)) => a.iter().filter_map(|v| v.as_u64()).map(|v| v as Id).collect(),
        _ => Vec::new(),
    }
}

/// A selector compound: tag, id, classes, `:visible`/`:first`/`:last`.
#[derive(Default, Debug)]
struct Compound {
    tag: Option<String>,
    id: Option<String>,
    classes: Vec<String>,
    attrs: Vec<(String, Option<String>, bool)>,
    visible: bool,
    first: bool,
    last: bool,
}

fn parse_compound(s: &str) -> Compound {
    let mut c = Compound::default();
    let mut rest = s;
    // [attr=value] / [attr^=value]
    while let Some(open) = rest.find('[') {
        let close = rest[open..].find(']').map_or(rest.len(), |e| open + e);
        let inner = &rest[open + 1..close];
        let prefix = inner.contains("^=");
        let (k, v) = match inner.split_once(if prefix { "^=" } else { "=" }) {
            Some((k, v)) => (k.trim().to_string(), Some(v.trim().trim_matches(['"', '\'']).to_string())),
            None => (inner.trim().to_string(), None),
        };
        c.attrs.push((k, v, prefix));
        rest = &rest[..open];
        if close + 1 < s.len() {
            // Attribute parts after other parts are rare; they are dropped.
        }
    }
    let mut parts = rest.split(':');
    let head = parts.next().unwrap_or("");
    for p in parts {
        match p {
            "visible" => c.visible = true,
            "first" => c.first = true,
            "last" => c.last = true,
            _ => {}
        }
    }
    let mut cur = String::new();
    let mut kind = 't';
    for ch in head.chars().chain(std::iter::once('\0')) {
        if ch == '.' || ch == '#' || ch == '\0' {
            if !cur.is_empty() {
                match kind {
                    't' => c.tag = Some(cur.to_ascii_lowercase()),
                    '#' => c.id = Some(cur.clone()),
                    _ => c.classes.push(cur.clone()),
                }
            }
            cur.clear();
            kind = ch;
        } else {
            cur.push(ch);
        }
    }
    if c.tag.as_deref() == Some("*") {
        c.tag = None;
    }
    c
}

fn matches(dom: &Dom, n: Id, c: &Compound) -> bool {
    let node = dom.node(n);
    if matches!(node.kind, Kind::Text { .. }) {
        return false;
    }
    if let Some(t) = &c.tag
        && crysirror_html::style::tag_of(node) != t
    {
        return false;
    }
    if let Some(i) = &c.id
        && node.attrs.get("id") != Some(i)
    {
        return false;
    }
    if !c.classes.iter().all(|k| node.has_class(k)) {
        return false;
    }
    for (k, v, prefix) in &c.attrs {
        let have = match k.as_str() {
            "src" => match &node.kind {
                Kind::Img(s) => Some(s.clone()),
                _ => node.attrs.get("src").cloned(),
            },
            _ => node.attrs.get(k).cloned(),
        };
        match (have, v) {
            (None, _) => return false,
            (Some(h), Some(v)) if *prefix => {
                if !h.trim_start_matches("./").starts_with(v.trim_start_matches("./")) {
                    return false;
                }
            }
            (Some(h), Some(v)) => {
                if h != *v {
                    return false;
                }
            }
            _ => {}
        }
    }
    if c.visible && !dom.shown(n) {
        return false;
    }
    true
}

/// `$(selector, context)`: descendant combinators, `>` children, commas.
pub fn select(dom: &Dom, sel: &str, roots: &[Id]) -> Vec<Id> {
    let mut out = Vec::new();
    for alt in sel.split(',') {
        let toks: Vec<String> = alt.replace('>', " > ").split_whitespace().map(str::to_string).collect();
        let mut cur: Vec<Id> = roots.to_vec();
        let mut child = false;
        let mut first = true;
        for t in toks {
            if t == ">" {
                child = true;
                continue;
            }
            let c = parse_compound(&t);
            let mut next = Vec::new();
            for r in &cur {
                if !dom.alive(*r) {
                    continue;
                }
                let cands: Vec<Id> = if child { dom.node(*r).children.clone() } else { dom.descendants(*r) };
                for n in cands {
                    if matches(dom, n, &c) && !next.contains(&n) {
                        next.push(n);
                    }
                }
                // `$(".x")` on the document includes the root itself.
                if first && *r == dom.root && matches(dom, *r, &c) && !next.contains(r) {
                    next.insert(0, *r);
                }
            }
            if c.first {
                next.truncate(1);
            }
            if c.last
                && let Some(l) = next.last().copied()
            {
                next = vec![l];
            }
            cur = next;
            child = false;
            first = false;
        }
        for n in cur {
            if !out.contains(&n) {
                out.push(n);
            }
        }
    }
    out
}

fn css_get(dom: &Dom, n: Id, key: &str) -> String {
    let st = &dom.node(n).style;
    let px = |v: Option<f32>| v.map_or("auto".to_string(), |v| format!("{v}px"));
    match key {
        "left" => px(st.left),
        "top" => px(st.top),
        "width" => px(st.width).replace("auto", "0px"),
        "height" => px(st.height).replace("auto", "0px"),
        "opacity" => st.opacity.to_string(),
        "display" => if st.display { st.display_kind.map_or("block", |_| "block").to_string() } else { "none".to_string() },
        "visibility" => if st.visible { "visible".into() } else { "hidden".into() },
        "z-index" => st.z_index.map_or("auto".into(), |z| z.to_string()),
        "font-size" => px(st.font.size),
        "color" => st.font.color.map_or(String::new(), |c| format!("rgb({}, {}, {})", c[0], c[1], c[2])),
        "background-image" => st.bg_image.as_ref().map_or("none".into(), |b| format!("url(\"{b}\")")),
        k => st.extra.get(k).cloned().unwrap_or_default(),
    }
}

/// `.html()` of a subtree (text with `<br>`; enough for scripts that
/// read back what they wrote).
fn html_of(dom: &Dom, n: Id) -> String {
    let mut out = String::new();
    for c in &dom.node(n).children {
        match &dom.node(*c).kind {
            Kind::Text { text, .. } => out.push_str(text),
            Kind::Br => out.push_str("<br>"),
            Kind::Ruby { base, rt } => out.push_str(&format!("<ruby>{base}<rt>{rt}</rt></ruby>")),
            Kind::Img(src) => out.push_str(&format!("<img src=\"{src}\">")),
            _ => {
                let tag = crysirror_html::style::tag_of(dom.node(*c)).to_string();
                let cls = dom.node(*c).classes.join(" ");
                out.push_str(&format!("<{tag} class=\"{cls}\">{}</{tag}>", html_of(dom, *c)));
            }
        }
    }
    out
}

pub fn register(ctx: &mut Context) -> anyhow::Result<()> {
    use boa_engine::NativeFunction as N;
    let natives: &[(&str, N)] = &[
        (
            "__dom_select",
            N::from_fn_ptr(|_, a, ctx| {
                let sel = s(a, 0, ctx)?;
                let roots = ids_arg(a, 1, ctx);
                let r = with_dom(|d| {
                    let roots = if roots.is_empty() { vec![d.root] } else { roots };
                    select(d, &sel, &roots)
                })
                .unwrap_or_default();
                ids_value(r, ctx)
            }),
        ),
        (
            "__dom_parse",
            N::from_fn_ptr(|_, a, ctx| {
                let html = s(a, 0, ctx)?;
                let r = with_dom(|d| {
                    let holder = d.create(Kind::Div);
                    let extras = crysirror_html::parse::append(d, holder, &html);
                    let kids = d.node(holder).children.clone();
                    for k in &kids {
                        d.detach(*k);
                    }
                    d.remove(holder);
                    for sc in extras.scripts {
                        push(Request::Script(sc));
                    }
                    kids
                })
                .unwrap_or_default();
                ids_value(r, ctx)
            }),
        ),
        (
            "__dom_get",
            N::from_fn_ptr(|_, a, ctx| {
                let (Some(n), what, key) = (id(a, 0), s(a, 1, ctx)?, s(a, 2, ctx)?) else { return Ok(JsValue::undefined()) };
                let v: serde_json::Value = with_dom(|d| {
                    if !d.alive(n) {
                        return serde_json::Value::Null;
                    }
                    let node = d.node(n);
                    match what.as_str() {
                        "css" => css_get(d, n, &key).into(),
                        "attr" => match (key.as_str(), &node.kind) {
                            ("src", Kind::Img(s)) => format!("./{}", s.trim_start_matches("./")).into(),
                            ("class", _) => node.classes.join(" ").into(),
                            _ => node.attrs.get(&key).cloned().map_or(serde_json::Value::Null, Into::into),
                        },
                        "hasClass" => node.has_class(&key).into(),
                        "text" => d.text(n).into(),
                        "html" => html_of(d, n).into(),
                        "tag" => crysirror_html::style::tag_of(node).to_uppercase().into(),
                        "parent" => node.parent.map_or(serde_json::Value::Null, |p| (p as u64).into()),
                        "children" => node.children.iter().filter(|c| !matches!(d.node(**c).kind, Kind::Text { .. })).map(|c| serde_json::Value::from(*c as u64)).collect::<Vec<_>>().into(),
                        "shown" => d.shown(n).into(),
                        "alive" => true.into(),
                        _ => serde_json::Value::Null,
                    }
                })
                .unwrap_or(serde_json::Value::Null);
                JsValue::from_json(&v, ctx)
            }),
        ),
        (
            "__dom_set",
            N::from_fn_ptr(|_, a, ctx| {
                let (Some(n), what, key, val) = (id(a, 0), s(a, 1, ctx)?, s(a, 2, ctx)?, s(a, 3, ctx)?) else { return Ok(JsValue::undefined()) };
                with_dom(|d| {
                    if !d.alive(n) {
                        return;
                    }
                    match what.as_str() {
                        "css" => d.set_css(n, &key, &val),
                        "attr" => match key.as_str() {
                            "src" => {
                                let v = val.trim_start_matches("./").to_string();
                                match &mut d.node_mut(n).kind {
                                    Kind::Img(s) => *s = v,
                                    _ => {
                                        d.node_mut(n).attrs.insert(key, val);
                                    }
                                }
                            }
                            "class" => {
                                d.node_mut(n).classes.clear();
                                d.add_class(n, &val);
                            }
                            "style" => {
                                for (p, v) in crysirror_html::css::declarations(&val) {
                                    d.set_css(n, &p, &v);
                                }
                            }
                            "value" if crysirror_html::style::tag_of(d.node(n)) == "input" => d.set_value(n, &val),
                            _ => {
                                d.node_mut(n).attrs.insert(key, val);
                            }
                        },
                        "removeAttr" => {
                            d.node_mut(n).attrs.remove(&key);
                        }
                        "addClass" => d.add_class(n, &key),
                        "removeClass" => {
                            if key.is_empty() {
                                d.node_mut(n).classes.clear();
                            } else {
                                d.remove_class(n, &key);
                            }
                        }
                        "text" => {
                            d.clear_children(n);
                            let len = val.chars().count();
                            let t = d.create(Kind::Text { text: val, shown: len });
                            d.append(n, t);
                        }
                        "html" => {
                            d.clear_children(n);
                            let extras = crysirror_html::parse::append(d, n, &val);
                            for sc in extras.scripts {
                                push(Request::Script(sc));
                            }
                        }
                        "show" => {
                            // `.show()` on an element its style sheet hides
                            // sets its default display explicitly.
                            d.style(n).display = true;
                            if matches!(d.node(n).style.display_kind, None | Some(crate::dom::Display::None)) {
                                let def = crysirror_html::style::default_display(d.node(n));
                                d.style(n).display_kind = Some(def);
                            }
                        }
                        "hide" => d.style(n).display = false,
                        "listen" => {
                            let node = d.node_mut(n);
                            node.attrs.insert(format!("js-{key}"), "1".into());
                            if node.action.is_none() && (key == "click" || key == "mousedown" || key == "mouseup") {
                                node.action = Some(Action::System("js".into()));
                            }
                            if key == "mouseenter" && node.action.is_none() {
                                node.action = Some(Action::System("js".into()));
                            }
                        }
                        "unlisten" => {
                            let node = d.node_mut(n);
                            node.attrs.remove(&format!("js-{key}"));
                            if node.action == Some(Action::System("js".into())) && !node.attrs.keys().any(|k| k.starts_with("js-")) {
                                node.action = None;
                            }
                        }
                        _ => {}
                    }
                });
                Ok(JsValue::undefined())
            }),
        ),
        (
            "__dom_insert",
            N::from_fn_ptr(|_, a, ctx| {
                let (Some(target), Some(child), how) = (id(a, 0), id(a, 1), s(a, 2, ctx)?) else { return Ok(JsValue::undefined()) };
                with_dom(|d| {
                    if !d.alive(target) || !d.alive(child) || target == child {
                        return;
                    }
                    match how.as_str() {
                        "prepend" => d.prepend(target, child),
                        "after" | "before" => {
                            let Some(p) = d.node(target).parent else { return };
                            d.detach(child);
                            let pos = d.node(p).children.iter().position(|c| *c == target).unwrap_or(0) + usize::from(how == "after");
                            d.node_mut(child).parent = Some(p);
                            d.node_mut(p).children.insert(pos, child);
                        }
                        _ => d.append(target, child),
                    }
                });
                Ok(JsValue::undefined())
            }),
        ),
        (
            "__dom_remove",
            N::from_fn_ptr(|_, a, ctx| {
                let (Some(n), how) = (id(a, 0), s(a, 1, ctx)?) else { return Ok(JsValue::undefined()) };
                with_dom(|d| {
                    if !d.alive(n) {
                        return;
                    }
                    match how.as_str() {
                        "empty" => d.clear_children(n),
                        "detach" => d.detach(n),
                        _ => d.remove(n),
                    }
                });
                Ok(JsValue::undefined())
            }),
        ),
        (
            "__dom_clone",
            N::from_fn_ptr(|_, a, _| {
                let Some(n) = id(a, 0) else { return Ok(JsValue::undefined()) };
                Ok(with_dom(|d| if d.alive(n) { JsValue::from(d.clone_tree(n) as f64) } else { JsValue::undefined() }).unwrap_or_default())
            }),
        ),
        (
            "__dom_create",
            N::from_fn_ptr(|_, a, ctx| {
                let tag = s(a, 0, ctx)?.to_ascii_lowercase();
                Ok(with_dom(|d| {
                    let kind = match tag.as_str() {
                        "img" => Kind::Img(String::new()),
                        "span" | "b" | "i" | "a" | "p" => Kind::Span,
                        "br" => Kind::Br,
                        _ => Kind::Div,
                    };
                    let n = d.create(kind);
                    d.node_mut(n).attrs.insert("tag".into(), tag);
                    JsValue::from(n as f64)
                })
                .unwrap_or_default())
            }),
        ),
        (
            "__read_text",
            N::from_fn_ptr(|_, a, ctx| {
                let path = s(a, 0, ctx)?;
                let rel = crate::files::normalize(path.trim_start_matches("./"));
                let t = FILES.with(|f| f.borrow().as_ref().and_then(|f| f.read_text(&rel).ok()));
                Ok(t.map_or(JsValue::null(), |t| JsValue::from(boa_engine::JsString::from(t.as_str()))))
            }),
        ),
        (
            "__tyrano_request",
            N::from_fn_ptr(|_, a, ctx| {
                let kind = s(a, 0, ctx)?;
                let data = arg(a, 1).to_json(ctx).ok().flatten().unwrap_or(serde_json::Value::Null);
                push(Request::Page(kind, data));
                Ok(JsValue::undefined())
            }),
        ),
        (
            "__template",
            N::from_fn_ptr(|_, a, ctx| {
                let t = s(a, 0, ctx)?;
                let data = arg(a, 1).to_json(ctx).ok().flatten().unwrap_or(serde_json::Value::Null);
                match crysirror_html::template::render(&t, &data) {
                    Ok(h) => Ok(JsValue::from(boa_engine::JsString::from(h.as_str()))),
                    Err(e) => Err(boa_engine::JsNativeError::error().with_message(format!("{e}")).into()),
                }
            }),
        ),
    ];
    for (name, f) in natives {
        let func = boa_engine::object::FunctionObjectBuilder::new(ctx.realm(), f.clone()).name(boa_engine::JsString::from(*name)).build();
        ctx.register_global_property(boa_engine::JsString::from(*name), func, boa_engine::property::Attribute::all()).map_err(|e| anyhow::anyhow!("{e}"))?;
    }
    ctx.eval(boa_engine::Source::from_bytes(JQUERY)).map_err(|e| anyhow::anyhow!("jQuery prelude: {e}"))?;
    let _ = js_string!("");
    Ok(())
}

const JQUERY: &str = r##"
(function (global) {
    function JQ(ids) {
        this.length = 0;
        for (var i = 0; i < ids.length; i++) { this[i] = el(ids[i]); this.length++; }
    }
    var cache = {};
    function el(id) {
        var e = cache[id];
        if (!e) {
            e = { __id: id, nodeType: 1 };
            e.getAttribute = function (k) { return __dom_get(id, "attr", k); };
            e.setAttribute = function (k, v) { __dom_set(id, "attr", k, v); };
            Object.defineProperty(e, "offsetHeight", { get: function () { return parseFloat(__dom_get(id, "css", "height")) || 0; } });
            Object.defineProperty(e, "offsetWidth", { get: function () { return parseFloat(__dom_get(id, "css", "width")) || 0; } });
            Object.defineProperty(e, "offsetTop", { get: function () { return parseFloat(__dom_get(id, "css", "top")) || 0; } });
            Object.defineProperty(e, "offsetLeft", { get: function () { return parseFloat(__dom_get(id, "css", "left")) || 0; } });
            Object.defineProperty(e, "innerHTML", { get: function () { return __dom_get(id, "html"); }, set: function (v) { __dom_set(id, "html", "", String(v)); } });
            Object.defineProperty(e, "textContent", { get: function () { return __dom_get(id, "text"); }, set: function (v) { __dom_set(id, "text", "", String(v)); } });
            Object.defineProperty(e, "tagName", { get: function () { return __dom_get(id, "tag"); } });
            e.style = new Proxy({}, { set: function (t, k, v) { __dom_set(id, "css", k.replace(/[A-Z]/g, function (m) { return "-" + m.toLowerCase(); }), String(v)); return true; }, get: function (t, k) { return __dom_get(id, "css", String(k).replace(/[A-Z]/g, function (m) { return "-" + m.toLowerCase(); })); } });
            cache[id] = e;
        }
        return e;
    }
    function idsOf(x) {
        if (x == null) return [];
        if (x instanceof JQ) { var r = []; for (var i = 0; i < x.length; i++) r.push(x[i].__id); return r; }
        if (x.__id !== undefined) return [x.__id];
        if (typeof x === "string") return x.trim().charAt(0) === "<" ? __dom_parse(x) : __dom_select(x, []);
        if (x.length !== undefined) { var r2 = []; for (var j = 0; j < x.length; j++) r2 = r2.concat(idsOf(x[j])); return r2; }
        return [];
    }
    var ready = [];
    function $(sel, ctx) {
        if (typeof sel === "function") { sel.call(global, $); return; }
        if (sel instanceof JQ) return sel;
        if (sel === global || sel === global.document) { var w = new JQ([]); w.__window = true; return w; }
        if (sel == null) return new JQ([]);
        if (typeof sel === "string") {
            var t = sel.trim();
            if (t.charAt(0) === "<") return new JQ(__dom_parse(t));
            var roots = ctx ? idsOf(ctx) : [];
            if (ctx && roots.length === 0) return new JQ([]);
            if (t.indexOf("#tyrano_base") === 0) t = t.replace("#tyrano_base", ".tyrano_base");
            return new JQ(__dom_select(t, roots));
        }
        return new JQ(idsOf(sel));
    }
    var handlers = {};
    var fn = JQ.prototype;
    fn.each = function (f) { for (var i = 0; i < this.length; i++) { if (f.call(this[i], i, this[i]) === false) break; } return this; };
    fn.get = function (i) { if (i === undefined) { var a = []; for (var k = 0; k < this.length; k++) a.push(this[k]); return a; } return this[i < 0 ? this.length + i : i]; };
    fn.eq = function (i) { var e = this.get(i); return new JQ(e ? [e.__id] : []); };
    fn.first = function () { return this.eq(0); };
    fn.last = function () { return this.eq(-1); };
    fn.find = function (sel) { return new JQ(this.length ? __dom_select(sel, idsOf(this)) : []); };
    fn.children = function (sel) { var r = []; this.each(function () { r = r.concat(__dom_get(this.__id, "children") || []); }); var j = new JQ(r); return sel ? j.filter(sel) : j; };
    fn.parent = function () { var r = []; this.each(function () { var p = __dom_get(this.__id, "parent"); if (p != null && r.indexOf(p) < 0) r.push(p); }); return new JQ(r); };
    fn.closest = function (sel) { var all = __dom_select(sel, []); var r = []; this.each(function () { var c = this.__id; while (c != null) { if (all.indexOf(c) >= 0) { r.push(c); break; } c = __dom_get(c, "parent"); } }); return new JQ(r); };
    fn.filter = function (sel) { if (typeof sel === "function") { var r = []; this.each(function (i) { if (sel.call(this, i, this)) r.push(this.__id); }); return new JQ(r); } var all = __dom_select(sel, []); var r2 = []; this.each(function () { if (all.indexOf(this.__id) >= 0) r2.push(this.__id); }); return new JQ(r2); };
    fn.not = function (sel) { var all = __dom_select(sel, []); var r = []; this.each(function () { if (all.indexOf(this.__id) < 0) r.push(this.__id); }); return new JQ(r); };
    fn.is = function (sel) { if (sel === ":visible") return this.length > 0 && __dom_get(this[0].__id, "shown"); if (sel === ":hidden") return !(this.length > 0 && __dom_get(this[0].__id, "shown")); return this.filter(sel).length > 0; };
    fn.isDisplayed = function () { return this.is(":visible"); };
    fn.index = function () { if (!this.length) return -1; var p = __dom_get(this[0].__id, "parent"); return p == null ? 0 : (__dom_get(p, "children") || []).indexOf(this[0].__id); };
    function setCss(id, k, v) { if (typeof v === "number" && ["opacity", "z-index", "zIndex", "font-weight", "line-height"].indexOf(k) < 0) v = v + "px"; __dom_set(id, "css", k.replace(/[A-Z]/g, function (m) { return "-" + m.toLowerCase(); }), v == null ? "" : String(v)); }
    fn.css = function (k, v) {
        if (typeof k === "object") { var self = this; Object.keys(k).forEach(function (kk) { self.each(function () { setCss(this.__id, kk, k[kk]); }); }); return this; }
        if (v === undefined) return this.length ? __dom_get(this[0].__id, "css", k) : undefined;
        return this.each(function () { setCss(this.__id, k, v); });
    };
    fn.setStyle = function (k, v) { return this.css(k, v); };
    fn.setStyleMap = function (m) { return this.css(m); };
    fn.attr = function (k, v) {
        if (typeof k === "object") { var s = this; Object.keys(k).forEach(function (kk) { s.attr(kk, k[kk]); }); return this; }
        if (v === undefined) { if (!this.length) return undefined; var r = __dom_get(this[0].__id, "attr", k); return r == null ? undefined : r; }
        return this.each(function () { __dom_set(this.__id, "attr", k, String(v)); });
    };
    fn.prop = fn.attr;
    fn.removeAttr = function (k) { return this.each(function () { __dom_set(this.__id, "removeAttr", k, ""); }); };
    fn.data = function (k, v) { if (v === undefined) { var r = this.attr("data-" + k); if (r === undefined) return undefined; try { return JSON.parse(r); } catch (e) { return r; } } return this.attr("data-" + k, typeof v === "string" ? v : JSON.stringify(v)); };
    fn.val = function (v) { if (v === undefined) return this.attr("value") || ""; return this.attr("value", v); };
    fn.addClass = function (c) { return this.each(function () { __dom_set(this.__id, "addClass", String(c), ""); }); };
    fn.removeClass = function (c) { return this.each(function () { __dom_set(this.__id, "removeClass", c == null ? "" : String(c), ""); }); };
    fn.hasClass = function (c) { return this.length > 0 && __dom_get(this[0].__id, "hasClass", c); };
    fn.toggleClass = function (c, on) { return this.each(function () { var h = __dom_get(this.__id, "hasClass", c); if (on === undefined ? h : !on) __dom_set(this.__id, "removeClass", c, ""); else __dom_set(this.__id, "addClass", c, ""); }); };
    fn.show = function (d, cb) { if (d) return this.fadeIn(d, cb); this.each(function () { __dom_set(this.__id, "show", "", ""); }); return this; };
    fn.hide = function (d, cb) { if (d) return this.fadeOut(d, cb); this.each(function () { __dom_set(this.__id, "hide", "", ""); }); return this; };
    fn.toggle = function () { return this.each(function () { var j = $(this); if (j.is(":visible")) j.hide(); else j.show(); }); };
    function opts(d, e, cb) { if (typeof d === "object" && d !== null) return { duration: d.duration === undefined ? 400 : d.duration, easing: d.easing || "swing", complete: d.complete }; if (typeof d === "function") return { duration: 400, easing: "swing", complete: d }; if (typeof e === "function") return { duration: d === undefined ? 400 : d, easing: "swing", complete: e }; return { duration: d === undefined ? 400 : (d === "slow" ? 600 : d === "fast" ? 200 : d), easing: e || "swing", complete: cb }; }
    var cbs = {}, cbId = 0;
    function cb(f, thisArg) { if (!f) return 0; cbId++; cbs[cbId] = { f: f, t: thisArg }; return cbId; }
    global.__tyrano_cb = function (id, args) { var c = cbs[id]; if (!c) return; if (!c.keep) delete cbs[id]; c.f.apply(c.t || global, args || []); };
    fn.animate = function (props, d, e, c) {
        var o = opts(d, e, c);
        return this.each(function () { var p = {}; Object.keys(props).forEach(function (k) { var v = props[k]; p[k.replace(/[A-Z]/g, function (m) { return "-" + m.toLowerCase(); })] = String(v); }); __tyrano_request("animate", { id: this.__id, props: p, ms: Number(o.duration) || 0, easing: o.easing, cb: cb(o.complete, this) }); });
    };
    fn.fadeIn = function (d, e, c) { var o = opts(d, e, c); return this.each(function () { var j = $(this); var op = __dom_get(this.__id, "shown") ? j.css("opacity") : 0; j.css("opacity", op).show(); j.animate({ opacity: 1 }, o.duration, o.easing, o.complete); }); };
    fn.fadeOut = function (d, e, c) { var o = opts(d, e, c); return this.each(function () { var self = this; __tyrano_request("animate", { id: this.__id, props: { opacity: "0" }, ms: Number(o.duration) || 0, easing: o.easing, hide: true, cb: cb(o.complete, self) }); }); };
    fn.fadeTo = function (d, op, e, c) { var o = opts(d, e, c); return this.each(function () { $(this).show().animate({ opacity: op }, o.duration, o.easing, o.complete); }); };
    fn.slideDown = fn.fadeIn; fn.slideUp = fn.fadeOut;
    fn.stop = function (clear, jump) { return this.each(function () { __tyrano_request("stop", { id: this.__id, jump: !!jump }); }); };
    fn.delay = function () { return this; };
    fn.queue = function (f) { if (typeof f === "function") { var s = this; f.call(this[0], function () {}); } return this; };
    fn.dequeue = function () { return this; };
    function insert(target, content, how) {
        target.each(function (i) { var t = this.__id; var kids = idsOf(content); if (i > 0) kids = kids.map(function (k) { return __dom_clone(k); }); if (how === "prepend" || how === "after") kids = kids.slice().reverse(); kids.forEach(function (k) { __dom_insert(t, k, how); }); });
        return target;
    }
    fn.append = function (c) { for (var i = 0; i < arguments.length; i++) insert(this, arguments[i], "append"); return this; };
    fn.prepend = function (c) { return insert(this, c, "prepend"); };
    fn.after = function (c) { return insert(this, c, "after"); };
    fn.before = function (c) { return insert(this, c, "before"); };
    fn.appendTo = function (t) { insert($(t), this, "append"); return this; };
    fn.prependTo = function (t) { insert($(t), this, "prepend"); return this; };
    fn.insertAfter = function (t) { insert($(t), this, "after"); return this; };
    fn.insertBefore = function (t) { insert($(t), this, "before"); return this; };
    fn.remove = function () { return this.each(function () { fire(this.__id, "remove", {}, false); __dom_remove(this.__id, "remove"); }); };
    fn.detach = function () { return this.each(function () { __dom_remove(this.__id, "detach"); }); };
    fn.empty = function () { return this.each(function () { __dom_remove(this.__id, "empty"); }); };
    fn.clone = function () { var r = []; this.each(function () { r.push(__dom_clone(this.__id)); }); return new JQ(r); };
    fn.html = function (v) { if (v === undefined) return this.length ? __dom_get(this[0].__id, "html") : undefined; if (v instanceof JQ) { this.empty(); return this.append(v); } return this.each(function () { __dom_set(this.__id, "html", "", String(v)); }); };
    fn.text = function (v) { if (v === undefined) { var t = ""; this.each(function () { t += __dom_get(this.__id, "text"); }); return t; } return this.each(function () { __dom_set(this.__id, "text", "", String(v)); }); };
    fn.updatePText = function (v) { return this.html(v); };
    function dim(k) { return function (v) { if (v === undefined) return this.length ? (parseFloat(__dom_get(this[0].__id, "css", k)) || 0) : null; return this.css(k, v); }; }
    fn.width = dim("width"); fn.height = dim("height");
    fn.innerWidth = fn.width; fn.innerHeight = fn.height; fn.outerWidth = fn.width; fn.outerHeight = fn.height;
    fn.offset = function () { return { left: parseFloat(this.css("left")) || 0, top: parseFloat(this.css("top")) || 0 }; };
    fn.position = fn.offset;
    fn.scrollTop = function (v) { if (v === undefined) return parseFloat(this.attr("data-scroll-top")) || 0; return this.attr("data-scroll-top", v); };
    fn.focus = function () { return this; }; fn.blur = function () { return this; }; fn.focusable = function () { return this; };
    fn.on = function (ev, a, b) {
        var f = typeof a === "function" ? a : b; if (!f) return this;
        var names = String(ev).split(/\s+/);
        return this.each(function () { var id = this.__id; names.forEach(function (n) { var base = n.split(".")[0]; if (!base) return; (handlers[id] = handlers[id] || []).push({ ev: base, ns: n.split(".")[1] || "", f: f }); __dom_set(id, "listen", base, ""); }); });
    };
    fn.bind = fn.on;
    fn.one = function (ev, f) { var self = this; var g = function (e) { self.off(ev, g); return f.call(this, e); }; return this.on(ev, g); };
    fn.off = function (ev, f) {
        var names = ev ? String(ev).split(/\s+/) : [null];
        return this.each(function () { var id = this.__id; var hs = handlers[id] || []; names.forEach(function (n) { var base = n ? n.split(".")[0] : null; var ns = n ? n.split(".")[1] || "" : ""; hs = hs.filter(function (h) { return !((base === null || base === "" || h.ev === base) && (!ns || h.ns === ns) && (!f || h.f === f)); }); }); handlers[id] = hs; ["click", "mouseenter", "mouseleave", "mousedown"].forEach(function (b) { if (!hs.some(function (h) { return h.ev === b; })) __dom_set(id, "unlisten", b, ""); }); });
    };
    fn.unbind = fn.off;
    ["click", "mousedown", "mouseup", "mouseenter", "mouseleave", "mouseover", "mouseout", "change", "keydown", "touchstart"].forEach(function (n) { fn[n] = function (f) { if (f) return this.on(n === "mouseover" ? "mouseenter" : n === "mouseout" ? "mouseleave" : n, f); return this.trigger(n); }; });
    fn.hover = function (a, b) { return this.on("mouseenter", a).on("mouseleave", b || a); };
    fn.trigger = function (ev) { var n = String(ev).split(".")[0]; return this.each(function () { fire(this.__id, n, {}, true); }); };
    function fire(id, ev, extra, bubble) {
        var stopped = false;
        var e = { type: ev, target: el(id), currentTarget: null, stopPropagation: function () { stopped = true; }, preventDefault: function () {}, stopImmediatePropagation: function () { stopped = true; }, originalEvent: { isTrusted: true }, pageX: extra.x || 0, pageY: extra.y || 0 };
        var cur = id;
        while (cur != null && !stopped) {
            var hs = (handlers[cur] || []).filter(function (h) { return h.ev === ev; });
            e.currentTarget = el(cur);
            for (var i = 0; i < hs.length; i++) { if (hs[i].f.call(el(cur), e) === false) { stopped = true; } }
            if (!bubble || ev === "mouseenter" || ev === "mouseleave") break;
            cur = __dom_get(cur, "parent");
        }
        return stopped;
    }
    global.__dom_fire = function (id, ev, x, y) { return fire(id, ev, { x: x, y: y }, true); };
    global.__dom_has = function (id, ev) { var c = id; while (c != null) { if ((handlers[c] || []).some(function (h) { return h.ev === ev; })) return true; c = __dom_get(c, "parent"); } return false; };
    $.fn = fn;
    $.extend = function () {
        var deep = false, i = 0, target = arguments[0];
        if (typeof target === "boolean") { deep = target; i = 1; target = arguments[1]; }
        target = target || {};
        if (arguments.length === i + 1) return target;
        for (var a = i + 1; a < arguments.length; a++) { var src = arguments[a]; if (src == null) continue; for (var k in src) { var v = src[k]; if (deep && v && typeof v === "object" && !(v instanceof JQ)) { var base = target[k] && typeof target[k] === "object" ? target[k] : (Array.isArray(v) ? [] : {}); target[k] = $.extend(true, base, v); } else if (v !== undefined) target[k] = v; } }
        return target;
    };
    $.each = function (o, f) { if (Array.isArray(o)) { for (var i = 0; i < o.length; i++) if (f.call(o[i], i, o[i]) === false) break; } else { for (var k in o) if (f.call(o[k], k, o[k]) === false) break; } return o; };
    $.map = function (a, f) { var r = []; $.each(a, function (i, v) { var x = f(v, i); if (x != null) r = r.concat(x); }); return r; };
    $.grep = function (a, f) { return a.filter(function (v, i) { return f(v, i); }); };
    $.inArray = function (v, a) { return a ? a.indexOf(v) : -1; };
    $.isArray = Array.isArray;
    $.isFunction = function (f) { return typeof f === "function"; };
    $.isNumeric = function (v) { return !isNaN(parseFloat(v)) && isFinite(v); };
    $.isEmptyObject = function (o) { for (var k in o) return false; return true; };
    $.isPlainObject = function (o) { return o !== null && typeof o === "object" && !Array.isArray(o); };
    $.trim = function (s) { return s == null ? "" : String(s).trim(); };
    $.noop = function () {};
    $.now = function () { return Date.now(); };
    $.cloneObject = function (o) { return o === undefined ? undefined : JSON.parse(JSON.stringify(o)); };
    $.replaceAll = function (s, a, b) { return String(s).split(a).join(b); };
    $.convertColor = function (c) { c = String(c); return c.indexOf("0x") === 0 ? "#" + c.substring(2) : c; };
    $.convertOpacity = function (v) { return parseInt(v) / 255; };
    $.convertBold = function (b) { return b === "true" ? "bold" : ""; };
    $.convertItalic = function (b) { return b === "true" ? "italic" : ""; };
    $.isHTTP = function (s) { return /^(https?:)?\/\//.test(String(s)) || String(s).indexOf("data:") === 0; };
    $.parseStorage = function (s, folder) { return $.isHTTP(s) ? s : "./data/" + folder + "/" + s; };
    $.getExt = function (s) { var p = String(s).split("."); return p.length > 1 ? p.pop() : ""; };
    // `tyrano/lang.js` strings (4.x on); older engines carry literals.
    $.lang = function (key, rm, target) {
        if (typeof rm === "string") target = rm;
        var L = global.tyrano_lang, s = L && L[target || "word"] && L[target || "word"][key];
        if (!s) return L ? "NOT_DEFINED" : key;
        if (rm && typeof rm === "object") Object.keys(rm).forEach(function (k) { s = s.replace(new RegExp("\\{\\s*" + k + "\\s*\\}", "g"), rm[k]); });
        return s;
    };
    $.novel = function (key) { var L = global.tyrano_lang; return L && L.novel && L.novel[key] ? L.novel[key] : "NOT_DEFINED"; };
    $.userenv = function () { return "pc"; };
    $.isElectron = function () { return false; };
    $.isNeedClickAudio = function () { return false; };
    $.getBrowser = function () { return "chrome"; };
    $.getOS = function () { return "win"; };
    $.setName = function (j, name) { if (!name) return; String(name).split(",").forEach(function (n) { if (n.trim()) j.addClass(n.trim()); }); };
    $.setTimeout = function (f, ms) { return global.setTimeout(f, ms); };
    $.formatDate = function (date, format) {
        var p2 = function (n) { return ("0" + n).slice(-2); };
        var map = { yyyy: date.getFullYear() + "", yy: String(date.getFullYear()).slice(-2), MM: p2(date.getMonth() + 1), M: date.getMonth() + 1, dd: p2(date.getDate()), d: date.getDate(), hh: p2(date.getHours()), h: date.getHours(), mm: p2(date.getMinutes()), m: date.getMinutes(), ss: p2(date.getSeconds()), s: date.getSeconds() };
        return String(format).replace(/yyyy|yy|MM|M|dd|d|hh|h|mm|m|ss|s/g, function (t) { return map[t]; });
    };
    $.getNowDate = function (f) { return $.formatDate(new Date(), f || "yyyy/M/d"); };
    $.getNowTime = function (f) { return $.formatDate(new Date(), f || "hh:mm:ss"); };
    $.templates = function (t) { return { render: function (d) { return __template(t, d || {}); } }; };
    $.loadText = function (path, cb) { var t = __read_text(path); if (t == null) throw new Error("$.loadText: " + path + " not found"); if (cb) cb(t); return t; };
    $.getJSON = function (path, cb) { var t = $.loadText(path); var j = JSON.parse(t); if (cb) cb(j); return j; };
    $.ajax = function (o) { var t = __read_text(o.url); if (t == null) { if (o.error) o.error(); return; } if (o.success) o.success(o.dataType === "json" ? JSON.parse(t) : t); };
    $.getStorage = function (k) { return global.localStorage.getItem(k); };
    $.setStorage = function (k, v) { global.localStorage.setItem(k, JSON.stringify(v)); };
    $.removeStorage = function (k) { global.localStorage.removeItem(k); };
    $.alert = function (m, f) { __tyrano_request("modal", { type: "alert", text: String(m), ok: cb(f), ng: 0 }); };
    $.confirm = function (m, ok, ng) { __tyrano_request("modal", { type: "confirm", text: String(m), ok: cb(ok), ng: cb(ng) }); };
    $.prompt = function (m, f) { __tyrano_request("modal", { type: "prompt", text: String(m), ok: cb(f), ng: 0 }); };
    global.$ = global.jQuery = $;
    global.object = function (o) { function F() {} F.prototype = o; return new F(); };
    var timers = {}, timerId = 0;
    global.setTimeout = function (f, ms) { if (typeof f !== "function") return 0; timerId++; timers[timerId] = cb(f); __tyrano_request("timer", { id: timerId, cb: timers[timerId], ms: Number(ms) || 0, repeat: false }); return timerId; };
    global.setInterval = function (f, ms) { if (typeof f !== "function") return 0; timerId++; var c = cb(f); cbs[c].keep = true; timers[timerId] = c; __tyrano_request("timer", { id: timerId, cb: c, ms: Math.max(1, Number(ms) || 0), repeat: true }); return timerId; };
    global.clearTimeout = global.clearInterval = function (id) { if (timers[id]) { delete cbs[timers[id]]; delete timers[id]; __tyrano_request("cleartimer", { id: id }); } };
    global.requestAnimationFrame = function (f) { return global.setTimeout(function () { f(Date.now()); }, 16); };
    var store = {};
    global.localStorage = {
        getItem: function (k) { return Object.prototype.hasOwnProperty.call(store, k) ? store[k] : null; },
        setItem: function (k, v) { store[k] = String(v); __tyrano_request("storage", store); },
        removeItem: function (k) { delete store[k]; __tyrano_request("storage", store); },
        clear: function () { store = {}; __tyrano_request("storage", store); },
    };
    global.__tyrano_set_storage = function (s) { store = s || {}; };
    global.document.getElementById = function (i) { var r = __dom_select("#" + i, []); return r.length ? el(r[0]) : null; };
    global.document.querySelector = function (s) { var r = __dom_select(s, []); return r.length ? el(r[0]) : null; };
    global.document.querySelectorAll = function (s) { return __dom_select(s, []).map(el); };
    global.document.createElement = function (t) { return el(__dom_create(t)); };
    global.document.addEventListener = function () {};
    global.addEventListener = function () {};
    global.screen = { width: 1920, height: 1080 };
})(this);

// The engine's prototype namespace: plugins add tags to it.
// `TYRANO.kag` is an instance of `tyrano.plugin.kag` upstream: the tag
// namespace and the engine members are reachable through both.
TYRANO.kag.tag = {};
var tyrano = { plugin: { kag: TYRANO.kag }, base: {} };
TYRANO.kag.ftag.master_tag = {};
// The engine's tags: each `start` asks the VM to run the native tag. A
// script replacing `start` (or adding a tag) takes the tag over.
var __builtin_start = function (pm) { __tyrano_tag(pm._tag, pm); };
function __tyrano_register_builtins(defs) {
    Object.keys(defs).forEach(function (n) {
        var t = { pm: defs[n].pm, vital: defs[n].vital, start: __builtin_start };
        tyrano.plugin.kag.tag[n] = t;
        var m = object(t);
        m.kag = TYRANO.kag;
        TYRANO.kag.ftag.master_tag[n] = m;
    });
}
TYRANO.kag.pushStack = function (n, v) { (TYRANO.kag.stat.stack[n] = TYRANO.kag.stat.stack[n] || []).push(v); };
TYRANO.kag.popStack = function (n) { return (TYRANO.kag.stat.stack[n] || []).pop(); };
TYRANO.kag.setStack = function (n, v) { var s = TYRANO.kag.stat.stack[n] || []; s[s.length - 1] = v; };
TYRANO.kag.layer.getLayer = function (name, page) { if (name === "fix") return $(".tyrano_base"); return $("." + name + "_" + (page || "fore")); };
TYRANO.kag.layer.getMenuLayer = function () { return $(".layer_menu"); };
TYRANO.kag.layer.getFreeLayer = function () { return $(".layer_free"); };
TYRANO.kag.getMessageInnerLayer = function () { return TYRANO.kag.layer.getLayer(TYRANO.kag.stat.current_layer || "message0", TYRANO.kag.stat.current_page || "fore").find(".message_inner"); };
TYRANO.kag.getMessageOuterLayer = function () { return TYRANO.kag.layer.getLayer(TYRANO.kag.stat.current_layer || "message0", TYRANO.kag.stat.current_page || "fore").find(".message_outer"); };
TYRANO.kag.getTag = function (n) { return tyrano.plugin.kag.tag[n]; };
TYRANO.kag.playSound = function (s) { TYRANO.kag.ftag.startTag("playse", { storage: s, stop: "true" }); };
TYRANO.kag.weaklyStop = function () { __tyrano_request("stop_flag", { weak: true, on: true }); };
TYRANO.kag.cancelWeakStop = function () { __tyrano_request("stop_flag", { weak: true, on: false }); };
TYRANO.kag.stronglyStop = function () { __tyrano_request("stop_flag", { weak: false, on: true }); };
TYRANO.kag.cancelStrongStop = function () { __tyrano_request("stop_flag", { weak: false, on: false }); };
TYRANO.kag.trigger = function () {};
TYRANO.kag.on = function () {};
TYRANO.kag.off = function () {};

/// Run a JavaScript-defined tag (`tyrano.plugin.kag.tag[name]`).
function __tyrano_tag_def(name) {
    var m = TYRANO.kag.ftag.master_tag;
    if (Object.prototype.hasOwnProperty.call(m, name)) return m[name];
    var t = tyrano.plugin.kag.tag;
    return Object.prototype.hasOwnProperty.call(t, name) ? t[name] : undefined;
}
function __tyrano_run_tag(name, pm) {
    var def = __tyrano_tag_def(name);
    var t = object(def);
    t.kag = TYRANO.kag;
    var full = $.extend(true, $.cloneObject(def.pm || {}), pm);
    var vital = def.vital || [];
    for (var i = 0; i < vital.length; i++) {
        if (full[vital[i]] === undefined || full[vital[i]] === "") throw new Error("[" + name + "] requires " + vital[i]);
    }
    full._tag = name;
    t.start(full);
}
function __tyrano_has_tag(name) { var d = __tyrano_tag_def(name); return !!d && typeof d.start === "function" && d.start !== __builtin_start; }
function __tyrano_script_tags() {
    var names = Object.keys(TYRANO.kag.ftag.master_tag).concat(Object.keys(tyrano.plugin.kag.tag));
    return names.filter(function (n, i) { return names.indexOf(n) === i && __tyrano_has_tag(n); });
}
"##;

#[cfg(test)]
mod tests {
    use crate::js::Js;

    #[test]
    fn jquery_builds_and_selects() {
        let mut js = Js::new().unwrap();
        let mut dom = crate::dom::Dom::new();
        let a = dom.create(crate::dom::Kind::Div);
        dom.add_class(a, "x");
        dom.append(dom.root, a);
        super::lend(dom, std::sync::Arc::new(crate::files::Files::empty()));
        js.eval_script("tf.n = $('.x').length; $('.x').addClass('y').css({left: 10}); tf.l = $('.y').css('left'); tf.c = $('<div class=\"z\"><span>a</span></div>').appendTo('.x').find('span').text();").unwrap();
        assert_eq!(js.emb_string("tf.n + ':' + tf.l + ':' + tf.c"), "1:10px:a");
        js.eval_global("tyrano.plugin.kag.stat.stack['switch'] = []; tyrano.plugin.kag.tag.t = { pm: {a: '1'}, start: function (pm) { TYRANO.kag.variable.tf.got = pm.a + pm.b; this.kag.ftag.nextOrder(); } };", "t.js").unwrap();
        assert_eq!(js.js_tags(), ["t"]);
        js.run_tag("t", &[("b".into(), "2".into())]).unwrap();
        assert_eq!(js.emb_string("tf.got"), "12");
        let _ = super::reclaim();
    }
}

#[cfg(test)]
mod corpus_tests {
    #[test]
    fn corpus_plugins_load() {
        let base = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../local/corpus/tyrano/hama3ura-dev_ruru_avg/data/others/plugin");
        for f in ["switch/switch.js", "progressbar/progressbar.js"] {
            let Ok(src) = std::fs::read_to_string(base.join(f)) else { return };
            let mut js = crate::js::Js::new().unwrap();
            js.register_builtins(&serde_json::json!({"clearstack": {"pm": {"stack": ""}, "vital": []}})).unwrap();
            super::lend(crate::dom::Dom::new(), std::sync::Arc::new(crate::files::Files::empty()));
            let r = js.eval_global(&src, f);
            let _ = super::reclaim();
            assert!(r.is_ok(), "{f}: {r:?}");
        }
    }
}
