// SPDX-License-Identifier: MPL-2.0
//! Runtime instances of serialized class 238 DNAV surfaces, including the
//! class 196 reference installed by streamed and ordinary scene loading.
use super::{NAV, data, on};
use crate::{
    managed::Fields,
    native::{
        Engine, R, Shared, anyhow_err,
        assets::Source,
        host,
        math::{f32_arg, put},
        world::Kind,
    },
    navmesh::{Surface, SurfaceHit},
};
use crysirror_dotnet::clr::{Runtime, Value};
use glam::{Quat, Vec3};
use std::{collections::BTreeMap, sync::Arc};

#[derive(Clone)]
struct Baked {
    has_height_adjustments: bool,
    surface: Arc<Surface>,
    agent: i32,
    position: Vec3,
    rotation: Quat,
}

impl Baked {
    fn read(f: &Fields, cached: Option<Arc<Surface>>) -> R<Self> {
        let position = f
            .components("m_Position")
            .filter(|v| v.len() == 3)
            .ok_or_else(|| host("NavMeshData.m_Position"))?;
        let rotation = f
            .components("m_Rotation")
            .filter(|v| v.len() == 4)
            .ok_or_else(|| host("NavMeshData.m_Rotation"))?;
        let agent = f
            .int("m_AgentTypeID")
            .ok_or_else(|| host("NavMeshData.m_AgentTypeID"))? as i32;
        Ok(Self {
            has_height_adjustments: ["m_HeightMeshes", "m_Heightmaps"]
                .iter()
                .any(|name| f.array(name).is_some_and(|a| !a.is_empty())),
            surface: match cached {
                Some(s) => s,
                None => Arc::new(Surface::decode(f).map_err(anyhow_err)?),
            },
            agent,
            position: Vec3::from_slice(&position),
            rotation: Quat::from_slice(&rotation),
        })
    }

    fn sample(&self, from: Vec3, radius: f32, areas: u32) -> Option<SurfaceHit> {
        let local = self.rotation.conjugate() * (from - self.position);
        let mut hit = self.surface.sample(local, radius, areas)?;
        hit.point = self.position + self.rotation * hit.point;
        Some(hit)
    }
}

struct Registered {
    baked: Baked,
    asset: i32,
    owner: i32,
}

#[derive(Default)]
pub(super) struct Instances {
    entries: BTreeMap<i32, Registered>,
    scenes: BTreeMap<i32, Option<Baked>>,
    next: i32,
    /// Surfaces built at run time, by NavMeshData asset.
    built: BTreeMap<i32, Arc<Surface>>,
}

/// The pose stored on a NavMeshData asset.
pub(super) fn data_pose(e: &Engine, id: i32) -> R<(Vec3, Quat)> {
    let w = e.world()?;
    let Kind::Asset(asset) = &w.obj(id)?.kind else { return Err(host("expected NavMeshData asset")) };
    let f = asset.fields.as_ref().ok_or_else(|| host("unloaded NavMeshData fields"))?;
    let p = f.components("m_Position").filter(|v| v.len() == 3).ok_or_else(|| host("NavMeshData.m_Position"))?;
    let r = f.components("m_Rotation").filter(|v| v.len() == 4).ok_or_else(|| host("NavMeshData.m_Rotation"))?;
    Ok((Vec3::from_slice(&p), Quat::from_slice(&r)))
}

/// Make `surface` the data of asset `id`: its registered instances use it
/// from now on, and its source bounds and build climb are recorded.
pub(super) fn install_built(e: &Engine, id: i32, surface: Surface, center: Vec3, extents: Vec3, climb: f32) -> R<()> {
    let surface = Arc::new(surface);
    {
        let mut w = e.world()?;
        if let Kind::Asset(a) = &mut w.obj_mut(id)?.kind
            && let Some(f) = a.fields.as_mut()
        {
            use crate::managed::{Fields, Value as Field};
            f.set("m_SourceBounds", Field::Struct(Fields(vec![
                ("m_Center".into(), Field::Floats(center.to_array().to_vec())),
                ("m_Extent".into(), Field::Floats(extents.to_array().to_vec())),
            ])));
            f.set("m_NavMeshBuildSettings", Field::Struct(Fields(vec![("agentClimb".into(), Field::Float(f64::from(climb)))])));
        }
    }
    let mut settings = data(e)?;
    for entry in settings.baked.entries.values_mut().filter(|r| r.asset == id) {
        entry.baked.surface = surface.clone();
    }
    settings.baked.built.insert(id, surface);
    Ok(())
}

