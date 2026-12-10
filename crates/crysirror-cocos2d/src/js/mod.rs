// SPDX-License-Identifier: MPL-2.0
//! cocos2d-js (JSB) scripting on Boa, and cocos2d-html5 games run the same
//! way (see README.md).
//!
//! The native layer is the one JSB registers (`register_all_cocos2dx`,
//! `register_cocos2dx_js_core`, `jsb_register_system`): one constructor per
//! class of the selected profile, with the profile's methods on its
//! prototype and statics on the constructor; the engine's own framework
//! scripts (`script/jsb_boot.js`, `script/jsb.js`, …, from the release's
//! runtime) then run unchanged, followed by the game's `main.js`.
//!
//! Object model (`ScriptingCore`, `jsb_ref_init`): a native constructor or
//! a prototype `ctor` creates the native object and binds it to `this`,
//! then calls `this._ctor(...)` when the scripts define one; `init*` methods
//! of a bound object replace its native state with that of the matching
//! `create*`. Native objects reaching scripts get a wrapper of their
//! class's prototype; one wrapper per object while it lives.
//!
//! Callbacks: JS functions become handlers of the shared method layer
//! (`crate::lua`'s binding, whose Lua state serves only as the value arena
//! here). Listener objects take `onTouchBegan`-style properties; `schedule`
//! calls its function with the node as `this`; `scheduleUpdate` calls the
//! script's `update(dt)`. A lifecycle method (`onEnter`, …) overridden in
//! script replaces the native one, which runs when the script calls
//! `_super` (`ScriptingCore::handleNodeEvent`).
//!
//! The runtime state (`World`) moves into a thread-local slot for every
//! script call and back afterwards; a call made while a native method is
//! running swaps a placeholder world in, so nested natives see the real one.
use crate::lua::{self, Binding, Foreign, Hosted, methods};
use crate::profile::Profile;
use crate::rt::{Arg, ObjId, Runtime, Script};
use anyhow::{Context as _, Result, anyhow, bail};
use boa_engine::JsVariant;
use boa_engine::object::builtins::JsArray;
use boa_engine::object::FunctionObjectBuilder;
use boa_engine::property::{Attribute, PropertyDescriptor, PropertyKey};
use boa_engine::{Context, JsError, JsNativeError, JsObject, JsResult, JsString, JsValue, NativeFunction, Source, js_string};
use crysirror_lua::{Lua, Value};
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};

/// The state natives work on.
pub struct World {
    pub rt: Runtime,
    pub b: Binding,
    pub lua: Lua,
}

impl World {
    fn spare(rt: &Runtime) -> World {
        let mut lua = Lua::with_dialect(crysirror_lua::Dialect::LuaJit);
        let b = Binding::spare(&mut lua);
        World { rt: rt.spare(), b, lua }
    }
}

thread_local! {
    static WORLD: RefCell<Option<World>> = const { RefCell::new(None) };
    static SPARES: RefCell<Vec<World>> = const { RefCell::new(Vec::new()) };
    static JS: RefCell<JsState> = RefCell::new(JsState::default());
}

/// Runs `f` with the world in the thread-local slot: `rt`, `b` and `lua`
/// are swapped with a placeholder for the duration.
fn lend<R>(rt: &mut Runtime, b: &mut Binding, lua: &mut Lua, f: impl FnOnce() -> R) -> R {
    let mut w = SPARES.with(|s| s.borrow_mut().pop()).unwrap_or_else(|| World::spare(rt));
    std::mem::swap(rt, &mut w.rt);
    std::mem::swap(b, &mut w.b);
    std::mem::swap(lua, &mut w.lua);
    WORLD.with(|slot| *slot.borrow_mut() = Some(w));
    let r = f();
    let mut w = WORLD.with(|slot| slot.borrow_mut().take()).expect("cocos2d world returned by script call");
    std::mem::swap(rt, &mut w.rt);
    std::mem::swap(b, &mut w.b);
    std::mem::swap(lua, &mut w.lua);
    SPARES.with(|s| s.borrow_mut().push(w));
    r
}

/// Takes the world for a native call and puts it back afterwards.
fn with_world<R>(f: impl FnOnce(&mut World) -> R) -> Result<R> {
    let mut w = WORLD.with(|slot| slot.borrow_mut().take()).context("cocos2d native called outside a script call")?;
    let r = f(&mut w);
    WORLD.with(|slot| *slot.borrow_mut() = Some(w));
    Ok(r)
}

