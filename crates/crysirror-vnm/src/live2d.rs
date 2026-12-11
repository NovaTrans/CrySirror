// SPDX-License-Identifier: MPL-2.0
//! Live2D for ENGINE.js: the shim `live2d.js` stands in for the Cubism
//! libraries a Visual Novel Maker page loads and calls `l2d(...)` here, which
//! keeps `crysirror-puppet-live2d` objects by handle (models, motions,
//! expressions, physics, poses, eye blink, breath, drag targets and motion
//! queues). A model draw (`draw`) evaluates the frame through ENGINE's MVP
//! into the target ENGINE renders to, and gl.js emits it as a record of
//! kind 9 (`mesh_record`): a mesh layer whose textures are the page's images.
use anyhow::{Context as _, Result, bail, ensure};
use boa_engine::{Context, JsResult, JsValue, js_string};
use crysirror_puppet::PuppetFrame;
use crysirror_puppet_live2d::{
    cubism2::Model2,
    cubism4::Model,
    effects::{Breath, BreathParameter, EyeBlink, Pose, TargetPoint},
    frame,
    framework::FrameworkModel,
    framework2::{self, EyeBlink2, Motion2, Physics2, Pose2, Queue2},
    moc2::Moc2,
    moc3::Moc3,
    motion::{Kind, Motion, MotionManager},
    physics::Physics,
};
use crysirror_runtime::layer_presenter::{Draw, ExtraImage};
use crysirror_webhost::frame::FrameCache;
use crysirror_webhost::host::{Bridge, DrawRec, bytes_arg, err, num, s, with};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::Arc;

/// Record kind of a Live2D model draw.
pub const MESH_KIND: u8 = 9;

enum Obj {
    Model(Box<FrameworkModel>),
    Motion(Arc<Motion>),
    Physics(Box<Physics>),
    Pose(Pose),
    EyeBlink(EyeBlink),
    Breath(Breath),
    Target(TargetPoint),
    Manager(MotionManager),
    // Cubism 2.1.
    Model2(Box<Model2>),
    Motion2(Motion2),
    Queue2(Queue2),
    EyeBlink2(EyeBlink2),
    Pose2(Pose2),
    Physics2(Box<Physics2>),
}

struct Mesh {
    frame: PuppetFrame,
    /// Page images by texture index: (record kind, id).
    textures: Vec<(u8, u32)>,
}

#[derive(Default)]
pub struct Live2d {
    next: u32,
    objs: HashMap<u32, Obj>,
    meshes: HashMap<u32, Mesh>,
    next_mesh: u32,
}

impl Live2d {
    fn insert(&mut self, o: Obj) -> u32 {
        self.next += 1;
        self.objs.insert(self.next, o);
        self.next
    }
    fn model2(&mut self, h: u32) -> Result<&mut Model2> {
        match self.objs.get_mut(&h) {
            Some(Obj::Model2(m)) => Ok(m),
            _ => bail!("Live2D handle {h} is not a Cubism 2 model"),
        }
    }
    /// Run `f` on object `h` and Cubism 2 model `m` at once.
    fn with_model2<R>(&mut self, h: u32, m: u32, f: impl FnOnce(&mut Obj, &mut Model2, &HashMap<u32, Obj>) -> Result<R>) -> Result<R> {
        let mut obj = self.objs.remove(&h).with_context(|| format!("Live2D handle {h}"))?;
        let mut model = self.objs.remove(&m);
        let r = match &mut model {
            Some(Obj::Model2(model)) => f(&mut obj, model, &self.objs),
            _ => Err(anyhow::anyhow!("Live2D handle {m} is not a Cubism 2 model")),
        };
        if let Some(model) = model {
            self.objs.insert(m, model);
        }
        self.objs.insert(h, obj);
        r
    }
    fn model(&mut self, h: u32) -> Result<&mut FrameworkModel> {
        match self.objs.get_mut(&h) {
            Some(Obj::Model(m)) => Ok(m),
            _ => bail!("Live2D handle {h} is not a model"),
        }
    }
    /// Run `f` on object `h` and model `m` at once.
    fn with_model<R>(&mut self, h: u32, m: u32, f: impl FnOnce(&mut Obj, &mut FrameworkModel) -> Result<R>) -> Result<R> {
        let mut obj = self.objs.remove(&h).with_context(|| format!("Live2D handle {h}"))?;
        let r = self.model(m).and_then(|model| f(&mut obj, model));
        self.objs.insert(h, obj);
        r
    }
    pub fn clear_meshes(&mut self) {
        self.meshes.clear();
    }
}