fn register(e: &Engine, asset: &Value, transform: Option<(Vec3, Quat)>) -> R<i32> {
    let id = e.world()?.id(asset)?;
    let existing = {
        let d = data(e)?;
        d.baked.built.get(&id).cloned().or_else(|| d.baked.entries.values().find(|entry| entry.asset == id).map(|entry| entry.baked.surface.clone()))
    };
    let w = e.world()?;
    let o = w.obj(id)?;
    let Kind::Asset(asset) = &o.kind else {
        return Err(host("expected NavMeshData asset"));
    };
    let f = asset
        .fields
        .as_ref()
        .ok_or_else(|| host("unloaded NavMeshData fields"))?;
    let mut baked = Baked::read(f, existing)?;
    drop(w);
    // UnityPlayer 2019.4.9, RVAs 0x9fab60 / 0x9fac30: both overloads
    // call 0x9fad00; the explicit variant passes its own pose directly.
    if let Some((p, r)) = transform {
        baked.position = p;
        baked.rotation = r;
    }
    let mut settings = data(e)?;
    let instances = &mut settings.baked;
    instances.next = instances
        .next
        .checked_add(1)
        .ok_or_else(|| host("NavMeshData handle space exhausted"))?;
    let handle = instances.next;
    instances.entries.insert(
        handle,
        Registered {
            baked,
            asset: id,
            owner: 0,
        },
    );
    Ok(handle)
}

// Scene handles remain distinct when a scene is loaded additively twice.
// The first query after a scene change resolves its single settings PPtr.
fn sync_scenes(e: &Engine) -> R<()> {
    let scenes: Vec<_> = e
        .world()?
        .scenes
        .iter()
        .filter(|s| s.loaded)
        .filter_map(|s| Some((s.handle, s.source_file?)))
        .collect();
    data(e)?
        .baked
        .scenes
        .retain(|handle, _| scenes.iter().any(|(h, _)| h == handle));
    for (handle, file) in scenes {
        if data(e)?.baked.scenes.contains_key(&handle) {
            continue;
        }
        let mut files = e.files()?;
        let info = files.files[file]
            .file
            .objects
            .iter()
            .find(|o| o.class_id == 196);
        let mut baked = None;
        if let Some(info) = info {
            let bytes = files.files[file].file.bytes(info).map_err(anyhow_err)?;
            if bytes.len() != 12 {
                return Err(host("unsupported NavMeshSettings PPtr layout"));
            }
            let file_id = i32::from_le_bytes(bytes[0..4].try_into().unwrap());
            let path_id = i64::from_le_bytes(bytes[4..12].try_into().unwrap());
            if path_id != 0 {
                let file = files
                    .resolve(file, file_id)
                    .map_err(anyhow_err)?
                    .ok_or_else(|| host("missing scene NavMeshData dependency"))?;
                let f = files.decode(Source { file, path_id }).map_err(anyhow_err)?;
                baked = Some(Baked::read(&f, None)?);
            }
        }
        drop(files);
        data(e)?.baked.scenes.insert(handle, baked);
    }
    Ok(())
}

fn sample(
    e: &Engine,
    from: Vec3,
    radius: f32,
    agent: Option<i32>,
    areas: u32,
) -> R<Option<(Vec3, u32)>> {
    sync_scenes(e)?;
    let settings = data(e)?;
    let all = &settings.baked;
    let result = all
        .scenes
        .values()
        .flatten()
        .chain(all.entries.values().map(|r| &r.baked))
        .filter(|b| agent.is_none_or(|id| id == -1 || id == b.agent))
        .filter_map(|b| Some((b.sample(from, radius, areas)?, b.has_height_adjustments)))
        .min_by(|(a, _), (b, _)| a.priority(b, from));
    match result {
        Some((_, true)) => Err(host(
            "NavMesh.SamplePosition: separate terrain or height mesh adjustment is unsupported",
        )),
        Some((h, false)) => Ok(Some((h.point, h.mask))),
        None => Ok(None),
    }
}