#[derive(Clone, Debug)]
enum Native {
    /// A class constructor (`new cc.Sprite(...)`).
    Construct(&'static str),
    /// `C.prototype.ctor`: binds a new native object to `this`.
    Ctor(&'static str),
    Method(&'static str, &'static str),
    Static(&'static str, &'static str),
    /// A listener callback property setter (`onTouchBegan = fn`).
    ListenerSet(&'static str, i64),
    ListenerGet(&'static str),
    Global(&'static str),
}

enum Handler {
    /// A function called with `this` (and extra arguments after the
    /// runtime's).
    Fn { f: JsObject, this: JsValue, extra: Vec<JsValue> },
    /// The script method `name` of an object (`update` for
    /// `scheduleUpdate`).
    Method { this: JsObject, name: &'static str },
}

#[derive(Default)]
struct JsState {
    natives: Vec<Native>,
    handlers: Vec<Option<Handler>>,
    wrappers: HashMap<ObjId, JsObject>,
    /// Prototype and constructor of each class (canonical name).
    protos: HashMap<&'static str, JsObject>,
    ctors: HashMap<&'static str, JsObject>,
    /// The native function each (class, method) is registered as, for
    /// `isFunctionOverridedInJS`.
    native_fns: HashMap<(&'static str, &'static str), JsObject>,
    /// Profile parents (canonical).
    parents: HashMap<&'static str, Vec<&'static str>>,
    /// statics per class, for `init*` → `create*`.
    statics: HashMap<&'static str, Vec<&'static str>>,
    /// Scheduled script functions: (target, function) → handler.
    scheduled: Vec<(ObjId, JsObject, u64)>,
    errors: u32,
}

fn err(msg: impl std::fmt::Display) -> JsError {
    JsNativeError::typ().with_message(msg.to_string()).into()
}

fn js_err(e: anyhow::Error) -> JsError {
    JsNativeError::error().with_message(format!("{e:#}")).into()
}

const ID_KEY: &str = "__ccId";

/// The native object bound to a script object (0: none).
fn id_of(o: &JsObject, ctx: &mut Context) -> ObjId {
    o.get(js_string!(ID_KEY), ctx).ok().and_then(|v| v.as_number()).map_or(0, |n| n as ObjId)
}

fn bind(o: &JsObject, id: ObjId, ctx: &mut Context) -> JsResult<()> {
    o.define_property_or_throw(js_string!(ID_KEY), PropertyDescriptor::builder().value(id).writable(true).enumerable(false).configurable(true), ctx)?;
    JS.with(|s| s.borrow_mut().wrappers.insert(id, o.clone()));
    Ok(())
}

fn class_proto(class: &str) -> Option<JsObject> {
    JS.with(|s| {
        let s = s.borrow();
        let mut c = Some(class);
        while let Some(x) = c {
            if let Some(p) = s.protos.get(x) {
                return Some(p.clone());
            }
            c = s.parents.get(x).and_then(|p| p.first().copied()).or_else(|| lua::runtime_parent(x));
        }
        s.protos.get("Node").cloned()
    })
}

/// The script object of a native object (a new wrapper when it has none).
fn wrap(id: ObjId, class: &str, ctx: &mut Context) -> JsResult<JsValue> {
    if id == 0 {
        return Ok(JsValue::null());
    }
    if let Some(o) = JS.with(|s| s.borrow().wrappers.get(&id).cloned()) {
        return Ok(o.into());
    }
    let o = JsObject::with_object_proto(ctx.intrinsics());
    if let Some(p) = class_proto(class) {
        o.set_prototype(Some(p));
    }
    bind(&o, id, ctx)?;
    Ok(o.into())
}

fn new_handler(h: Handler) -> u32 {
    JS.with(|s| {
        let mut s = s.borrow_mut();
        if let Some(i) = s.handlers.iter().position(Option::is_none) {
            s.handlers[i] = Some(h);
            i as u32
        } else {
            s.handlers.push(Some(h));
            s.handlers.len() as u32 - 1
        }
    })
}

/// Script value → method-layer value.
fn to_lua(w: &mut World, v: &JsValue, depth: u32, ctx: &mut Context) -> JsResult<Value> {
    Ok(match v.variant() {
        JsVariant::Undefined | JsVariant::Null => Value::Nil,
        JsVariant::Boolean(b) => Value::Bool(b),
        JsVariant::Integer32(i) => Value::Int(i64::from(i)),
        JsVariant::Float64(f) => {
            if f.fract() == 0. && f.abs() < 9.0e15 { Value::Int(f as i64) } else { Value::Num(f) }
        }
        JsVariant::String(s) => Value::str(&s.to_std_string_escaped()),
        JsVariant::Object(o) => {
            let o = &o;
            if o.is_callable() {
                let n = new_handler(Handler::Fn { f: o.clone(), this: JsValue::undefined(), extra: Vec::new() });
                return Ok(w.b.foreign_function(&mut w.lua, n));
            }
            let id = id_of(o, ctx);
            if id != 0 {
                return Ok(Value::UserData(id));
            }
            if depth > 4 {
                return Ok(Value::Nil);
            }
            let t = w.lua.new_table();
            if let Ok(arr) = JsArray::from_object(o.clone()) {
                let len = arr.length(ctx)?;
                for i in 0..len.min(1 << 16) {
                    let item = arr.get(i, ctx)?;
                    let item = to_lua(w, &item, depth + 1, ctx)?;
                    w.lua.table_mut(t).map_err(js_err)?.set(&Value::Int(i as i64 + 1), item).map_err(js_err)?;
                }
            } else {
                for key in o.own_property_keys(ctx)? {
                    let PropertyKey::String(k) = &key else { continue };
                    let item = o.get(key.clone(), ctx)?;
                    if item.as_object().is_some_and(|x| x.is_callable()) {
                        continue;
                    }
                    let item = to_lua(w, &item, depth + 1, ctx)?;
                    w.lua.set_field(t, &k.to_std_string_escaped(), item).map_err(js_err)?;
                }
            }
            Value::Table(t)
        }
        _ => Value::Nil,
    })
}

/// Method-layer value → script value.
fn from_lua(w: &mut World, v: &Value, depth: u32, ctx: &mut Context) -> JsResult<JsValue> {
    Ok(match v {
        Value::Nil => JsValue::null(),
        Value::Bool(b) => JsValue::from(*b),
        Value::Int(i) => JsValue::from(*i as f64),
        Value::Num(f) => JsValue::from(*f),
        Value::Str(s) => JsValue::from(JsString::from(String::from_utf8_lossy(s).as_ref())),
        Value::UserData(id) => {
            let class = w.rt.class_of(*id);
            wrap(*id, class, ctx)?
        }
        Value::Table(t) if depth < 6 => {
            let table = w.lua.table(*t).map_err(js_err)?;
            let n = table.len();
            let entries: Vec<(Value, Value)> = table.values().map(|(k, v)| (k, v.clone())).collect();
            if n > 0 && entries.len() as i64 == n {
                let arr = JsArray::new(ctx);
                for i in 1..=n {
                    let item = w.lua.table(*t).map_err(js_err)?.get_int(i);
                    let item = from_lua(w, &item, depth + 1, ctx)?;
                    arr.push(item, ctx)?;
                }
                arr.into()
            } else {
                let o = JsObject::with_object_proto(ctx.intrinsics());
                for (k, item) in entries {
                    let Some(k) = k.as_bytes().map(|b| String::from_utf8_lossy(b).into_owned()) else { continue };
                    let item = from_lua(w, &item, depth + 1, ctx)?;
                    o.set(JsString::from(k.as_str()), item, false, ctx)?;
                }
                o.into()
            }
        }
        _ => JsValue::undefined(),
    })
}

fn arg_to_js(w: &mut World, a: Arg, ctx: &mut Context) -> JsResult<JsValue> {
    Ok(match a {
        Arg::Nil => JsValue::null(),
        Arg::Bool(b) => b.into(),
        Arg::Int(i) => JsValue::from(i as f64),
        Arg::Num(f) => f.into(),
        Arg::Str(s) => JsValue::from(JsString::from(s.as_str())),
        Arg::Obj(id) => {
            let class = w.rt.class_of(id);
            wrap(id, class, ctx)?
        }
        Arg::Point(p) => {
            let o = JsObject::with_object_proto(ctx.intrinsics());
            o.set(js_string!("x"), f64::from(p.x), false, ctx)?;
            o.set(js_string!("y"), f64::from(p.y), false, ctx)?;
            o.into()
        }
        Arg::List(items) => {
            let arr = JsArray::new(ctx);
            for i in items {
                let v = arg_to_js(w, i, ctx)?;
                arr.push(v, ctx)?;
            }
            arr.into()
        }
        Arg::Map(fields) => {
            let o = JsObject::with_object_proto(ctx.intrinsics());
            for (k, v) in fields {
                let v = arg_to_js(w, v, ctx)?;
                o.set(JsString::from(k.as_str()), v, false, ctx)?;
            }
            o.into()
        }
    })
}

fn js_to_arg(v: &JsValue, ctx: &mut Context) -> Arg {
    match v.variant() {
        JsVariant::Undefined | JsVariant::Null => Arg::Nil,
        JsVariant::Boolean(b) => Arg::Bool(b),
        JsVariant::Integer32(i) => Arg::Int(i64::from(i)),
        JsVariant::Float64(f) => Arg::Num(f),
        JsVariant::String(s) => Arg::Str(s.to_std_string_escaped()),
        JsVariant::Object(o) => match id_of(&o, ctx) {
            0 => Arg::Bool(true),
            id => Arg::Obj(id),
        },
        _ => Arg::Bool(true),
    }
}

/// The JS side of runtime callbacks (`Foreign`), for one script call.
struct JsCx<'a> {
    ctx: &'a mut Context,
}

/// Reports a script exception like `ScriptingCore::reportError`.
fn report(rt: &mut Runtime, e: &JsError, ctx: &mut Context) {
    let text = match e.try_native(ctx) {
        Ok(n) => n.to_string(),
        Err(_) => e.to_string(),
    };
    JS.with(|s| s.borrow_mut().errors += 1);
    rt.note(format!("JS ERROR: {text}"));
}

impl JsCx<'_> {
    fn invoke(&mut self, rt: &mut Runtime, b: &mut Binding, lua: &mut Lua, f: &JsObject, this: &JsValue, args: Vec<Arg>, extra: &[JsValue]) -> Result<Vec<Arg>> {
        let ctx = &mut *self.ctx;
        let result = lend(rt, b, lua, || -> Result<JsResult<JsValue>> {
            let mut vals = Vec::with_capacity(args.len() + extra.len());
            let conv = with_world(|w| -> JsResult<Vec<JsValue>> {
                let mut out = Vec::new();
                for a in args {
                    out.push(arg_to_js(w, a, ctx)?);
                }
                Ok(out)
            })?;
            match conv {
                Ok(v) => vals.extend(v),
                Err(e) => return Ok(Err(e)),
            }
            vals.extend(extra.iter().cloned());
            Ok(f.call(this, &vals, ctx))
        })?;
        match result {
            Ok(v) => Ok(vec![js_to_arg(&v, self.ctx)]),
            Err(e) => {
                report(rt, &e, self.ctx);
                Ok(Vec::new())
            }
        }
    }
}

impl Foreign for JsCx<'_> {
    fn call(&mut self, rt: &mut Runtime, b: &mut Binding, lua: &mut Lua, handler: u64, args: Vec<Arg>) -> Result<Vec<Arg>> {
        let Some(n) = b.foreign_handler(lua, handler) else { return Ok(Vec::new()) };
        let target = JS.with(|s| match s.borrow().handlers.get(n as usize) {
            Some(Some(Handler::Fn { f, this, extra })) => Some((f.clone(), this.clone(), extra.clone())),
            Some(Some(Handler::Method { this, name })) => Some((this.clone(), JsValue::from(js_string!(*name)), Vec::new())),
            _ => None,
        });
        let Some((f, this, extra)) = target else { return Ok(Vec::new()) };
        // A method handler resolves `name` on its object at call time.
        if let Some(name) = this.as_string().map(|s| s.to_std_string_escaped()) {
            let obj = f;
            let m = obj.get(JsString::from(name.as_str()), self.ctx).ok().and_then(|v| v.as_object());
            let Some(m) = m.filter(JsObject::is_callable) else { return Ok(Vec::new()) };
            return self.invoke(rt, b, lua, &m, &obj.into(), args, &extra);
        }
        self.invoke(rt, b, lua, &f, &this, args, &extra)
    }

    fn node_event(&mut self, _rt: &mut Runtime, _b: &mut Binding, _lua: &mut Lua, _node: ObjId, _event: &str) -> Result<()> {
        Ok(())
    }

    fn call_method(&mut self, rt: &mut Runtime, b: &mut Binding, lua: &mut Lua, object: ObjId, method: &str, args: Vec<Arg>) -> Result<Vec<Arg>> {
        let Some(o) = JS.with(|s| s.borrow().wrappers.get(&object).cloned()) else { return Ok(Vec::new()) };
        let m = o.get(JsString::from(method), self.ctx).ok().and_then(|v| v.as_object()).filter(JsObject::is_callable);
        match m {
            Some(m) => self.invoke(rt, b, lua, &m, &o.into(), args, &[]),
            None => Ok(Vec::new()),
        }
    }

    fn lifecycle(&mut self, rt: &mut Runtime, b: &mut Binding, lua: &mut Lua, node: ObjId, method: &str) -> Result<bool> {
        let Some(o) = JS.with(|s| s.borrow().wrappers.get(&node).cloned()) else { return Ok(false) };
        let Some(m) = o.get(JsString::from(method), self.ctx).ok().and_then(|v| v.as_object()).filter(JsObject::is_callable) else { return Ok(false) };
        let native = JS.with(|s| s.borrow().native_fns.iter().any(|((_, n), f)| *n == method && JsObject::equals(f, &m)));
        if native {
            return Ok(false);
        }
        self.invoke(rt, b, lua, &m, &o.into(), Vec::new(), &[])?;
        Ok(true)
    }

    fn released(&mut self, object: ObjId) {
        if let Some(o) = JS.with(|s| s.borrow_mut().wrappers.remove(&object)) {
            let _ = o.set(js_string!(ID_KEY), 0, false, self.ctx);
        }
        JS.with(|s| s.borrow_mut().scheduled.retain(|(t, ..)| *t != object));
    }
}

/// The runtime's script for one tick: `Foreign` over the world it is
/// handed, through `lua::ScriptOf`.
pub struct TopScript<'a> {
    pub ctx: &'a mut Context,
    pub b: &'a mut Binding,
    pub lua: &'a mut Lua,
}

impl Script for TopScript<'_> {
    fn call(&mut self, rt: &mut Runtime, handler: u64, args: Vec<Arg>) -> Result<Vec<Arg>> {
        JsCx { ctx: self.ctx }.call(rt, self.b, self.lua, handler, args)
    }
    fn node_event(&mut self, _rt: &mut Runtime, _node: ObjId, _event: &str) -> Result<()> {
        Ok(())
    }
    fn release_handler(&mut self, handler: u64) {
        if let Some(n) = self.b.foreign_handler(self.lua, handler) {
            JS.with(|s| {
                if let Some(slot) = s.borrow_mut().handlers.get_mut(n as usize) {
                    *slot = None;
                }
            });
        }
        self.b.drop_handler(self.lua, handler);
    }
    fn released(&mut self, object: ObjId) {
        JsCx { ctx: self.ctx }.released(object);
    }
    fn call_method(&mut self, rt: &mut Runtime, object: ObjId, method: &str, args: Vec<Arg>) -> Result<Vec<Arg>> {
        JsCx { ctx: self.ctx }.call_method(rt, self.b, self.lua, object, method, args)
    }
    fn lifecycle(&mut self, rt: &mut Runtime, node: ObjId, method: &str) -> Result<bool> {
        JsCx { ctx: self.ctx }.lifecycle(rt, self.b, self.lua, node, method)
    }
}

// ---- natives -----------------------------------------------------------------

fn native_fn(ctx: &mut Context, native: Native, name: &str, constructor: bool) -> JsObject {
    let id = JS.with(|s| {
        let mut s = s.borrow_mut();
        s.natives.push(native);
        s.natives.len() - 1
    });
    let f = NativeFunction::from_copy_closure_with_captures(dispatch, JsValue::from(id as f64));
    FunctionObjectBuilder::new(ctx.realm(), f).name(JsString::from(name)).length(0).constructor(constructor).build().into()
}

fn dispatch(this: &JsValue, args: &[JsValue], id: &JsValue, ctx: &mut Context) -> JsResult<JsValue> {
    let n = id.as_number().unwrap_or(-1.) as usize;
    let native = JS.with(|s| s.borrow().natives.get(n).cloned()).ok_or_else(|| err("unknown cocos2d native"))?;
    match native {
        Native::Construct(class) => {
            let target = this.as_object().ok_or_else(|| err("constructor without new.target"))?;
            let proto = target.get(js_string!("prototype"), ctx)?.as_object();
            let o = JsObject::with_object_proto(ctx.intrinsics());
            o.set_prototype(proto);
            construct(&o, class, args, ctx)?;
            Ok(o.into())
        }
        Native::Ctor(class) => {
            let o = this.as_object().ok_or_else(|| err("ctor on a non-object"))?;
            construct(&o, class, args, ctx)?;
            Ok(JsValue::undefined())
        }
        Native::Method(class, name) => method(this, class, name, args, ctx),
        // `js_callFunc`: the callback keeps its target as `this`, as `new`.
        Native::Static("CallFunc", "create") => {
            let ctor = JS.with(|s| s.borrow().ctors.get("CallFunc").cloned()).ok_or_else(|| err("cc.CallFunc is not registered"))?;
            Ok(ctor.construct(args, None, ctx)?.into())
        }
        Native::Static(class, name) => call_native(class, name, None, args, true, ctx),
        Native::ListenerSet(key, code) => listener_set(this, key, code, args, ctx),
        Native::ListenerGet(key) => {
            let o = this.as_object().ok_or_else(|| err("listener property on a non-object"))?;
            o.get(JsString::from(format!("__{key}").as_str()), ctx)
        }
        Native::Global(name) => global(name, args, ctx),
    }
}

/// Native construction: a default native object bound to `o`, then the
/// scripts' `_ctor(...)` (or, without one, the class's `init*` with the
/// arguments through `create`).
fn construct(o: &JsObject, class: &'static str, args: &[JsValue], ctx: &mut Context) -> JsResult<()> {
    if id_of(o, ctx) == 0 {
        let made = call_lua(class, "create", None, &[], true, ctx);
        if let Ok(v) = made
            && let Some(id) = v.as_object().map(|x| id_of(&x, ctx)).filter(|i| *i != 0)
        {
            // `create` registered the fresh wrapper; rebind it to `o`.
            JS.with(|s| s.borrow_mut().wrappers.remove(&id));
            bind(o, id, ctx)?;
        } else {
            o.define_property_or_throw(js_string!("__ccClass"), PropertyDescriptor::builder().value(JsString::from(class)).writable(true).enumerable(false).configurable(true), ctx)?;
        }
    }
    let ctor = o.get(js_string!("_ctor"), ctx)?;
    if let Some(f) = ctor.as_object().filter(|f| f.is_callable()) {
        f.call(&o.clone().into(), args, ctx)?;
    } else if !args.is_empty() {
        // No `_ctor`: the arguments go to `create` as in the native
        // constructors of classes without one.
        init_as_create(o, class, "create", args, ctx)?;
    }
    Ok(())
}

/// `init*` on a bound object: the state of the matching `create*`.
fn init_as_create(o: &JsObject, class: &'static str, create: &'static str, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let fresh = match call_lua(class, create, None, args, true, ctx) {
        // The method layer may know the variant only as `create`.
        Err(_) if create != "create" => call_lua(class, "create", None, args, true, ctx)?,
        r => r?,
    };
    let Some(fid) = fresh.as_object().map(|x| id_of(&x, ctx)).filter(|i| *i != 0) else { return Ok(false.into()) };
    let this = id_of(o, ctx);
    JS.with(|s| s.borrow_mut().wrappers.remove(&fid));
    if this == 0 {
        bind(o, fid, ctx)?;
    } else {
        with_world(|w| w.rt.rebind_object(this, fid)).map_err(js_err)?.map_err(js_err)?;
    }
    Ok(true.into())
}

/// `initWithX` → the method layer's `createWithX` (its statics are not
/// limited to what a release's profile exposes), else `create`.
fn create_for_init(_class: &'static str, name: &str) -> &'static str {
    match name.strip_prefix("init").filter(|r| !r.is_empty()) {
        Some(r) => lua::intern(&format!("create{r}")),
        None => "create",
    }
}

fn method(this: &JsValue, class: &'static str, name: &'static str, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let o = this.as_object().ok_or_else(|| err(format!("{class}.{name} called on a non-object")))?;
    let id = id_of(&o, ctx);
    if let Some(v) = js_method(&o, id, class, name, args, ctx)? {
        return Ok(v);
    }
    if id == 0 {
        if name.starts_with("init") {
            let create = create_for_init(class, name);
            return init_as_create(&o, class, create, args, ctx);
        }
        return Err(err(format!("{class}.{name}: the native object is released or was never created")));
    }
    match call_native(class, name, Some(id), args, false, ctx) {
        Err(e) if name.starts_with("init") && e.to_string().contains("not implemented") => {
            let create = create_for_init(class, name);
            init_as_create(&o, class, create, args, ctx)
        }
        r => r,
    }
}

/// The method layer with converted arguments (`this` first for methods).
fn call_lua(class: &'static str, name: &'static str, this: Option<ObjId>, args: &[JsValue], is_static: bool, ctx: &mut Context) -> JsResult<JsValue> {
    call_native(class, name, this, args, is_static, ctx)
}

fn call_native(class: &'static str, name: &'static str, this: Option<ObjId>, args: &[JsValue], is_static: bool, ctx: &mut Context) -> JsResult<JsValue> {
    let r = with_world(|w| -> JsResult<JsValue> {
        let mut vals = Vec::with_capacity(args.len() + 1);
        if let Some(t) = this {
            vals.push(Value::UserData(t));
        }
        for a in args {
            vals.push(to_lua(w, a, 0, ctx)?);
        }
        let World { rt, b, lua } = w;
        let mut fx = JsCx { ctx: &mut *ctx };
        let mut h = Hosted { rt, b, ext: Some(&mut fx) };
        let r = methods::try_call(&mut h, lua, class, name, &vals, is_static);
        drop(h);
        match r {
            Ok(Some(out)) => match out.first() {
                Some(v) => from_lua(w, v, 0, ctx),
                None => Ok(JsValue::undefined()),
            },
            Ok(None) => Err(err(format!("cocos2d JSB binding {}.{} is not implemented", jsb_name(class), name))),
            Err(e) => Err(js_err(e)),
        }
    });
    r.map_err(js_err)?
}

fn jsb_name(class: &str) -> String {
    if class.contains('.') { class.replacen("ui.", "ccui.", 1).replacen("cs.", "ccs.", 1) } else { format!("cc.{class}") }
}

/// JSB manual natives with script-specific arguments (`jsb_cocos2dx_manual.cpp`).
fn js_method(o: &JsObject, id: ObjId, class: &'static str, name: &'static str, args: &[JsValue], ctx: &mut Context) -> JsResult<Option<JsValue>> {
    let arg = |i: usize| args.get(i).cloned().unwrap_or_default();
    let num = |i: usize, d: f64| args.get(i).and_then(JsValue::as_number).unwrap_or(d);
    let func = |i: usize| args.get(i).and_then(|v| v.as_object()).filter(JsObject::is_callable);
    Ok(Some(match name {
        "retain" | "release" if id == 0 => JsValue::undefined(),
        // `Node::update`: nothing beyond components for a plain node.
        "update" if id != 0 && class == "Node" => JsValue::undefined(),
        // `_super` into a lifecycle method: the native work, not the script.
        "onEnter" | "onExit" | "onEnterTransitionDidFinish" | "onExitTransitionDidStart" | "cleanup" if id != 0 => {
            let method: &'static str = name;
            with_world(|w| -> Result<()> {
                let n = w.rt.node_of(id)?;
                w.rt.script_super = Some((n, method));
                let World { rt, b, lua } = w;
                let mut fx = JsCx { ctx: &mut *ctx };
                let mut s = lua::ScriptOf { ext: Some(&mut fx), cx: lua::Cx { lua, b } };
                match method {
                    "onEnter" => rt.on_enter(&mut s, n),
                    "onExit" => rt.on_exit(&mut s, n),
                    "onEnterTransitionDidFinish" => rt.on_enter_transition_finish(&mut s, n),
                    "onExitTransitionDidStart" => rt.on_exit_transition_start(&mut s, n),
                    _ => rt.cleanup(&mut s, n),
                }?;
                rt.script_super = None;
                Ok(())
            })
            .map_err(js_err)?
            .map_err(js_err)?;
            JsValue::undefined()
        }
        // node.schedule(callback, interval, repeat, delay[, key]) with the
        // node as `this`; keyed by the function.
        "schedule" | "scheduleOnce" if id != 0 && func(0).is_some() => {
            let f = func(0).expect("checked");
            let (interval, repeat, delay) = if name == "scheduleOnce" { (0., 0, num(1, 0.)) } else { (num(1, 0.), args.get(2).and_then(JsValue::as_number).map_or(crate::scheduler::REPEAT_FOREVER, |r| r as u32), num(3, 0.)) };
            schedule_fn(id, f, o.clone().into(), interval as f32, repeat, delay as f32, ctx)?;
            JsValue::undefined()
        }
        "unschedule" if id != 0 && func(0).is_some() => {
            let f = func(0).expect("checked");
            unschedule_fn(id, Some(&f))?;
            JsValue::undefined()
        }
        "unscheduleAllCallbacks" | "unscheduleAllSelectors" if id != 0 => {
            unschedule_fn(id, None)?;
            with_world(|w| w.rt.scheduler.unschedule_all_for(u64::from(id))).map_err(js_err)?;
            JsValue::undefined()
        }
        "isScheduled" if id != 0 && func(0).is_some() => {
            let f = func(0).expect("checked");
            JS.with(|s| s.borrow().scheduled.iter().any(|(t, g, _)| *t == id && JsObject::equals(g, &f))).into()
        }
        // scheduleUpdate: the script's `update(dt)` every frame.
        "scheduleUpdate" | "scheduleUpdateWithPriority" if id != 0 => {
            let n = new_handler(Handler::Method { this: o.clone(), name: "update" });
            let prio = if name == "scheduleUpdateWithPriority" { num(0, 0.) } else { 0. };
            let f = with_world(|w| w.b.foreign_function(&mut w.lua, n)).map_err(js_err)?;
            with_lua_args(id, "scheduleUpdateWithPriorityLua", vec![f, Value::Int(prio as i64)], ctx)?;
            JsValue::undefined()
        }
        // `js_cocos2dx_ActionInterval_easing`: each `{tag, param}` wraps the
        // action in that ease; the script object rebinds to the result.
        "easing" if id != 0 => {
            let mut current = id;
            for v in args {
                let Some(e) = v.as_object() else { continue };
                let tag = e.get(js_string!("tag"), ctx)?.to_number(ctx)?;
                let param = e.get(js_string!("param"), ctx)?;
                let Some(class) = EASE_TAGS.get(tag as usize).copied() else { continue };
                let mut call = vec![JsValue::undefined()];
                if !param.is_undefined() && class != "EaseBezierAction" {
                    call.push(param);
                }
                let wrapped = wrap_action(current, class, call.get(1).map(|a| a.as_number().unwrap_or(0.)), ctx)?;
                if class == "EaseBezierAction" {
                    let mut ps = Vec::new();
                    for k in ["param1", "param2", "param3", "param4"] {
                        ps.push(Value::Num(e.get(JsString::from(k), ctx)?.as_number().unwrap_or(0.)));
                    }
                    with_lua_args(wrapped, "setBezierParamer", ps, ctx)?;
                }
                current = wrapped;
            }
            if current != id {
                JS.with(|s| s.borrow_mut().wrappers.remove(&current));
                with_world(|w| w.rt.rebind_object(id, current)).map_err(js_err)?.map_err(js_err)?;
            }
            o.clone().into()
        }
        // `ActionInterval.repeat/repeatForever/speed`: wrap and rebind.
        "repeatForever" | "repeat" | "speed" if id != 0 => {
            let (cls, extra) = match name {
                "repeatForever" => ("RepeatForever", None),
                "repeat" => ("Repeat", Some(num(0, 1.))),
                _ => ("Speed", Some(num(0, 1.))),
            };
            let wrapped = wrap_action(id, cls, extra, ctx)?;
            JS.with(|s| s.borrow_mut().wrappers.remove(&wrapped));
            with_world(|w| w.rt.rebind_object(id, wrapped)).map_err(js_err)?.map_err(js_err)?;
            o.clone().into()
        }
        "parse" | "parseFile" if class == "PlistParser" => {
            let text = args.first().map(|v| v.to_string(ctx)).transpose()?.map(|s| s.to_std_string_escaped()).unwrap_or_default();
            let bytes = if name == "parseFile" { with_world(|w| w.rt.files.read(&text)).map_err(js_err)?.map_err(js_err)? } else { text.into_bytes() };
            let p = crate::plist::parse(&bytes).map_err(js_err)?;
            plist_to_js(&p, ctx)?
        }
        // cc.CallFunc: fn.call(target, node, data).
        "initWithFunction" => {
            let Some(f) = func(0) else { return Ok(Some(false.into())) };
            let target = args.get(1).cloned().filter(|v| !v.is_undefined()).unwrap_or_default();
            let extra = if args.len() > 2 { vec![arg(2)] } else { Vec::new() };
            let n = new_handler(Handler::Fn { f, this: target, extra });
            let lf = with_world(|w| w.b.foreign_function(&mut w.lua, n)).map_err(js_err)?;
            let fresh = with_world(|w| -> Result<ObjId> {
                let World { rt, b, lua } = w;
                let mut fx = JsCx { ctx: &mut *ctx };
                let mut h = Hosted { rt, b, ext: Some(&mut fx) };
                let r = methods::call(&mut h, lua, "CallFunc", "create", vec![lf], true)?;
                match r.first() {
                    Some(&Value::UserData(i)) => Ok(i),
                    _ => bail!("CallFunc:create returned no action"),
                }
            })
            .map_err(js_err)?
            .map_err(js_err)?;
            JS.with(|s| s.borrow_mut().wrappers.remove(&fresh));
            if id == 0 {
                bind(o, fresh, ctx)?;
            } else {
                with_world(|w| w.rt.rebind_object(id, fresh)).map_err(js_err)?.map_err(js_err)?;
            }
            true.into()
        }
        _ => {
            let _ = class;
            return Ok(None);
        }
    }))
}

/// `class::create(action[, extra])` over action `id`.
fn wrap_action(id: ObjId, class: &'static str, extra: Option<f64>, ctx: &mut Context) -> JsResult<ObjId> {
    with_world(|w| -> Result<ObjId> {
        let mut vals = vec![Value::UserData(id)];
        vals.extend(extra.map(Value::Num));
        let World { rt, b, lua } = w;
        let mut fx = JsCx { ctx: &mut *ctx };
        let mut h = Hosted { rt, b, ext: Some(&mut fx) };
        match methods::call(&mut h, lua, class, "create", vals, true)?.first() {
            Some(&Value::UserData(n)) => Ok(n),
            _ => bail!("{class}:create returned no action"),
        }
    })
    .map_err(js_err)?
    .map_err(js_err)
}

fn with_lua_args(id: ObjId, name: &'static str, mut vals: Vec<Value>, ctx: &mut Context) -> JsResult<()> {
    vals.insert(0, Value::UserData(id));
    with_world(|w| -> Result<()> {
        let class = w.rt.class_of(id);
        let World { rt, b, lua } = w;
        let mut fx = JsCx { ctx: &mut *ctx };
        let mut h = Hosted { rt, b, ext: Some(&mut fx) };
        methods::call(&mut h, lua, class, name, vals, false)?;
        Ok(())
    })
    .map_err(js_err)?
    .map_err(js_err)
}

fn schedule_fn(target: ObjId, f: JsObject, this: JsValue, interval: f32, repeat: u32, delay: f32, ctx: &mut Context) -> JsResult<()> {
    let existing = JS.with(|s| s.borrow().scheduled.iter().find(|(t, g, _)| *t == target && JsObject::equals(g, &f)).map(|x| x.2));
    with_world(|w| -> Result<()> {
        let hid = match existing {
            Some(h) => h,
            None => {
                let n = new_handler(Handler::Fn { f: f.clone(), this, extra: Vec::new() });
                let lf = w.b.foreign_function(&mut w.lua, n);
                let h = w.b.new_handler(&mut w.lua, lf)?;
                JS.with(|s| s.borrow_mut().scheduled.push((target, f.clone(), h)));
                h
            }
        };
        let paused = match w.rt.node_of(target) {
            Ok(n) => !w.rt.graph.get(n)?.running,
            Err(_) => false,
        };
        w.rt.scheduler.schedule(u64::from(target), &format!("script:{hid}"), interval, repeat, delay, paused);
        Ok(())
    })
    .map_err(js_err)?
    .map_err(js_err)?;
    let _ = ctx;
    Ok(())
}

fn unschedule_fn(target: ObjId, f: Option<&JsObject>) -> JsResult<()> {
    let removed: Vec<u64> = JS.with(|s| {
        let mut s = s.borrow_mut();
        let (gone, keep): (Vec<_>, Vec<_>) = std::mem::take(&mut s.scheduled).into_iter().partition(|(t, g, _)| *t == target && f.is_none_or(|f| JsObject::equals(g, f)));
        s.scheduled = keep;
        gone.into_iter().map(|x| x.2).collect()
    });
    with_world(|w| {
        for h in removed {
            w.rt.scheduler.unschedule(u64::from(target), &format!("script:{h}"));
            w.b.drop_handler(&mut w.lua, h);
        }
    })
    .map_err(js_err)
}

/// `listener.onTouchBegan = fn`: the handler for that event code.
fn listener_set(this: &JsValue, key: &'static str, code: i64, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let o = this.as_object().ok_or_else(|| err("listener property on a non-object"))?;
    let v = args.first().cloned().unwrap_or_default();
    o.define_property_or_throw(JsString::from(format!("__{key}").as_str()), PropertyDescriptor::builder().value(v.clone()).writable(true).enumerable(false).configurable(true), ctx)?;
    let id = id_of(&o, ctx);
    let Some(f) = v.as_object().filter(JsObject::is_callable) else { return Ok(JsValue::undefined()) };
    if id == 0 {
        return Err(err("listener callback set on a released listener"));
    }
    let n = new_handler(Handler::Fn { f, this: o.into(), extra: Vec::new() });
    let lf = with_world(|w| w.b.foreign_function(&mut w.lua, n)).map_err(js_err)?;
    with_lua_args(id, "registerScriptHandler", vec![lf, Value::Int(code)], ctx)?;
    Ok(JsValue::undefined())
}

fn read_script(path: &str) -> Result<(String, Vec<u8>)> {
    with_world(|w| -> Result<(String, Vec<u8>)> {
        let p = path.trim_start_matches("./");
        let rel = w.rt.files.resolve(p).or_else(|| w.rt.files.resolve(&format!("{p}c"))).with_context(|| format!("script not found: {path}"))?;
        Ok((rel.clone(), w.rt.files.read_rel(&rel)?))
    })?
}

/// Evaluates a script file in the global scope (`ScriptingCore::runScript`).
pub fn run_file(path: &str, ctx: &mut Context) -> JsResult<JsValue> {
    let (rel, bytes) = read_script(path).map_err(js_err)?;
    let text = String::from_utf8_lossy(bytes.strip_prefix(&[0xef, 0xbb, 0xbf][..]).unwrap_or(&bytes)).into_owned();
    let p = std::path::PathBuf::from(&rel);
    ctx.eval(Source::from_bytes(text.as_bytes()).with_path(&p))
}

/// Globals of `ScriptingCore::start` and `jsb_register_system`.
fn global(name: &str, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let s = |i: usize, ctx: &mut Context| args.get(i).map(|v| v.to_string(ctx).map(|s| s.to_std_string_escaped())).transpose();
    Ok(match name {
        // `require`/`executeScript` are script shims over this (see
        // `PRELUDE`): Boa cannot re-enter `Script::evaluate` from a native.
        "__readScript" => {
            let path = s(0, ctx)?.unwrap_or_default();
            let (rel, bytes) = read_script(&path).map_err(js_err)?;
            let text = String::from_utf8_lossy(bytes.strip_prefix(&[0xef, 0xbb, 0xbf][..]).unwrap_or(&bytes)).into_owned();
            // A trailing source name for stack-less error reports.
            JsValue::from(JsString::from(format!("{text}\n//# sourceURL={rel}\n").as_str()))
        }
        "log" | "console.log" => {
            let mut parts = Vec::new();
            for i in 0..args.len() {
                parts.push(s(i, ctx)?.unwrap_or_default());
            }
            let text = parts.join(" ");
            with_world(|w| w.rt.note(text)).map_err(js_err)?;
            JsValue::undefined()
        }
        // cc.sys.platform: WINDOWS (0), os "Windows".
        "__getPlatform" => JsValue::from(with_world(|w| w.rt.platform).map_err(js_err)? as f64),
        "__getOS" => JsValue::from(js_string!("Windows")),
        "__getVersion" => {
            let tag = with_world(|w| w.b.tag.clone()).map_err(js_err)?;
            JsValue::from(JsString::from(tag.as_str()))
        }
        "__isObjectValid" => {
            let ok = match args.first().and_then(JsValue::as_object) {
                Some(o) => {
                    let id = id_of(&o, ctx);
                    id != 0 && with_world(|w| w.rt.alive(id)).map_err(js_err)?
                }
                None => false,
            };
            ok.into()
        }
        "localStorage.getItem" => {
            let k = s(0, ctx)?.unwrap_or_default();
            match with_world(|w| w.rt.local_storage.get(&k).cloned()).map_err(js_err)? {
                Some(v) => JsValue::from(JsString::from(v.as_str())),
                None => JsValue::null(),
            }
        }
        "localStorage.setItem" => {
            let (k, v) = (s(0, ctx)?.unwrap_or_default(), s(1, ctx)?.unwrap_or_default());
            with_world(|w| w.rt.local_storage_set(Some((&k, &v)), None)).map_err(js_err)?;
            JsValue::undefined()
        }
        "localStorage.removeItem" => {
            let k = s(0, ctx)?.unwrap_or_default();
            with_world(|w| w.rt.local_storage_set(None, Some(&k))).map_err(js_err)?;
            JsValue::undefined()
        }
        "localStorage.clear" => {
            with_world(|w| w.rt.local_storage_set(None, None)).map_err(js_err)?;
            JsValue::undefined()
        }
        n if n.starts_with("cc.p") => return point_fn(&n[3..], args, ctx),
        // Chipmunk's vector helpers (`cpVect` inline functions).
        n if n.starts_with("cp.v") || n == "cp.fclamp01" || n == "cp.fclamp" || n == "cp.flerp" || n == "cp.fmax" || n == "cp.fmin" => return cp_fn(&n[3..], args, ctx),
        "__cleanScript" | "garbageCollect" | "forceGC" | "addGCRootObject" | "removeGCRootObject" | "dumpRoot" => JsValue::undefined(),
        "__restartVM" => return Err(err("__restartVM: restarting the game is not supported")),
        n if n.starts_with("cp.") => return Err(err(format!("{n}: chipmunk physics is not implemented"))),
        other => return Err(err(format!("cocos2d JSB global {other} is not implemented"))),
    })
}

/// The `cc.p*` point functions (`js_cocos2dx_ccp*`).
fn point_fn(name: &str, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let p = |i: usize, ctx: &mut Context| -> JsResult<(f64, f64)> {
        let Some(o) = args.get(i).and_then(JsValue::as_object) else { return Err(err(format!("cc.{name}: argument {} is not a point", i + 1))) };
        let x = o.get(js_string!("x"), ctx)?.to_number(ctx)?;
        let y = o.get(js_string!("y"), ctx)?.to_number(ctx)?;
        Ok((x, y))
    };
    let n = |i: usize, ctx: &mut Context| args.get(i).map(|v| v.to_number(ctx)).transpose().map(|v| v.unwrap_or(0.));
    let out = |x: f64, y: f64, ctx: &mut Context| -> JsResult<JsValue> {
        let o = JsObject::with_object_proto(ctx.intrinsics());
        o.set(js_string!("x"), x, false, ctx)?;
        o.set(js_string!("y"), y, false, ctx)?;
        Ok(o.into())
    };
    let len = |(x, y): (f64, f64)| (x * x + y * y).sqrt();
    match name {
        "pAdd" | "pSub" | "pMidpoint" => {
            let ((ax, ay), (bx, by)) = (p(0, ctx)?, p(1, ctx)?);
            match name {
                "pAdd" => out(ax + bx, ay + by, ctx),
                "pSub" => out(ax - bx, ay - by, ctx),
                _ => out((ax + bx) / 2., (ay + by) / 2., ctx),
            }
        }
        "pMult" => {
            let (x, y) = p(0, ctx)?;
            let k = n(1, ctx)?;
            out(x * k, y * k, ctx)
        }
        "pNeg" => {
            let (x, y) = p(0, ctx)?;
            out(-x, -y, ctx)
        }
        "pPerp" => {
            let (x, y) = p(0, ctx)?;
            out(-y, x, ctx)
        }
        "pRPerp" => {
            let (x, y) = p(0, ctx)?;
            out(y, -x, ctx)
        }
        "pLength" => Ok(len(p(0, ctx)?).into()),
        "pLengthSQ" => {
            let (x, y) = p(0, ctx)?;
            Ok((x * x + y * y).into())
        }
        "pDistance" | "pDistanceSQ" => {
            let ((ax, ay), (bx, by)) = (p(0, ctx)?, p(1, ctx)?);
            let d2 = (ax - bx).powi(2) + (ay - by).powi(2);
            Ok(if name == "pDistance" { d2.sqrt() } else { d2 }.into())
        }
        "pDot" => {
            let ((ax, ay), (bx, by)) = (p(0, ctx)?, p(1, ctx)?);
            Ok((ax * bx + ay * by).into())
        }
        "pCross" => {
            let ((ax, ay), (bx, by)) = (p(0, ctx)?, p(1, ctx)?);
            Ok((ax * by - ay * bx).into())
        }
        "pNormalize" => {
            let v = p(0, ctx)?;
            let l = len(v);
            if l == 0. { out(0., 0., ctx) } else { out(v.0 / l, v.1 / l, ctx) }
        }
        "pProject" => {
            let ((ax, ay), (bx, by)) = (p(0, ctx)?, p(1, ctx)?);
            let k = (ax * bx + ay * by) / (bx * bx + by * by);
            out(bx * k, by * k, ctx)
        }
        "pRotate" => {
            let ((ax, ay), (bx, by)) = (p(0, ctx)?, p(1, ctx)?);
            out(ax * bx - ay * by, ax * by + ay * bx, ctx)
        }
        "pClamp" => {
            let ((x, y), (lx, ly), (hx, hy)) = (p(0, ctx)?, p(1, ctx)?, p(2, ctx)?);
            out(x.clamp(lx.min(hx), lx.max(hx)), y.clamp(ly.min(hy), ly.max(hy)), ctx)
        }
        other => Err(err(format!("cc.{other} is not implemented"))),
    }
}

/// The method-layer class of a JSB class: `cc.AudioEngine` is
/// CocosDenshion's `SimpleAudioEngine` (`jsb_cocos2dx_auto`
/// `js_register_cocos2dx_SimpleAudioEngine` names it "AudioEngine").
fn js_canonical(script: &str) -> &'static str {
    match script {
        "cc.AudioEngine" => "SimpleAudioEngine",
        s => lua::canonical(s),
    }
}

/// `cpvadd`, `cpvlength`, …: chipmunk's vector math.
fn cp_fn(name: &str, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let alias = match name {
        "vadd" => "pAdd",
        "vsub" => "pSub",
        "vmult" => "pMult",
        "vneg" => "pNeg",
        "vperp" => "pPerp",
        "vrperp" => "pRPerp",
        "vlength" => "pLength",
        "vlengthsq" => "pLengthSQ",
        "vdist" => "pDistance",
        "vdistsq" => "pDistanceSQ",
        "vdot" => "pDot",
        "vcross" => "pCross",
        "vnormalize" | "vnormalize_safe" => "pNormalize",
        "vproject" => "pProject",
        "vrotate" => "pRotate",
        _ => "",
    };
    if !alias.is_empty() {
        return point_fn(alias, args, ctx);
    }
    let n = |i: usize, ctx: &mut Context| args.get(i).map(|v| v.to_number(ctx)).transpose().map(|v| v.unwrap_or(0.));
    let p = |i: usize, ctx: &mut Context| -> JsResult<(f64, f64)> {
        let Some(o) = args.get(i).and_then(JsValue::as_object) else { return Err(err(format!("cp.{name}: argument {} is not a vector", i + 1))) };
        Ok((o.get(js_string!("x"), ctx)?.to_number(ctx)?, o.get(js_string!("y"), ctx)?.to_number(ctx)?))
    };
    let out = |x: f64, y: f64, ctx: &mut Context| -> JsResult<JsValue> {
        let o = JsObject::with_object_proto(ctx.intrinsics());
        o.set(js_string!("x"), x, false, ctx)?;
        o.set(js_string!("y"), y, false, ctx)?;
        Ok(o.into())
    };
    match name {
        "v" => out(n(0, ctx)?, n(1, ctx)?, ctx),
        "vforangle" => {
            let a = n(0, ctx)?;
            out(a.cos(), a.sin(), ctx)
        }
        "vtoangle" => {
            let (x, y) = p(0, ctx)?;
            Ok(y.atan2(x).into())
        }
        "vunrotate" => {
            let ((ax, ay), (bx, by)) = (p(0, ctx)?, p(1, ctx)?);
            out(ax * bx + ay * by, ay * bx - ax * by, ctx)
        }
        "vlerp" => {
            let ((ax, ay), (bx, by), t) = (p(0, ctx)?, p(1, ctx)?, n(2, ctx)?);
            out(ax * (1. - t) + bx * t, ay * (1. - t) + by * t, ctx)
        }
        "veql" => {
            let (a, b) = (p(0, ctx)?, p(1, ctx)?);
            Ok((a == b).into())
        }
        "vnear" => {
            let ((ax, ay), (bx, by), d) = (p(0, ctx)?, p(1, ctx)?, n(2, ctx)?);
            Ok(((ax - bx).powi(2) + (ay - by).powi(2) < d * d).into())
        }
        "vclamp" => {
            let ((x, y), l) = (p(0, ctx)?, n(1, ctx)?);
            let len = (x * x + y * y).sqrt();
            if len > l && len > 0. { out(x / len * l, y / len * l, ctx) } else { out(x, y, ctx) }
        }
        "fclamp01" => Ok(n(0, ctx)?.clamp(0., 1.).into()),
        "fclamp" => {
            let (f, lo, hi) = (n(0, ctx)?, n(1, ctx)?, n(2, ctx)?);
            Ok(f.max(lo).min(hi).into())
        }
        "flerp" => {
            let (a, b, t) = (n(0, ctx)?, n(1, ctx)?, n(2, ctx)?);
            Ok((a * (1. - t) + b * t).into())
        }
        "fmax" => Ok(n(0, ctx)?.max(n(1, ctx)?).into()),
        "fmin" => Ok(n(0, ctx)?.min(n(1, ctx)?).into()),
        other => Err(err(format!("cp.{other}: chipmunk physics is not implemented"))),
    }
}

/// Listener callback properties and their `cc.Handler`-style event codes
/// in the method layer (`crate::rt::events::handler`).
fn listener_props(class: &str) -> &'static [(&'static str, i64)] {
    use crate::rt::events::handler::*;
    match class {
        "EventListenerTouchOneByOne" => &[("onTouchBegan", TOUCH_BEGAN), ("onTouchMoved", TOUCH_MOVED), ("onTouchEnded", TOUCH_ENDED), ("onTouchCancelled", TOUCH_CANCELLED)],
        "EventListenerTouchAllAtOnce" => &[("onTouchesBegan", TOUCHES_BEGAN), ("onTouchesMoved", TOUCHES_MOVED), ("onTouchesEnded", TOUCHES_ENDED), ("onTouchesCancelled", TOUCHES_CANCELLED)],
        "EventListenerKeyboard" => &[("onKeyPressed", KEYBOARD_PRESSED), ("onKeyReleased", KEYBOARD_RELEASED)],
        "EventListenerMouse" => &[("_onMouseDown", MOUSE_DOWN), ("onMouseUp", MOUSE_UP), ("_onMouseMove", MOUSE_MOVE), ("onMouseScroll", MOUSE_SCROLL)],
        "EventListenerPhysicsContact" => &[("onContactBegin", PHYSICS_CONTACT_BEGIN), ("onContactPreSolve", PHYSICS_CONTACT_PRESOLVE), ("onContactPostSolve", PHYSICS_CONTACT_POSTSOLVE), ("onContactSeparate", PHYSICS_CONTACT_SEPERATE)],
        _ => &[],
    }
}