fn state(b: &mut Bridge) -> Result<&mut Live2d> {
    b.ext_mut::<Live2d>()
}

fn json_arg(a: &[JsValue], i: usize, ctx: &mut Context) -> JsResult<Value> {
    let text = s(a, i, ctx)?;
    serde_json::from_str(if text.is_empty() { "null" } else { &text }).map_err(|e| err(e.into()))
}

fn ids(v: &Value) -> Vec<String> {
    v.as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_owned)).collect()).unwrap_or_default()
}

/// `l2d(command, ...)` from the page.
pub fn op(a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let cmd = s(a, 0, ctx)?;
    let h = |i: usize| num(a, i) as u32;
    let f = |i: usize| num(a, i);
    let out = |r: Result<Value>| -> JsResult<JsValue> {
        match r.map_err(err)? {
            Value::Null => Ok(JsValue::undefined()),
            Value::Bool(b) => Ok(JsValue::from(b)),
            Value::Number(n) => Ok(JsValue::from(n.as_f64().unwrap_or(0.))),
            Value::String(s) => Ok(JsValue::from(js_string!(s))),
            v => Ok(JsValue::from(js_string!(v.to_string()))),
        }
    };
    let buffer = || bytes_arg(a, 1).context("Live2D data must be an ArrayBuffer");
    match cmd.as_str() {
        "moc" => {
            let bytes = buffer().map_err(err)?;
            out(with(|b| {
                let moc = Arc::new(Moc3::parse(&bytes)?);
                let model = FrameworkModel::new(Model::new(moc)?);
                Ok(json!(state(b)?.insert(Obj::Model(Box::new(model)))))
            }))
        }
        "motion" | "expression" | "physics" | "pose" => {
            let bytes = buffer().map_err(err)?;
            out(with(|b| {
                let o = match cmd.as_str() {
                    "motion" => Obj::Motion(Arc::new(Motion::motion3(&bytes)?)),
                    "expression" => Obj::Motion(Arc::new(Motion::expression(&bytes)?)),
                    "physics" => Obj::Physics(Box::new(Physics::parse(&bytes)?)),
                    _ => Obj::Pose(Pose::parse(&bytes)?),
                };
                Ok(json!(state(b)?.insert(o)))
            }))
        }
        "eyeblink" => {
            let list = ids(&json_arg(a, 1, ctx)?);
            out(with(|b| {
                let l = state(b)?;
                let seed = 0x5eed_0000 + u64::from(l.next);
                Ok(json!(l.insert(Obj::EyeBlink(EyeBlink::new(list, seed)))))
            }))
        }
        "breath" => out(with(|b| Ok(json!(state(b)?.insert(Obj::Breath(Breath::default())))))),
        "target" => out(with(|b| Ok(json!(state(b)?.insert(Obj::Target(TargetPoint::default())))))),
        "manager" => out(with(|b| Ok(json!(state(b)?.insert(Obj::Manager(MotionManager::default())))))),
        "free" => out(with(|b| {
            state(b)?.objs.remove(&h(1));
            Ok(Value::Null)
        })),
        // Model parameters and parts (CubismModel).
        "pcount" | "pindex" | "pget" | "pset" | "pgetid" | "psetid" | "paddid" | "pmulid" | "save" | "load" | "update" | "partindex" | "partget" | "partset"
        | "canvas" | "info" | "positions" => {
            let id = s(a, 2, ctx)?;
            out(with(|b| {
                let m = state(b)?.model(h(1))?;
                let index = |i: f64| -> Result<usize> {
                    ensure!(i >= 0. && (i as usize) < m.parameter_count(), "Live2D parameter index {i}");
                    Ok(i as usize)
                };
                Ok(match cmd.as_str() {
                    "pcount" => json!(m.parameter_count()),
                    "pindex" => json!(m.parameter_index(&id).map_or(-1, |i| i as i64)),
                    "pget" => json!(m.get(index(f(2))?)),
                    "pset" => {
                        let i = index(f(2))?;
                        m.set(i, f(3), f(4));
                        Value::Null
                    }
                    "pgetid" => json!(m.get_id(&id)),
                    "psetid" => {
                        m.set_id(&id, f(3), f(4));
                        Value::Null
                    }
                    "paddid" => {
                        m.add_id(&id, f(3), f(4));
                        Value::Null
                    }
                    "pmulid" => {
                        m.multiply_id(&id, f(3), f(4));
                        Value::Null
                    }
                    "save" => {
                        m.save_parameters();
                        Value::Null
                    }
                    "load" => {
                        m.load_parameters();
                        Value::Null
                    }
                    "update" => {
                        m.update();
                        Value::Null
                    }
                    "partindex" => json!(m.part_index(&id).map_or(-1, |i| i as i64)),
                    "partget" => json!(m.part_opacity(f(2) as usize)),
                    "partset" => {
                        m.set_part_opacity(f(2) as usize, f(3));
                        Value::Null
                    }
                    "canvas" => {
                        let c = &m.core.moc().canvas;
                        json!([c.size[0] / c.pixels_per_unit, c.size[1] / c.pixels_per_unit, c.pixels_per_unit, c.origin[0], c.origin[1]])
                    }
                    "info" => {
                        let moc = m.core.moc();
                        json!({"parameters": moc.parameters.ids, "parts": moc.parts.ids, "drawables": moc.meshes.ids})
                    }
                    _ => {
                        let i = f(2) as usize;
                        json!(m.core.drawables.get(i).context("Live2D drawable index")?.positions)
                    }
                })
            }))
        }
        // Motion queues (CubismMotionManager).
        "start" => {
            let settings = json_arg(a, 3, ctx)?;
            out(with(|b| {
                let l = state(b)?;
                let Some(Obj::Motion(motion)) = l.objs.get(&h(2)) else { bail!("Live2D handle {} is not a motion", h(2)) };
                let mut motion = (**motion).clone();
                let g = |k: &str| settings.get(k).and_then(Value::as_f64);
                if let Some(v) = g("fadeIn") {
                    motion.fade_in = v;
                }
                if let Some(v) = g("fadeOut") {
                    motion.fade_out = v;
                }
                if let Some(v) = g("weight") {
                    motion.weight = v;
                }
                if let Some(v) = g("offset") {
                    motion.offset = v;
                }
                if let Kind::Curves(c) = &mut motion.kind {
                    if let Some(v) = settings.get("loop").and_then(Value::as_bool) {
                        c.is_loop = v;
                    }
                    if let Some(v) = settings.get("loopFadeIn").and_then(Value::as_bool) {
                        c.is_loop_fade_in = v;
                    }
                    c.eye_blink_ids = ids(&settings["eyeBlink"]);
                    c.lip_sync_ids = ids(&settings["lipSync"]);
                }
                let priority = f(4) as i32;
                let Some(Obj::Manager(mgr)) = l.objs.get_mut(&h(1)) else { bail!("Live2D handle {} is not a motion queue", h(1)) };
                // `startMotion` (no priority, −1) keeps the queue's priorities.
                if priority < 0 {
                    mgr.start(Arc::new(motion));
                } else {
                    mgr.start_priority(Arc::new(motion), priority);
                }
                Ok(Value::Null)
            }))
        }
        "mupdate" | "mfinished" | "reserve" | "setreserve" | "stopall" | "priority" => out(with(|b| {
            let l = state(b)?;
            if cmd == "mupdate" {
                return l.with_model(h(1), h(2), |o, model| match o {
                    Obj::Manager(mgr) => Ok(json!(mgr.update(model, f(3)))),
                    _ => bail!("Live2D handle is not a motion queue"),
                });
            }
            let Some(Obj::Manager(mgr)) = l.objs.get_mut(&h(1)) else { bail!("Live2D handle {} is not a motion queue", h(1)) };
            Ok(match cmd.as_str() {
                "mfinished" => json!(mgr.finished()),
                "reserve" => json!(mgr.reserve(f(2) as i32)),
                "setreserve" => {
                    mgr.reserve_priority = f(2) as i32;
                    Value::Null
                }
                "stopall" => {
                    mgr.stop_all();
                    Value::Null
                }
                _ => json!([mgr.current_priority, mgr.reserve_priority]),
            })
        })),
        // Effects over a model.
        "physicsEval" | "poseUpdate" => out(with(|b| {
            state(b)?.with_model(h(1), h(2), |o, model| {
                match o {
                    Obj::Physics(p) => p.evaluate(model, f(3)),
                    Obj::Pose(p) => p.update(model, f(3)),
                    _ => bail!("Live2D handle is not physics or a pose"),
                }
                Ok(Value::Null)
            })
        })),
        "blinkUpdate" => {
            let settings = json_arg(a, 4, ctx)?;
            out(with(|b| {
                state(b)?.with_model(h(1), h(2), |o, model| {
                    let Obj::EyeBlink(e) = o else { bail!("Live2D handle is not an eye blink") };
                    let g = |k: &str, d: f64| settings.get(k).and_then(Value::as_f64).unwrap_or(d);
                    (e.interval, e.closing, e.closed, e.opening) = (g("interval", e.interval), g("closing", e.closing), g("closed", e.closed), g("opening", e.opening));
                    e.update(model, f(3));
                    Ok(Value::Null)
                })
            }))
        }
        "breathUpdate" => {
            let params = json_arg(a, 4, ctx)?;
            out(with(|b| {
                state(b)?.with_model(h(1), h(2), |o, model| {
                    let Obj::Breath(br) = o else { bail!("Live2D handle is not a breath") };
                    br.parameters = params
                        .as_array()
                        .map(|list| {
                            list.iter()
                                .map(|p| {
                                    let n = |i: usize| p.get(i).and_then(Value::as_f64).unwrap_or(0.);
                                    BreathParameter { id: p.get(0).and_then(Value::as_str).unwrap_or("").to_owned(), offset: n(1), peak: n(2), cycle: n(3), weight: n(4) }
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    br.update(model, f(3));
                    Ok(Value::Null)
                })
            }))
        }
        "targetUpdate" => out(with(|b| {
            let l = state(b)?;
            let Some(Obj::Target(t)) = l.objs.get_mut(&h(1)) else { bail!("Live2D handle {} is not a drag target", h(1)) };
            t.target = [f(3), f(4)];
            t.update(f(2));
            Ok(json!(t.face))
        })),
        // A model draw through ENGINE's MVP: (model, textures, mvp, width,
        // height, into a target, cull front faces) → mesh id.
        "draw" => {
            let textures = json_arg(a, 2, ctx)?;
            let mvp: Vec<f32> = json_arg(a, 3, ctx)?.as_array().map(|v| v.iter().map(|x| x.as_f64().unwrap_or(0.) as f32).collect()).unwrap_or_default();
            let (w, hgt, target, cull_front) = (f(4) as f32, f(5) as f32, a.get(6).is_some_and(JsValue::to_boolean), a.get(7).is_some_and(JsValue::to_boolean));
            out(with(|b| {
                ensure!(mvp.len() == 16 && mvp.iter().all(|v| v.is_finite()), "Live2D MVP matrix");
                let textures: Vec<(u8, u32)> = textures
                    .as_array()
                    .context("Live2D draw textures")?
                    .iter()
                    .map(|t| (t.get(0).and_then(Value::as_u64).unwrap_or(9) as u8, t.get(1).and_then(Value::as_u64).unwrap_or(0) as u32))
                    .collect();
                let l = state(b)?;
                let m = l.model(h(1))?;
                // Column-major 4×4; clip y up. A render target's rows are
                // read back top-first by ENGINE's sprite draw (its MVP
                // pre-flips y), the screen's from the top.
                let clip = |x: f32, y: f32| [mvp[0] * x + mvp[4] * y + mvp[12], mvp[1] * x + mvp[5] * y + mvp[13]];
                let map = |x: f32, y: f32| {
                    let c = clip(x, y);
                    [(c[0] + 1.) * 0.5 * w, if target { (c[1] + 1.) * 0.5 * hgt } else { (1. - c[1]) * 0.5 * hgt }]
                };
                // GL culls in window space (y up, counter-clockwise front);
                // masks are drawn through their own (unflipped) matrix.
                let keep = |t: [[f32; 2]; 3]| {
                    let p = t.map(|v| clip(v[0], v[1]));
                    frame::counter_clockwise(p) != cull_front
                };
                let keep_mask = |t: [[f32; 2]; 3]| frame::counter_clockwise(t) != cull_front;
                let names: Vec<String> = (0..textures.len()).map(|i| format!("$tex{i}")).collect();
                let pframe = frame::frame_mapped(&m.core, &names, [w, hgt], &map, &keep, &keep_mask);
                l.next_mesh += 1;
                let id = l.next_mesh;
                l.meshes.insert(id, Mesh { frame: pframe, textures });
                Ok(json!(id))
            }))
        }
        // Cubism 2.1 (`Live2DModelWebGL`, `Live2DMotion`, `MotionQueueManager`,
        // `L2DExpressionMotion`, `L2DEyeBlink`, `L2DPose`, `L2DPhysics`).
        "moc2" | "mtn" | "exp2" | "pose2" | "phys2" => {
            let bytes = buffer().map_err(err)?;
            let now = f(2);
            out(with(|b| {
                let o = match cmd.as_str() {
                    "moc2" => Obj::Model2(Box::new(Model2::new(Arc::new(Moc2::parse(&bytes)?)))),
                    "mtn" => Obj::Motion2(Motion2::mtn(&bytes)?),
                    "exp2" => Obj::Motion2(Motion2::expression(&bytes)?),
                    "pose2" => Obj::Pose2(Pose2::parse(&bytes)?),
                    _ => Obj::Physics2(Box::new(Physics2::parse(&bytes, now)?)),
                };
                Ok(json!(state(b)?.insert(o)))
            }))
        }
        "q2" => out(with(|b| Ok(json!(state(b)?.insert(Obj::Queue2(Queue2::default())))))),
        "blink2" => out(with(|b| {
            let l = state(b)?;
            let seed = 0x5eed_2000 + u64::from(l.next);
            Ok(json!(l.insert(Obj::EyeBlink2(EyeBlink2::new(seed)))))
        })),
        // Model parameters: an index (number) or an id; weights as the
        // core's setParamFloat/addToParamFloat/multParamFloat.
        "p2get" | "p2set" | "p2add" | "p2mul" | "p2index" | "part2get" | "part2set" | "part2index" | "p2save" | "p2load" | "p2update" | "p2canvas" | "p2params" => {
            let key = a.get(2).cloned().unwrap_or_default();
            let id = if key.is_number() { None } else { Some(s(a, 2, ctx)?) };
            out(with(|b| {
                let m = state(b)?.model2(h(1))?;
                let index = |m: &mut Model2| -> Option<usize> {
                    match &id {
                        Some(id) => Some(m.param_index(id)),
                        None => key.as_number().filter(|i| *i >= 0. && (*i as usize) < m.param_count()).map(|i| i as usize),
                    }
                };
                Ok(match cmd.as_str() {
                    "p2get" => json!(index(m).map_or(0., |i| m.param(i))),
                    "p2index" => json!(index(m).map_or(-1, |i| i as i64)),
                    "p2set" | "p2add" | "p2mul" => {
                        if let Some(i) = index(m) {
                            let (v, w) = (f(3), f(4));
                            let cur = m.param(i);
                            let next = match cmd.as_str() {
                                "p2set" => cur * (1. - w) + v * w,
                                "p2add" => cur + v * w,
                                _ => cur * (1. + (v - 1.) * w),
                            };
                            m.set_param(i, next);
                        }
                        Value::Null
                    }
                    "part2index" => json!(id.as_deref().and_then(|id| framework2::part_index(m, id)).map_or(-1, |i| i as i64)),
                    "part2get" | "part2set" => {
                        let p = match &id {
                            Some(id) => framework2::part_index(m, id),
                            None => key.as_number().filter(|i| *i >= 0. && (*i as usize) < m.part_opacity.len()).map(|i| i as usize),
                        };
                        match (cmd.as_str(), p) {
                            ("part2get", Some(p)) => json!(m.part_opacity[p]),
                            ("part2get", None) => json!(0),
                            (_, Some(p)) => {
                                m.part_opacity[p] = f(3);
                                Value::Null
                            }
                            _ => Value::Null,
                        }
                    }
                    "p2save" => {
                        m.save_params();
                        Value::Null
                    }
                    "p2load" => {
                        m.load_params();
                        Value::Null
                    }
                    "p2update" => {
                        m.update();
                        Value::Null
                    }
                    "p2canvas" => json!([m.moc().canvas_width, m.moc().canvas_height]),
                    _ => {
                        // `_$5S._$_2`: the values in their capacity-sized array.
                        let mut v: Vec<f32> = m.values.clone();
                        v.resize(m.param_capacity(), 0.);
                        json!(v)
                    }
                })
            }))
        }
        "m2set" => {
            let key = s(a, 2, ctx)?;
            let v = a.get(3).cloned().unwrap_or_default();
            out(with(|b| {
                let Some(Obj::Motion2(m)) = state(b)?.objs.get_mut(&h(1)) else { bail!("Live2D handle {} is not a Cubism 2 motion", h(1)) };
                match key.as_str() {
                    "fadeIn" => m.fade_in_ms = v.as_number().unwrap_or(0.),
                    "fadeOut" => m.fade_out_ms = v.as_number().unwrap_or(0.),
                    "weight" => m.weight = v.as_number().unwrap_or(1.),
                    "loop" => m.looping = v.to_boolean(),
                    "loopFadeIn" => m.loop_fade_in = v.to_boolean(),
                    k => bail!("unknown Cubism 2 motion setting {k}"),
                }
                Ok(Value::Null)
            }))
        }
        "q2start" | "q2finished" | "q2stop" => out(with(|b| {
            let l = state(b)?;
            let mut queue = match l.objs.remove(&h(1)) {
                Some(Obj::Queue2(q)) => q,
                Some(o) => {
                    l.objs.insert(h(1), o);
                    bail!("Live2D handle {} is not a Cubism 2 motion queue", h(1))
                }
                None => bail!("Live2D handle {}", h(1)),
            };
            let r = match cmd.as_str() {
                "q2start" => {
                    let objs = &l.objs;
                    queue.start(h(2), f(3), &|m| match objs.get(&m) {
                        Some(Obj::Motion2(m)) => Some(m.fade_out_ms),
                        _ => None,
                    });
                    Value::Null
                }
                "q2finished" => json!(queue.finished()),
                _ => {
                    queue.stop_all();
                    Value::Null
                }
            };
            l.objs.insert(h(1), Obj::Queue2(queue));
            Ok(r)
        })),
        "q2update" | "blink2update" | "pose2update" | "pose2init" | "phys2update" => {
            let settings = if cmd == "blink2update" { json_arg(a, 4, ctx)? } else { Value::Null };
            out(with(|b| {
                state(b)?.with_model2(h(1), h(2), |o, model, objs| {
                    let now = f(3);
                    Ok(match o {
                        Obj::Queue2(q) => json!(q.update(model, now, &|m| match objs.get(&m) {
                            Some(Obj::Motion2(m)) => Some(m.clone()),
                            _ => None,
                        })),
                        Obj::EyeBlink2(e) => {
                            let g = |k: &str, d: f64| settings.get(k).and_then(Value::as_f64).unwrap_or(d);
                            (e.interval_ms, e.closing_ms, e.closed_ms, e.opening_ms) = (g("interval", e.interval_ms), g("closing", e.closing_ms), g("closed", e.closed_ms), g("opening", e.opening_ms));
                            e.update(model, now);
                            Value::Null
                        }
                        Obj::Pose2(p) if cmd == "pose2init" => {
                            p.init(model);
                            json!(p.groups.iter().map(|g| g.iter().map(|x| json!([x.param_index, x.parts_index, x.id])).collect::<Vec<_>>()).collect::<Vec<_>>())
                        }
                        Obj::Pose2(p) => {
                            p.update(model, now);
                            Value::Null
                        }
                        Obj::Physics2(p) => {
                            p.update(model, now);
                            Value::Null
                        }
                        _ => bail!("Live2D handle is not a Cubism 2 queue, eye blink, pose or physics"),
                    })
                })
            }))
        }
        // A Cubism 2 draw through ENGINE's MVP (as `draw`): the core draws
        // with clockwise front faces, its masks (own matrix) counter-clockwise.
        "draw2" => {
            let textures = json_arg(a, 2, ctx)?;
            let mvp: Vec<f32> = json_arg(a, 3, ctx)?.as_array().map(|v| v.iter().map(|x| x.as_f64().unwrap_or(0.) as f32).collect()).unwrap_or_default();
            let (w, hgt, target, cull_front) = (f(4) as f32, f(5) as f32, a.get(6).is_some_and(JsValue::to_boolean), a.get(7).is_some_and(JsValue::to_boolean));
            out(with(|b| {
                ensure!(mvp.len() == 16 && mvp.iter().all(|v| v.is_finite()), "Live2D MVP matrix");
                let textures = texture_list(&textures)?;
                let l = state(b)?;
                let m = l.model2(h(1))?;
                let clip = |x: f32, y: f32| [mvp[0] * x + mvp[4] * y + mvp[12], mvp[1] * x + mvp[5] * y + mvp[13]];
                let map = |x: f32, y: f32| {
                    let c = clip(x, y);
                    [(c[0] + 1.) * 0.5 * w, if target { (c[1] + 1.) * 0.5 * hgt } else { (1. - c[1]) * 0.5 * hgt }]
                };
                let keep = |t: [[f32; 2]; 3]| {
                    let p = t.map(|v| clip(v[0], v[1]));
                    (!frame::counter_clockwise(p)) != cull_front
                };
                let keep_mask = |t: [[f32; 2]; 3]| frame::counter_clockwise(t) != cull_front;
                let names: Vec<String> = (0..textures.len()).map(|i| format!("$tex{i}")).collect();
                let pframe = frame::frame2_mapped(m, &names, [w, hgt], &map, &keep, &keep_mask);
                l.next_mesh += 1;
                let id = l.next_mesh;
                l.meshes.insert(id, Mesh { frame: pframe, textures });
                Ok(json!(id))
            }))
        }
        _ => Err(err(anyhow::anyhow!("unknown Live2D command {cmd}"))),
    }
}

fn texture_list(v: &Value) -> Result<Vec<(u8, u32)>> {
    Ok(v.as_array()
        .context("Live2D draw textures")?
        .iter()
        .map(|t| (t.get(0).and_then(Value::as_u64).unwrap_or(9) as u8, t.get(1).and_then(Value::as_u64).unwrap_or(0) as u32))
        .collect())
}

/// A record of kind 9: the mesh of a model draw, its texture table naming
/// the page's images (`$bitmap` for the first, `$image:<id>` for others).
pub fn mesh_record(b: &mut Bridge, cache: &mut FrameCache, d: &DrawRec, n: usize) -> Result<Option<Draw>> {
    if d.kind != MESH_KIND {
        return Ok(None);
    }
    let Some(mesh) = state(b)?.meshes.remove(&d.id) else { return Ok(None) };
    let mut frame = mesh.frame;
    let mut published = Vec::with_capacity(mesh.textures.len());
    for &(kind, id) in &mesh.textures {
        ensure!(kind == 1, "Live2D texture from a canvas (record kind {kind}) is not implemented");
        let pixels = cache.image(b, id)?.with_context(|| format!("Live2D texture image {id} not decoded"))?;
        published.push((id, pixels));
    }
    let Some((bitmap, pixels)) = published.first().cloned() else { return Ok(None) };
    let mut extra = Vec::new();
    for (id, p) in &published[1..] {
        if *id != bitmap && !extra.iter().any(|e: &ExtraImage| e.bitmap == *id) {
            extra.push(ExtraImage { bitmap: *id, version: 0, pixels: p.clone() });
        }
    }
    frame.textures = published.iter().map(|(id, _)| if *id == bitmap { "$bitmap".to_owned() } else { format!("$image:{id}") }).collect();
    let [w, h] = frame.size;
    let mut style = json!({"paint": {"kind": "mesh", "frame": frame}});
    if let Some(o) = d.output {
        style["output"] = json!(o);
    }
    if let Some(cl) = d.clip {
        style["viewport_clip"] = json!(cl);
    }
    Ok(Some(Draw {
        extra,
        id: d.key,
        bitmap,
        version: 0,
        pixels,
        rect: [0, 0, w.round().max(1.) as i32, h.round().max(1.) as i32],
        uv: [0., 0., 1., 1.],
        order: [0, n as i32],
        opacity: (d.alpha.clamp(0., 1.) * 255.).round() as u8,
        style: Some(style),
    }))
}