/// Corner path between two points on one registered surface of the agent
/// type; a complete path on any surface is preferred to a partial one.
pub(super) fn plan(
    e: &Engine,
    from: Vec3,
    to: Vec3,
    agent: Option<i32>,
    areas: u32,
    snap: f32,
) -> R<Option<(Vec<Vec3>, bool)>> {
    let direct = plan_surfaces(e, from, to, agent, areas, snap)?;
    if direct.as_ref().is_some_and(|(_, complete)| *complete) {
        return Ok(direct);
    }
    // Runtime NavMesh links (NavMesh.AddLink) join otherwise separate
    // surfaces: try one link in either direction.
    let candidates: Vec<(Vec3, Vec3, f32)> = links()?.values().flat_map(|l| [(l.start, l.end, l.width), (l.end, l.start, l.width)]).collect();
    for (a, b, width) in candidates {
        let tolerance = snap.max(width * 0.5);
        let Some((first, true)) = plan_surfaces(e, from, a, agent, areas, tolerance)? else { continue };
        let Some((second, true)) = plan_surfaces(e, b, to, agent, areas, tolerance)? else { continue };
        let mut corners = first;
        corners.extend(second);
        return Ok(Some((corners, true)));
    }
    Ok(direct)
}

fn plan_surfaces(
    e: &Engine,
    from: Vec3,
    to: Vec3,
    agent: Option<i32>,
    areas: u32,
    snap: f32,
) -> R<Option<(Vec<Vec3>, bool)>> {
    sync_scenes(e)?;
    let settings = data(e)?;
    let all = &settings.baked;
    let mut partial = None;
    for b in all.scenes.values().flatten().chain(all.entries.values().map(|r| &r.baked)) {
        if agent.is_some_and(|id| id != -1 && id != b.agent) {
            continue;
        }
        let inverse = b.rotation.conjugate();
        let Some((corners, complete)) =
            b.surface.corners(inverse * (from - b.position), inverse * (to - b.position), snap, areas)
        else {
            continue;
        };
        let corners: Vec<Vec3> = corners.into_iter().map(|p| b.position + b.rotation * p).collect();
        if complete {
            return Ok(Some((corners, true)));
        }
        partial.get_or_insert((corners, false));
    }
    Ok(partial)
}