/// `require` and `executeScript` (`ScriptingCore`): the file runs in the
/// global scope, as an indirect `eval` does.
/// An exception leaving a required file is reported once with its file
/// (`ScriptingCore::reportError`), then propagates.
const PRELUDE: &str = "var require = function (path) { try { (0, eval)(__readScript(path)); } catch (e) { \
if (e !== null && typeof e === 'object' && !e.__ccReported) { try { Object.defineProperty(e, '__ccReported', { value: true }); } catch (x) {} log('JS ERROR: ' + path + ': ' + e); } \
throw e; } }; var executeScript = require;";

/// `ACTION_TAG` of `cocos2d_specifics.cpp` (the `tag` of `cc.easeIn(...)`
/// objects) → ease class.
const EASE_TAGS: &[&str] = &[
    "EaseIn", "EaseOut", "EaseInOut", "EaseExponentialIn", "EaseExponentialOut", "EaseExponentialInOut", "EaseSineIn", "EaseSineOut", "EaseSineInOut",
    "EaseElasticIn", "EaseElasticOut", "EaseElasticInOut", "EaseBounceIn", "EaseBounceOut", "EaseBounceInOut", "EaseBackIn", "EaseBackOut", "EaseBackInOut",
    "EaseBezierAction", "EaseQuadraticActionIn", "EaseQuadraticActionOut", "EaseQuadraticActionInOut", "EaseQuarticActionIn", "EaseQuarticActionOut",
    "EaseQuarticActionInOut", "EaseQuinticActionIn", "EaseQuinticActionOut", "EaseQuinticActionInOut", "EaseCircleActionIn", "EaseCircleActionOut",
    "EaseCircleActionInOut", "EaseCubicActionIn", "EaseCubicActionOut", "EaseCubicActionInOut",
];

/// Manual JSB classes and members: (class, statics, methods).
/// `cc.PhysicsDebugNode` and `cc.PhysicsSprite` (3.0–3.6) come from the chipmunk binding
/// (`js_bindings_chipmunk_manual.cpp`), which `cp` physics does not have
/// yet: its members fail visibly.
const MANUAL_CLASSES: &[(&str, &str, &[&str], &[&str])] = &[
    ("cc.PlistParser", "", &["getInstance"], &["parse", "parseFile"]),
    ("cc.PhysicsDebugNode", "cc.DrawNode", &["_create"], &["_setSpace", "getSpace", "init"]),
    // `JSB_GLNode_createClass` (jsb_opengl_manual.cpp): a node a script
    // draws with `gl.*`, which is not provided.
    ("cc.GLNode", "cc.Node", &["create"], &[]),
    ("cc.PhysicsSprite", "cc.Sprite", &["create", "createWithSpriteFrame", "createWithSpriteFrameName"], &["_setCPBody", "getCPBody", "setIgnoreBodyRotation", "isIgnoreBodyRotation", "isDirty"]),
];

/// `cc.PlistParser.parse`: the property list as script values.
fn plist_to_js(p: &crate::plist::Plist, ctx: &mut Context) -> JsResult<JsValue> {
    use crate::plist::Plist;
    Ok(match p {
        Plist::Dict(m) => {
            let o = JsObject::with_object_proto(ctx.intrinsics());
            for (k, v) in m {
                let v = plist_to_js(v, ctx)?;
                o.set(JsString::from(k.as_str()), v, false, ctx)?;
            }
            o.into()
        }
        Plist::Array(items) => {
            let a = JsArray::new(ctx);
            for v in items {
                let v = plist_to_js(v, ctx)?;
                a.push(v, ctx)?;
            }
            a.into()
        }
        Plist::String(s) => JsValue::from(JsString::from(s.as_str())),
        Plist::Integer(i) => JsValue::from(*i as f64),
        Plist::Real(f) => JsValue::from(*f),
        Plist::Bool(b) => JsValue::from(*b),
        _ => JsValue::null(),
    })
}