/// The closest surface point within `radius`, for agent placement.
pub(super) fn project(e: &Engine, at: Vec3, radius: f32, agent: Option<i32>, areas: u32) -> R<Option<Vec3>> {
    Ok(sample(e, at, radius, agent, areas).ok().flatten().map(|(p, _)| p))
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    on(
        vm,
        e,
        NAV,
        &["AddNavMeshDataInternal"],
        1,
        true,
        |e, _, a| Ok(Some(Value::I32(register(e, &a[0], None)?))),
    );
    on(
        vm,
        e,
        NAV,
        &[
            "AddNavMeshDataTransformedInternal_Injected",
            "INTERNAL_CALL_AddNavMeshDataTransformedInternal",
        ],
        3,
        true,
        |e, vm, a| {
            let p = e.layouts.vec3(vm, &a[1])?;
            let q = e.layouts.quat(vm, &a[2])?;
            Ok(Some(Value::I32(register(e, &a[0], Some((p, q)))?)))
        },
    );
    on(
        vm,
        e,
        NAV,
        &["RemoveNavMeshDataInternal"],
        1,
        true,
        |e, _, a| {
            data(e)?.baked.entries.remove(&a[0].as_i32()?);
            Ok(None)
        },
    );
    on(
        vm,
        e,
        NAV,
        &["IsValidNavMeshDataHandle"],
        1,
        true,
        |e, _, a| {
            Ok(Some(Value::I32(i32::from(
                data(e)?.baked.entries.contains_key(&a[0].as_i32()?),
            ))))
        },
    );
    on(vm, e, NAV, &["InternalSetOwner"], 2, true, |e, _, a| {
        let mut s = data(e)?;
        let entry = s.baked.entries.get_mut(&a[0].as_i32()?);
        if let Some(entry) = entry {
            entry.owner = a[1].as_i32()?;
            return Ok(Some(Value::I32(1)));
        }
        Ok(Some(Value::I32(0)))
    });
    on(vm, e, NAV, &["InternalGetOwner"], 1, true, |e, _, a| {
        let id = data(e)?
            .baked
            .entries
            .get(&a[0].as_i32()?)
            .map(|entry| entry.owner);
        Ok(Some(e.world()?.wrapper_opt(id)))
    });
    for (filter, names) in [
        (
            false,
            ["SamplePosition_Injected", "INTERNAL_CALL_SamplePosition"],
        ),
        (
            true,
            [
                "SamplePositionFilter_Injected",
                "INTERNAL_CALL_SamplePositionFilter",
            ],
        ),
    ] {
        on(
            vm,
            e,
            NAV,
            &names,
            if filter { 5 } else { 4 },
            true,
            move |e, vm, a| {
                let origin = e.layouts.vec3(vm, &a[0])?;
                let agent = if filter { Some(a[3].as_i32()?) } else { None };
                let hit = sample(
                    e,
                    origin,
                    f32_arg(&a[2])?,
                    agent,
                    a[3 + usize::from(filter)].as_i32()? as u32,
                )?;
                let layout = e.layouts.get(vm, "UnityEngine.AI.NavMeshHit")?;
                let Value::Struct(mut result) = vm.default_value(&layout.ty)? else {
                    return Err(host("expected NavMeshHit"));
                };
                let position = hit.map_or(Vec3::splat(f32::INFINITY), |h| h.0);
                let point = e.layouts.new_vec3(vm, position)?;
                for field in layout.fields {
                    let value = match vm
                        .assembly(field.assembly)?
                        .field(field.token)?
                        .name
                        .as_str()
                    {
                        "m_Position" => point.clone(),
                        "m_Distance" => {
                            Value::F32(hit.map_or(f32::INFINITY, |h| origin.distance(h.0)))
                        }
                        "m_Mask" => Value::I32(hit.map_or(0, |h| h.1) as i32),
                        "m_Hit" => Value::I32(i32::from(hit.is_some())),
                        "m_Normal" => continue,
                        name => return Err(host(format!("unknown NavMeshHit field {name}"))),
                    };
                    result.fields.insert(field, value);
                }
                put(vm, &a[1], Value::Struct(result))?;
                Ok(Some(Value::I32(i32::from(hit.is_some()))))
            },
        );
    }
    // ---- triangulation and edges over every registered surface ----
    fn triangulation(e: &Engine) -> R<(Vec<Vec3>, Vec<u32>, Vec<i32>)> {
        sync_scenes(e)?;
        let settings = data(e)?;
        let all = &settings.baked;
        let (mut v, mut i, mut a) = (Vec::new(), Vec::new(), Vec::new());
        for b in all.scenes.values().flatten().chain(all.entries.values().map(|r| &r.baked)) {
            let (bv, bi, ba) = b.surface.triangulation();
            let base = v.len() as u32;
            v.extend(bv.into_iter().map(|p| b.position + b.rotation * p));
            i.extend(bi.into_iter().map(|x| x + base));
            a.extend(ba);
        }
        Ok((v, i, a))
    }
    fn triangulation_value(e: &Engine, vm: &mut Runtime) -> R<Value> {
        let (v, i, a) = triangulation(e)?;
        let layout = e.layouts.get(vm, "UnityEngine.AI.NavMeshTriangulation")?;
        let Value::Struct(mut s) = vm.default_value(&layout.ty)? else { return Err(host("NavMeshTriangulation layout")) };
        let v3 = e.managed_type(vm, "UnityEngine.Vector3")?;
        let mut verts = Vec::with_capacity(v.len());
        for p in v {
            verts.push(e.layouts.new_vec3(vm, p)?);
        }
        let int = vm.builtin("System.Int32");
        let verts = Value::Object(vm.new_array(v3, verts)?);
        let indices = Value::Object(vm.new_array(int.clone(), i.into_iter().map(|x| Value::I32(x as i32)).collect())?);
        let areas = Value::Object(vm.new_array(int, a.into_iter().map(Value::I32).collect())?);
        for f in layout.fields {
            let v = match vm.assembly(f.assembly)?.field(f.token)?.name.as_str() {
                "vertices" => verts.clone(),
                "indices" => indices.clone(),
                "areas" | "layers" => areas.clone(),
                _ => continue,
            };
            s.fields.insert(f, v);
        }
        Ok(Value::Struct(s))
    }
    on(vm, e, NAV, &["CalculateTriangulation_Injected"], 1, true, |e, vm, a| {
        let v = triangulation_value(e, vm)?;
        put(vm, &a[0], v)?;
        Ok(None)
    });
    on(vm, e, NAV, &["Triangulate"], 2, true, |e, vm, a| {
        let v = triangulation_value(e, vm)?;
        let vertices = super::super::extras::get_field(vm, &v, "vertices")?;
        let indices = super::super::extras::get_field(vm, &v, "indices")?;
        put(vm, &a[0], vertices)?;
        put(vm, &a[1], indices)?;
        Ok(None)
    });
    on(vm, e, NAV, &["TriangulateInternal"], 0, true, |e, vm, _| {
        let v = triangulation_value(e, vm)?;
        let ty = e.managed_type(vm, "UnityEngine.AI.NavMeshTriangulation")?;
        Ok(Some(vm.box_value(v, &ty)?))
    });
    for (name, filter) in [
        ("FindClosestEdge_Injected", false), ("INTERNAL_CALL_FindClosestEdge", false),
        ("FindClosestEdgeFilter_Injected", true), ("INTERNAL_CALL_FindClosestEdgeFilter", true),
    ] {
        on(vm, e, NAV, &[name], 3 + usize::from(filter), true, move |e, vm, a| {
            let at = e.layouts.vec3(vm, &a[0])?;
            let agent = if filter { Some(a[2].as_i32()?) } else { None };
            let areas = a[2 + usize::from(filter)].as_i32()? as u32;
            let (hit, found) = closest_edge_hit(e, vm, at, agent, areas)?;
            put(vm, &a[1], hit)?;
            Ok(Some(Value::I32(i32::from(found))))
        });
    }
    // ---- off-mesh links registered at runtime (kept, not traversed) ----
    on(vm, e, NAV, &["INTERNAL_CALL_AddLinkInternal", "AddLinkInternal_Injected"], 3, true, |e, vm, a| {
        let p = e.layouts.vec3(vm, &a[1])?;
        let q = e.layouts.quat(vm, &a[2])?;
        let link = crate::native::math::deref(vm, &a[0])?;
        let read = |vm: &mut Runtime, name: &str| super::super::physics::member(vm, &link, name);
        let (start, end) = (read(vm, "m_StartPosition")?, read(vm, "m_EndPosition")?);
        let (start, end) = (e.layouts.vec3(vm, &start)?, e.layouts.vec3(vm, &end)?);
        let width = f32_arg(&read(vm, "m_Width")?)?;
        static NEXT: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(1);
        let handle = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        links()?.insert(handle, Link { start: p + q * start, end: p + q * end, width, owner: 0 });
        Ok(Some(Value::I32(handle)))
    });
    on(vm, e, NAV, &["RemoveLinkInternal"], 1, true, |_, _, a| { links()?.remove(&a[0].as_i32()?); Ok(None) });
    on(vm, e, NAV, &["IsValidLinkHandle"], 1, true, |_, _, a| Ok(Some(Value::I32(i32::from(links()?.contains_key(&a[0].as_i32()?))))));
    on(vm, e, NAV, &["InternalSetLinkOwner"], 2, true, |_, _, a| {
        let owner = a[1].as_i32()?;
        Ok(Some(Value::I32(i32::from(links()?.get_mut(&a[0].as_i32()?).map(|l| l.owner = owner).is_some()))))
    });
    on(vm, e, NAV, &["InternalGetLinkOwner"], 1, true, |e, _, a| {
        let owner = links()?.get(&a[0].as_i32()?).map(|l| l.owner);
        Ok(Some(e.world()?.wrapper_opt(owner)))
    });
    for ty in ["UnityEngine.AI.NavMeshBuildSource"] {
        for is_static in [true, false] {
            on(vm, e, ty, &["InternalGetComponent", "InternalGetObject"], 1, is_static, move |e, _, a| {
                let id = a[usize::from(!is_static)].as_i32()?;
                let w = e.world()?;
                Ok(Some(w.wrapper_opt(w.objects.contains_key(&id).then_some(id))))
            });
        }
    }
    for is_static in [true, false] {
        on(vm, e, "UnityEngine.AI.OffMeshLinkData", &["GetOffMeshLinkInternal"], 1, is_static, move |e, _, a| {
            let id = a[usize::from(!is_static)].as_i32()?;
            let w = e.world()?;
            Ok(Some(w.wrapper_opt(w.objects.contains_key(&id).then_some(id))))
        });
    }
    // Link endpoints are read from the transforms when queried.
    on(vm, e, "UnityEngine.AI.OffMeshLink", &["UpdatePositions"], 0, false, |_, _, _| Ok(None));
}

struct Link {
    start: Vec3,
    end: Vec3,
    width: f32,
    owner: i32,
}

fn links() -> R<std::sync::MutexGuard<'static, BTreeMap<i32, Link>>> {
    static L: std::sync::OnceLock<std::sync::Mutex<BTreeMap<i32, Link>>> = std::sync::OnceLock::new();
    L.get_or_init(Default::default).lock().map_err(|_| host("NavMesh link lock"))
}

/// NavMeshHit of the closest boundary edge to `at` (of `agent` when given).
pub(super) fn closest_edge_hit(e: &Engine, vm: &mut Runtime, at: Vec3, agent: Option<i32>, areas: u32) -> R<(Value, bool)> {
    sync_scenes(e)?;
    let found = {
        let settings = data(e)?;
        let all = &settings.baked;
        all.scenes.values().flatten().chain(all.entries.values().map(|r| &r.baked))
            .filter(|b| agent.is_none_or(|t| b.agent == t))
            .filter_map(|b| {
                let inv = b.rotation.conjugate();
                let (o, q, n, m) = b.surface.closest_edge(inv * (at - b.position), areas)?;
                Some((b.position + b.rotation * o, b.position + b.rotation * q, b.rotation * n, m))
            })
            .min_by(|x, y| x.0.distance_squared(at).total_cmp(&y.0.distance_squared(at)))
    };
    let layout = e.layouts.get(vm, "UnityEngine.AI.NavMeshHit")?;
    let Value::Struct(mut result) = vm.default_value(&layout.ty)? else { return Err(host("expected NavMeshHit")) };
    let (pos, normal, dist, mask) = match found {
        Some((o, q, n, m)) => (q, n, o.distance(q), m),
        None => (Vec3::splat(f32::INFINITY), Vec3::ZERO, f32::INFINITY, 0),
    };
    let (pv, nv) = (e.layouts.new_vec3(vm, pos)?, e.layouts.new_vec3(vm, normal)?);
    for field in layout.fields {
        let value = match vm.assembly(field.assembly)?.field(field.token)?.name.as_str() {
            "m_Position" => pv.clone(),
            "m_Normal" => nv.clone(),
            "m_Distance" => Value::F32(dist),
            "m_Mask" => Value::I32(mask as i32),
            "m_Hit" => Value::I32(i32::from(found.is_some())),
            _ => continue,
        };
        result.fields.insert(field, value);
    }
    Ok((Value::Struct(result), found.is_some()))
}