/// The JS engine of one game.
pub struct JsEngine {
    pub ctx: Context,
}

impl JsEngine {
    /// The JSB globals (`ScriptingCore::start` before its registration
    /// callbacks); `register` adds the profile's classes.
    pub fn new() -> Result<Self> {
        let mut ctx = Context::default();
        JS.with(|s| *s.borrow_mut() = JsState::default());
        let global = ctx.global_object();
        let attr = Attribute::WRITABLE | Attribute::CONFIGURABLE;
        ctx.register_global_property(js_string!("window"), global.clone(), attr).map_err(|e| anyhow!("{e}"))?;
        for name in ["__readScript", "log", "__getPlatform", "__getOS", "__getVersion", "__isObjectValid", "__cleanScript", "__restartVM", "garbageCollect", "forceGC", "addGCRootObject", "removeGCRootObject", "dumpRoot"] {
            let f = native_fn(&mut ctx, Native::Global(lua::intern(name)), name, false);
            global.set(JsString::from(name), f, false, &mut ctx).map_err(|e| anyhow!("{e}"))?;
        }
        ctx.eval(Source::from_bytes(PRELUDE)).map_err(|e| anyhow!("JSB prelude: {e}"))?;
        Ok(JsEngine { ctx })
    }

    /// The registration callbacks (`register_all_cocos2dx`, ...): one
    /// constructor per profile class, `sys`.
    pub fn register(&mut self, profile: &Profile) -> Result<()> {
        let mut ctx = &mut self.ctx;
        let mut classes = profile.classes();
        // Manual JSB classes (`jsb_cocos2dx_manual.cpp`) the generated
        // profile does not list.
        for (script, parent, statics, methods) in MANUAL_CLASSES {
            let d = classes.entry(*script).or_default();
            if !parent.is_empty() && d.parents.is_empty() {
                d.parents.push(parent);
            }
            for m in *statics {
                if !d.statics.contains(m) {
                    d.statics.push(m);
                }
            }
            for m in *methods {
                if !d.methods.contains(m) {
                    d.methods.push(m);
                }
            }
        }
        let global = ctx.global_object();
        // `jsb_register_system`: `sys` with `localStorage`.
        let sys = JsObject::with_object_proto(ctx.intrinsics());
        let ls = JsObject::with_object_proto(ctx.intrinsics());
        for name in ["getItem", "setItem", "removeItem", "clear"] {
            let f = native_fn(&mut ctx, Native::Global(lua::intern(&format!("localStorage.{name}"))), name, false);
            ls.set(JsString::from(name), f, false, &mut ctx).map_err(|e| anyhow!("{e}"))?;
        }
        sys.set(js_string!("localStorage"), ls, false, &mut ctx).map_err(|e| anyhow!("{e}"))?;
        global.set(js_string!("sys"), sys, false, &mut ctx).map_err(|e| anyhow!("{e}"))?;
        // Namespaces and constructors.
        let mut built: BTreeMap<&'static str, (JsObject, JsObject)> = BTreeMap::new();
        for (script, def) in &classes {
            // A namespace's own functions (`cc.pAdd`, ...).
            if !script.contains('.') {
                let v = global.get(JsString::from(*script), &mut ctx).map_err(|e| anyhow!("{e}"))?;
                let ns = match v.as_object() {
                    Some(o) => o.clone(),
                    None => {
                        let o = JsObject::with_object_proto(ctx.intrinsics());
                        global.set(JsString::from(*script), o.clone(), false, &mut ctx).map_err(|e| anyhow!("{e}"))?;
                        o
                    }
                };
                for m in &def.statics {
                    let f = native_fn(&mut ctx, Native::Global(lua::intern(&format!("{script}.{m}"))), m, false);
                    ns.set(JsString::from(*m), f, false, &mut ctx).map_err(|e| anyhow!("{e}"))?;
                }
                continue;
            }
            let canon = js_canonical(script);
            let parts: Vec<&str> = script.split('.').collect();
            let (path, leaf) = parts.split_at(parts.len() - 1);
            let mut ns = global.clone();
            for p in path {
                let v = ns.get(JsString::from(*p), &mut ctx).map_err(|e| anyhow!("{e}"))?;
                ns = match v.as_object() {
                    Some(o) => o.clone(),
                    None => {
                        let o = JsObject::with_object_proto(ctx.intrinsics());
                        ns.set(JsString::from(*p), o.clone(), false, &mut ctx).map_err(|e| anyhow!("{e}"))?;
                        o
                    }
                };
            }
            let ctor = native_fn(&mut ctx, Native::Construct(canon), leaf[0], true);
            let proto = JsObject::with_object_proto(ctx.intrinsics());
            ctor.set(js_string!("prototype"), proto.clone(), false, &mut ctx).map_err(|e| anyhow!("{e}"))?;
            proto.define_property_or_throw(js_string!("constructor"), PropertyDescriptor::builder().value(ctor.clone()).writable(true).enumerable(false).configurable(true), &mut ctx).map_err(|e| anyhow!("{e}"))?;
            for m in &def.methods {
                let m = lua::intern(m);
                let native = if m == "ctor" { Native::Ctor(canon) } else { Native::Method(canon, m) };
                let f = native_fn(&mut ctx, native, m, false);
                proto.set(JsString::from(m), f.clone(), false, &mut ctx).map_err(|e| anyhow!("{e}"))?;
                JS.with(|s| s.borrow_mut().native_fns.insert((canon, m), f));
            }
            for m in &def.statics {
                let m = lua::intern(m);
                if m == "extend" {
                    // `anonEvaluate("X.extend = cc.Class.extend")` (3.8+).
                    let cc = global.get(js_string!("cc"), ctx).map_err(|e| anyhow!("{e}"))?;
                    let ext = match cc.as_object() {
                        Some(cc) => cc.get(js_string!("Class"), ctx).and_then(|c| c.as_object().map_or(Ok(JsValue::undefined()), |c| c.get(js_string!("extend"), ctx))).map_err(|e| anyhow!("{e}"))?,
                        None => JsValue::undefined(),
                    };
                    ctor.set(js_string!("extend"), ext, false, &mut ctx).map_err(|e| anyhow!("{e}"))?;
                    let leaf_name = JsString::from(leaf[0]);
                    proto.set(js_string!("_className"), leaf_name, false, &mut ctx).map_err(|e| anyhow!("{e}"))?;
                    proto.set(js_string!("__nativeObj"), true, false, &mut ctx).map_err(|e| anyhow!("{e}"))?;
                    proto.set(js_string!("__is_ref"), true, false, &mut ctx).map_err(|e| anyhow!("{e}"))?;
                    continue;
                }
                let f = native_fn(&mut ctx, Native::Static(canon, m), m, false);
                ctor.set(JsString::from(m), f, false, &mut ctx).map_err(|e| anyhow!("{e}"))?;
            }
            for (key, code) in listener_props(canon) {
                let set = native_fn(&mut ctx, Native::ListenerSet(key, *code), key, false);
                let get = native_fn(&mut ctx, Native::ListenerGet(key), key, false);
                proto
                    .define_property_or_throw(JsString::from(*key), PropertyDescriptor::builder().set(set).get(get).enumerable(false).configurable(true), &mut ctx)
                    .map_err(|e| anyhow!("{e}"))?;
            }
            // Every class constructs; a class without its own `ctor` gets one.
            if !def.methods.contains(&"ctor") {
                let f = native_fn(&mut ctx, Native::Ctor(canon), "ctor", false);
                proto.set(js_string!("ctor"), f.clone(), false, &mut ctx).map_err(|e| anyhow!("{e}"))?;
                JS.with(|s| s.borrow_mut().native_fns.insert((canon, "ctor"), f));
            }
            ns.set(JsString::from(leaf[0]), ctor.clone(), false, &mut ctx).map_err(|e| anyhow!("{e}"))?;
            JS.with(|s| {
                let mut s = s.borrow_mut();
                s.protos.insert(canon, proto.clone());
                s.ctors.insert(canon, ctor.clone());
                s.parents.insert(canon, def.parents.iter().map(|p| js_canonical(p)).collect());
                s.statics.insert(canon, def.statics.iter().map(|m| lua::intern(m)).collect());
            });
            built.insert(canon, (ctor, proto));
        }
        // Prototype chains (constructors inherit statics as in SpiderMonkey's
        // JS_InitClass with a parent prototype).
        for (script, def) in &classes {
            if !script.contains('.') {
                continue;
            }
            let canon = js_canonical(script);
            if let Some(parent) = def.parents.first().map(|p| js_canonical(p))
                && let (Some((c, p)), Some((pc, pp))) = (built.get(canon), built.get(parent))
            {
                p.set_prototype(Some(pp.clone()));
                c.set_prototype(Some(pc.clone()));
            }
        }
        Ok(())
    }

    /// Runs `f` with the world lent to the scripts.
    pub fn enter<R>(&mut self, w: &mut World, f: impl FnOnce(&mut Context) -> R) -> R {
        let ctx = &mut self.ctx;
        lend(&mut w.rt, &mut w.b, &mut w.lua, || f(ctx))
    }

    /// `ScriptingCore::runScript`, reporting an exception to the log.
    pub fn run(&mut self, w: &mut World, path: &str) -> Result<()> {
        let r = self.enter(w, |ctx| run_file(path, ctx).map(|_| ()).map_err(|e| e.try_native(ctx).map(|n| n.to_string()).unwrap_or_else(|_| e.to_string())));
        if let Err(e) = r {
            JS.with(|s| s.borrow_mut().errors += 1);
            w.rt.note(format!("JS ERROR: {path}: {e}"));
        }
        let _ = self.ctx.run_jobs();
        Ok(())
    }

    pub fn errors(&self) -> u32 {
        JS.with(|s| s.borrow().errors)
    }
}
