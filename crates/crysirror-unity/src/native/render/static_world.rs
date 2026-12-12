// SPDX-License-Identifier: MPL-2.0
//! Translate scene MeshFilter/MeshRenderer pairs to retained, depth-tested
//! World entities. A WorldView layer places the selected camera between its
//! clear and subsequent camera/UI draws.
mod model;
pub(crate) mod programs;
mod skin;
pub(crate) use skin::bake_mesh;
#[cfg(test)]
mod tests;

use super::super::{
    Engine,
    bind::{camera, material, mesh, props, renderer},
    loader::ASSET_SCENE,
    world::Kind,
};
use crate::{gltf, world6::UnityMaterial};
use anyhow::{Context, Result};
use crysirror_core::{path::VfsPath, service::HostServices, state::ClientId};
use crysirror_dotnet::clr::Runtime;
use crysirror_scene::{
    components::{AnimationState, ShadowCasting},
    model::Camera,
    world::Transform,
};
use glam::{EulerRot, Mat4, Vec2, Vec3};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap};

#[derive(Clone, PartialEq)]
struct Geometry {
    mesh: i32,
    revision: u64,
    batch: Option<(usize, usize)>,
    materials: Vec<Option<UnityMaterial>>,
    rig: Option<skin::Rig>,
    textures: Vec<(i32, Option<u64>)>,
    // Nonuniformly scaled, rotated ancestors can introduce shear which
    // World TRS cannot express. Bake only the residual into local vertices.
    residual: Mat4,
}

#[derive(Clone)]
struct Retained {
    geometry: Geometry,
    transform: Transform,
    asset: Option<VfsPath>,
    animation: Option<AnimationState>,
    casting: ShadowCasting,
    /// A program-drawn renderer's material instances and property blocks,
    /// which its shadow-only PBR form was built from.
    program_materials: Option<ProgramMaterials>,
}

type ProgramMaterials = Vec<Option<(std::sync::Arc<crate::native::gfx::MaterialData>, Option<std::sync::Arc<crate::native::gfx::MaterialData>>)>>;

fn same_materials(a: &ProgramMaterials, b: &ProgramMaterials) -> bool {
    use std::sync::Arc;
    a.len() == b.len()
        && a.iter().zip(b).all(|(x, y)| match (x, y) {
            (None, None) => true,
            (Some((m, k)), Some((n, l))) => Arc::ptr_eq(m, n) && k.as_ref().map(Arc::as_ptr) == l.as_ref().map(Arc::as_ptr),
            _ => false,
        })
}

/// A presented ParticleSystem: its engine VFX entity state.
#[derive(Clone)]
struct RetainedParticles {
    transform: Value,
    system: crysirror_vfx::SystemSpec,
}

/// Inputs of one particle conversion; equal keys reuse the conversion.
#[derive(Clone, PartialEq)]
struct ParticleKey {
    system_rev: u64,
    renderer_rev: u64,
    values_rev: u64,
    materials: Vec<Option<i32>>,
    world: [f32; 16],
    emitting: bool,
    paused: bool,
    restarts: u64,
    time: Option<u32>,
    /// Revision of script-set particles (`SetParticles`), if any.
    explicit: Option<u64>,
    /// Scripted `Emit` total.
    emitted: u64,
}

#[derive(Default)]
pub(crate) struct Presentation {
    retained: BTreeMap<i32, Retained>,
    /// Encoded renderer texture images, kept across passes (bounded).
    encoded: model::EncodedImages,
    particles: BTreeMap<i32, RetainedParticles>,
    particle_cache: BTreeMap<i32, (ParticleKey, Option<RetainedParticles>)>,
    programs: programs::Programs,
    /// Program-drawn submeshes by world entity id.
    program_entities: BTreeMap<u32, crysirror_scene::program::ProgramSpec>,
    camera: Option<Camera>,
    environment: Option<Value>,
    warnings: BTreeSet<String>,
}

pub(crate) struct ViewLayer {
    pub order: usize,
    pub camera: i32,
    pub rect: [f32; 4],
    pub renderers: usize,
    pub skins: usize,
}

fn x_mirror(v: Vec3) -> [f32; 3] {
    gltf::mirror_point(v.to_array())
}

fn camera_data(view: &camera::View) -> Option<Camera> {
    let p = view.projection;
    // Perspective and orthographic projections in the adapter are OpenGL
    // style. Reject off-axis/oblique custom matrices until World can carry them.
    let ortho = p.w_axis.w == 1.0;
    if p.x_axis.x <= 0.
        || p.y_axis.y <= 0.
        || p.x_axis.y != 0.
        || p.x_axis.z != 0.
        || p.x_axis.w != 0.
        || p.y_axis.x != 0.
        || p.y_axis.z != 0.
        || p.y_axis.w != 0.
        || p.z_axis.x != 0.
        || p.z_axis.y != 0.
        || (!ortho
            && (p.z_axis.w != -1. || p.w_axis.w != 0. || p.w_axis.x != 0. || p.w_axis.y != 0.))
        || (ortho && p.z_axis.w != 0.)
    {
        return None;
    }
    let (mut near, mut far, orthographic) = if ortho {
        (
            (p.w_axis.z + 1.) / p.z_axis.z,
            (p.w_axis.z - 1.) / p.z_axis.z,
            Some([
                (-1. - p.w_axis.x) / p.x_axis.x,
                (1. - p.w_axis.x) / p.x_axis.x,
                (1. - p.w_axis.y) / p.y_axis.y,
                (-1. - p.w_axis.y) / p.y_axis.y,
            ]),
        )
    } else {
        (
            p.w_axis.z / (p.z_axis.z - 1.),
            p.w_axis.z / (p.z_axis.z + 1.),
            None,
        )
    };
    let inverse = view.world_to_camera.inverse();
    let mut pos = inverse.transform_point3(Vec3::ZERO);
    let mut target_pos = inverse.transform_point3(Vec3::NEG_Z);
    // Unity allows orthographic cameras with near <= 0 (common in 2D setups).
    // Shifting eye and target backward along -forward by `shift` with
    // near' = near + shift and far' = far + shift preserves the exact
    // orthographic frustum and depth mapping while keeping near > 0 for
    // CrySirror's scene camera contract.
    if ortho && near <= 0.0 && far > near {
        let shift = 1.0 - near;
        let forward = (target_pos - pos).normalize_or(Vec3::Z);
        pos -= forward * shift;
        target_pos -= forward * shift;
        near += shift;
        far += shift;
    }
    Some(Camera {
        eye: x_mirror(pos),
        target: x_mirror(target_pos),
        up: x_mirror(inverse.transform_vector3(Vec3::Y).normalize()),
        fov_y_degrees: if ortho {
            60.
        } else {
            (2. * (1. / p.y_axis.y).atan()).to_degrees()
        },
        near,
        far,
        orthographic,
    })
}

fn split_transform(matrix: Mat4) -> Option<(Transform, Mat4)> {
    if !matrix.is_finite() || matrix.determinant().abs() < 1e-12 {
        return None;
    }
    let m = Mat4::from_cols_array(&gltf::mirror_matrix(matrix.to_cols_array()));
    let (scale, rotation, pos) = m.to_scale_rotation_translation();
    let (x, y, z) = rotation.normalize().to_euler(EulerRot::XYZ);
    let t = Transform {
        translation: pos.to_array(),
        rotation_degrees: [x, y, z].map(f32::to_degrees),
        scale: scale.to_array(),
    };
    let residual = t.matrix().inverse() * m;
    let residual = if residual.abs_diff_eq(Mat4::IDENTITY, 1e-5) {
        Mat4::IDENTITY
    } else {
        Mat4::from_cols_array(&gltf::mirror_matrix(residual.to_cols_array()))
    };
    Some((t, residual))
}

pub(super) fn mask_value(f: &crate::managed::Fields, name: &str) -> u32 {
    f.fields(name)
        .and_then(|s| s.int("m_Bits"))
        .or_else(|| f.int(name))
        .unwrap_or(-1) as u32
}

pub(super) fn layer_matches(mask: u32, layer: i32) -> bool {
    u32::try_from(layer)
        .ok()
        .and_then(|l| 1u32.checked_shl(l))
        .is_some_and(|b| b & mask != 0)
}

/// Scene directional light and ambient settings used by the PBR world.
fn environment(e: &Engine) -> Result<Value> {
    let w = e.world()?;
    let mut strongest = 0.;
    let mut sun = Value::Null;
    for &id in &w.order {
        let Some(o) = w.objects.get(&id) else {
            continue;
        };
        let Kind::Component(c) = &o.kind else {
            continue;
        };
        if o.class != 108
            || !c.enabled
            || !w.active_in_hierarchy(c.go)
            || w.go(c.go)?.scene == ASSET_SCENE
            || c.fields.int("m_Type") != Some(1)
        {
            continue;
        }
        let intensity = c.fields.float("m_Intensity").unwrap_or(1.) as f32;
        if intensity <= strongest {
            continue;
        }
        let color = props::floats(c.fields.get("m_Color"), 3).unwrap_or_else(|| vec![1.; 3]);
        let dir = w.world_rotation(w.transform_of(c.go)?)? * Vec3::Z;
        let shadows = c.fields.fields("m_Shadows");
        sun = json!({"direction":x_mirror(dir),"color":[color[0],color[1],color[2]],"intensity":intensity,
            "shadows":shadows.is_some_and(|s|s.int("m_Type").unwrap_or(0)!=0),
            "shadow_strength":shadows.and_then(|s|s.float("m_Strength")).unwrap_or(1.).clamp(0.,1.)});
        strongest = intensity;
    }
    drop(w);
    let (settings, source) =
        crate::native::bind::auto::static_fields(e, "UnityEngine.RenderSettings")?;
    let ambient =
        source.map(|_| crate::world6::RenderSettings6::decode(&settings).ambient_linear());
    Ok(
        json!({"sun":sun,"ambient":ambient,"show_sky":false,"bloom":0.0,"tonemap":"none","temporal_aa":false,"ambient_occlusion":0.0}),
    )
}

pub(super) fn candidates(e: &Engine) -> Result<Vec<(i32, i32)>> {
    let w = e.world()?;
    let mut out = Vec::new();
    for &id in &w.order {
        let Some(o) = w.objects.get(&id) else {
            continue;
        };
        let Kind::Component(c) = &o.kind else {
            continue;
        };
        if !matches!(o.class, 23 | renderer::CLASS_SKINNED_MESH_RENDERER)
            || !c.fields.bool("m_Enabled").unwrap_or(c.enabled)
            || !w.active_in_hierarchy(c.go)
            || c.fields.bool("m_ForceRenderingOff") == Some(true)
        {
            continue;
        }
        let go = w.go(c.go)?;
        if go.scene != ASSET_SCENE {
            out.push((id, go.layer));
        }
    }
    Ok(out)
}

/// Active ParticleSystems (class 198) with an enabled ParticleSystemRenderer
/// (199) on the same GameObject: (system, renderer, layer).
/// The enabled ParticleSystemRenderer beside ParticleSystem `ps`.
fn particle_renderer(e: &Engine, ps: i32) -> Result<Option<i32>> {
    let w = e.world()?;
    let go = w.go(w.owner(ps)?)?;
    Ok(go.components.iter().copied().find(|r| {
        w.objects.get(r).is_some_and(|o| {
            o.class == crate::particles::PARTICLE_SYSTEM_RENDERER
                && matches!(&o.kind, Kind::Component(rc) if rc.fields.bool("m_Enabled").unwrap_or(rc.enabled))
        })
    }))
}

/// Enabled SubModule entries of `ps`: (child system, type, probability).
pub(crate) fn sub_emitters(e: &Engine, vm: &mut Runtime, ps: i32) -> Result<Vec<(i32, i64, f32)>> {
    let (entries, file) = props::with_fields(e, ps, |f,file| {
        let entries = f.fields("SubModule").filter(|m| m.bool("enabled").unwrap_or(false))
            .and_then(|m| m.array("subEmitters")).unwrap_or_default().to_vec();
        (entries,file)
    })?;
    let mut out = Vec::with_capacity(entries.len());
    for entry in entries {
        let crate::managed::Value::Struct(entry) = entry else { continue };
        let Some(p) = entry.pptr("emitter") else { continue };
        if p.path_id == 0 {
            continue;
        }
        let child = if p.file_id == props::INSTANCE_FILE {
            Some(p.path_id as i32)
        } else if let Some(file) = file {
            let v = crate::native::loader::load_pptr(e, vm, file, p)?;
            e.world()?.try_id(&v)
        } else {
            None
        };
        if let Some(child) = child
            && child != ps
        {
            let probability = entry.float("emitProbability").unwrap_or(1.0) as f32;
            out.push((child, entry.int("type").unwrap_or(0), probability.clamp(0., 1.)));
        }
    }
    Ok(out)
}

fn particle_candidates(e: &Engine) -> Result<Vec<(i32, i32, i32)>> {
    let w = e.world()?;
    let mut out = Vec::new();
    for &id in &w.order {
        let Some(o) = w.objects.get(&id) else { continue };
        let Kind::Component(c) = &o.kind else { continue };
        if o.class != crate::particles::PARTICLE_SYSTEM || !w.active_in_hierarchy(c.go) {
            continue;
        }
        let go = w.go(c.go)?;
        if go.scene == ASSET_SCENE {
            continue;
        }
        let renderer = go.components.iter().copied().find(|r| {
            w.objects.get(r).is_some_and(|o| {
                o.class == crate::particles::PARTICLE_SYSTEM_RENDERER
                    && matches!(&o.kind, Kind::Component(rc) if rc.fields.bool("m_Enabled").unwrap_or(rc.enabled))
            })
        });
        if let Some(r) = renderer {
            out.push((id, r, go.layer));
        }
    }
    Ok(out)
}

/// Legacy particle emitters (EllipsoidParticleEmitter, MeshParticleEmitter)
/// of active scene objects with their layers.
fn legacy_candidates(e: &Engine) -> Result<Vec<(i32, i32)>> {
    use crate::native::bind::particles::legacy;
    let w = e.world()?;
    let mut out = Vec::new();
    for &id in &w.order {
        let Some(o) = w.objects.get(&id) else { continue };
        let Kind::Component(c) = &o.kind else { continue };
        if !legacy::is_emitter(o.class) || !w.active_in_hierarchy(c.go) {
            continue;
        }
        let go = w.go(c.go)?;
        if go.scene != ASSET_SCENE {
            out.push((id, go.layer));
        }
    }
    Ok(out)
}

fn texture_revisions(
    e: &Engine,
    materials: &[Option<UnityMaterial>],
) -> Result<Vec<(i32, Option<u64>)>> {
    let gfx = e.gfx()?;
    let ids = materials
        .iter()
        .flatten()
        .flat_map(|m| m.textures.values().map(|t| t.texture.path_id as i32))
        .collect::<BTreeSet<_>>();
    Ok(ids
        .into_iter()
        .map(|id| (id, gfx.textures.get(&id).map(|p| p.revision)))
        .collect())
}

impl Presentation {
    pub(in crate::native) fn encoded_bytes(&self) -> usize {
        self.encoded.values().map(|png| png.capacity()).sum()
    }

    /// The VFX entity of one ParticleSystem: serialized modules with script
    /// edits, the renderer's material and texture, playback and transform.
    fn particle_entry(
        &mut self,
        e: &Engine,
        vm: &mut Runtime,
        host: &mut dyn HostServices,
        client: ClientId,
        ps: i32,
        renderer_id: i32,
    ) -> Result<Option<RetainedParticles>> {
        let playback = crate::native::bind::particles::presented(e, ps)?;
        let mut key = {
            let w = e.world()?;
            let go = w.owner(ps)?;
            ParticleKey {
                system_rev: w.obj(ps)?.rev,
                renderer_rev: w.obj(renderer_id)?.rev,
                values_rev: crate::native::bind::particles::values_revision(e)?,
                materials: Vec::new(),
                world: w.world_matrix(w.transform_of(go)?)?.to_cols_array(),
                emitting: playback.emitting,
                paused: playback.paused,
                restarts: playback.restarts,
                time: None,
                explicit: None,
                emitted: crate::native::bind::particles::emitted(e, ps)?,
            }
        };
        let explicit = crate::native::bind::particles::explicit(e, ps)?;
        key.explicit = explicit.as_ref().map(|(revision, _)| *revision);
        key.materials = renderer::shared_materials(e, vm, renderer_id)?;
        if let Some((cached, entry)) = self.particle_cache.get(&ps) {
            let mut probe = key.clone();
            // A time-dependent conversion is redone at 1/256 time steps.
            probe.time = cached.time.map(|_| (playback.time * 256.0) as u32);
            if *cached == probe {
                return Ok(entry.clone());
            }
        }
        let entry = self.convert_particles(e, vm, host, client, ps, renderer_id, &playback)?;
        let dependent = entry.as_ref().is_some_and(|(_, d)| *d);
        key.time = dependent.then(|| (playback.time * 256.0) as u32);
        let mut entry = entry.map(|(r, _)| r);
        if let Some(main) = entry.as_mut().and_then(|r| r.system.emitters.first_mut()) {
            main.emitted = key.emitted;
        }
        if let (Some(entry), Some((_, list))) = (&mut entry, explicit)
            && let Some(main) = entry.system.emitters.first_mut()
            && main.target == crysirror_vfx::SimulationTarget::Cpu
        {
            main.capacity = main.capacity.max(list.len() as u32);
            main.explicit = Some(list);
        }
        self.particle_cache.insert(ps, (key, entry.clone()));
        Ok(entry)
    }

    /// The VFX entity of a legacy emitter: its simulated particles as the
    /// explicit particles of one CPU emitter, drawn by its ParticleRenderer.
    fn legacy_entry(&mut self, e: &Engine, vm: &mut Runtime, host: &mut dyn HostServices, client: ClientId, id: i32) -> Result<Option<RetainedParticles>> {
        use crate::native::bind::particles::legacy;
        use crate::gltf::{mirror_point, mirror_quat};
        let Some(frame) = legacy::frame(e, vm, id)? else { return Ok(None) };
        let name = {
            let w = e.world()?;
            super::super::world::entity_label(&w.obj(w.owner(id)?)?.name, id)
        };
        let Some(material) = model::materials(e, vm, frame.renderer)?.into_iter().next().flatten() else {
            self.warn_once(e, format!("ParticleRenderer {} {name}: no material", frame.renderer));
            return Ok(None);
        };
        let Some((blend, tint, soft, _)) = crate::particles::shader_blend(&material) else {
            self.warn_once(e, format!("ParticleRenderer {} {name}: particle shader {} is not converted", frame.renderer, material.shader));
            return Ok(None);
        };
        let texture = match material.texture("_MainTex") {
            Some(t) => crate::native::session::texture_path(e, host, client, t.texture.path_id as i32)?,
            None => None,
        };
        let (facing, columns, rows, frames, fps) = legacy::render_mode(&frame.renderer_fields, frame.mean_energy);
        let mut particles = frame.particles;
        for p in &mut particles {
            p.color = [0, 1, 2, 3].map(|i| (p.color[i] * tint[i]).clamp(0., 64.));
            p.color[3] = p.color[3].min(1.);
        }
        let emitter = crysirror_vfx::EmitterSpec {
            id: "legacy".into(),
            space: if frame.world_space { crysirror_vfx::SimulationSpace::World } else { crysirror_vfx::SimulationSpace::Local },
            capacity: (particles.len() as u32).max(1),
            seed: 1,
            spawn: crysirror_vfx::SpawnSpec { rate: 0.0.into(), looping: false, burst_looping: false, auto_start: false, ..Default::default() },
            render: crysirror_vfx::RenderSpec::Sprite { texture, columns, rows, frames, fps, soft_distance: if soft { 0.5 } else { 0. }, triplanar_coverage: None, blend, facing },
            explicit: Some(particles),
            ..Default::default()
        };
        let system = crysirror_vfx::SystemSpec { emitters: vec![emitter], revision: 0, enabled: true, ..Default::default() };
        let (_, rot, pos) = if frame.world_space { (Vec3::ONE, glam::Quat::IDENTITY, Vec3::ZERO) } else { frame.world.to_scale_rotation_translation() };
        let q = glam::Quat::from_array(mirror_quat(rot.to_array())).normalize();
        let (x, y, z) = q.to_euler(EulerRot::XYZ);
        let transform = json!({"translation": mirror_point(pos.to_array()), "rotation_degrees": [x.to_degrees(), y.to_degrees(), z.to_degrees()], "scale": [1.0, 1.0, 1.0]});
        Ok(Some(RetainedParticles { transform, system }))
    }

    fn convert_particles(
        &mut self,
        e: &Engine,
        vm: &mut Runtime,
        host: &mut dyn HostServices,
        client: ClientId,
        ps: i32,
        renderer_id: i32,
        playback: &crate::native::bind::particles::Presented,
    ) -> Result<Option<(RetainedParticles, bool)>> {
        use crate::gltf::{mirror_point, mirror_quat};
        let fields = crate::native::bind::particles::effective_fields(e, vm, ps)?;
        let (renderer_fields, _) = props::component_fields(e, renderer_id)?;
        let (world, name) = {
            let w = e.world()?;
            let go = w.owner(ps)?;
            (w.world_matrix(w.transform_of(go)?)?, super::super::world::entity_label(&w.obj(go)?.name, ps))
        };
        let material = model::materials(e, vm, renderer_id)?.into_iter().next().flatten();
        let seed = (ps as u32).wrapping_mul(0x9e37_79b9) | 1;
        let mut import = match crate::particles::convert(&fields, Some(&renderer_fields), world, material.as_ref(), seed, playback.time) {
            Ok(i) => i,
            Err(err) => {
                self.warn_once(e, format!("ParticleSystem {ps} {name}: {err:#}"));
                return Ok(None);
            }
        };
        if !import.notes.is_empty() {
            self.warn_once(e, format!("ParticleSystem {ps} {name}: {}", import.notes.join("; ")));
        }
        if let Some(t) = import.texture
            && let Some(path) = crate::native::session::texture_path(e, host, client, t.path_id as i32)?
        {
            for emitter in &mut import.system.emitters {
                if let crysirror_vfx::RenderSpec::Sprite { texture, .. } = &mut emitter.render {
                    *texture = Some(path.clone());
                }
            }
        }
        self.attach_sub_emitters(e, vm, host, client, ps, &mut import)?;
        import.system.revision = playback.restarts;
        import.system.enabled = playback.emitting;
        import.system.paused = playback.paused;
        let q = glam::Quat::from_array(mirror_quat(import.rotation)).normalize();
        let engine = glam::Mat4::from_rotation_translation(q, glam::Vec3::from(mirror_point(import.position)));
        let local = import.system.emitters.first().is_some_and(|m| m.space == crysirror_vfx::SimulationSpace::Local);
        crate::native::bind::particles::publish(e, ps, &import.system, engine, world, local)?;
        let (x, y, z) = q.to_euler(EulerRot::XYZ);
        let transform = json!({"translation": mirror_point(import.position), "rotation_degrees": [x.to_degrees(), y.to_degrees(), z.to_degrees()], "scale": [1.0, 1.0, 1.0]});
        Ok(Some((RetainedParticles { transform, system: import.system }, import.time_dependent)))
    }

    /// SubModule children become emitters of the parent system, spawned by
    /// parent particle events at the parent particle. Birth, collision and
    /// death are converted; a birth child spawns its burst once at the birth
    /// (Unity keeps a birth child emitting over the parent's life), and
    /// trigger/manual children are reported. Each child spawns its total
    /// burst count (one without bursts) in the parent's emission frame.
    fn attach_sub_emitters(&mut self, e: &Engine, vm: &mut Runtime, host: &mut dyn HostServices, client: ClientId, ps: i32, import: &mut crate::particles::ParticleImport) -> Result<()> {
        let refs = sub_emitters(e, vm, ps)?;
        if refs.is_empty() || import.system.emitters.len() != 1 {
            return Ok(());
        }
        for (index, (child, kind, probability)) in refs.into_iter().enumerate() {
            let event = match kind {
                0 => crysirror_vfx::EventKind::Birth,
                1 => crysirror_vfx::EventKind::Collision,
                2 => crysirror_vfx::EventKind::Death,
                _ => {
                    self.warn_once(e, format!("ParticleSystem {ps}: sub-emitter type {kind} is not converted"));
                    continue;
                }
            };
            let Some(renderer_id) = particle_renderer(e, child)? else { continue };
            let fields = crate::native::bind::particles::effective_fields(e, vm, child)?;
            let (renderer_fields, _) = props::component_fields(e, renderer_id)?;
            let world = {
                let w = e.world()?;
                w.world_matrix(w.transform_of(w.owner(child)?)?)?
            };
            let material = model::materials(e, vm, renderer_id)?.into_iter().next().flatten();
            let seed = (child as u32).wrapping_mul(0x9e37_79b9) | 1;
            let mut sub = match crate::particles::convert(&fields, Some(&renderer_fields), world, material.as_ref(), seed, 0.) {
                Ok(i) => i,
                Err(err) => {
                    self.warn_once(e, format!("ParticleSystem {ps} sub-emitter {child}: {err:#}"));
                    continue;
                }
            };
            let Some(mut emitter) = sub.system.emitters.pop() else { continue };
            if let Some(t) = sub.texture
                && let Some(path) = crate::native::session::texture_path(e, host, client, t.path_id as i32)?
                && let crysirror_vfx::RenderSpec::Sprite { texture, .. } = &mut emitter.render
            {
                *texture = Some(path);
            }
            let count = emitter.spawn.bursts.iter().map(|b| b.count).sum::<u32>().max(1);
            emitter.id = format!("sub{index}");
            emitter.spawn.rate = 0.0.into();
            emitter.spawn.bursts.clear();
            emitter.spawn.looping = true;
            emitter.spawn.auto_start = true;
            let parent_capacity = import.system.emitters[0].capacity;
            emitter.capacity = emitter.capacity.max(count.saturating_mul(parent_capacity).min(16_384));
            import.system.emitters[0].events.push(crysirror_vfx::EventHandler { event, emitter: emitter.id.clone(), count, inherit_velocity: 0., probability });
            import.system.emitters.push(emitter);
        }
        Ok(())
    }

    fn warn_once(&mut self, e: &Engine, message: String) {
        if self.warnings.len() < 1024 && self.warnings.insert(message.clone()) {
            e.warn(message);
        }
    }

    pub fn sync(
        &mut self,
        e: &Engine,
        vm: &mut Runtime,
        host: &mut dyn HostServices,
        client: ClientId,
        screen: Vec2,
    ) -> Result<Option<ViewLayer>> {
        let renderers = candidates(e)?;
        let mut systems = particle_candidates(e)?;
        // Sub-emitter children are drawn as emitters of their parents.
        let mut children = BTreeSet::new();
        for &(ps, _, _) in &systems {
            children.extend(sub_emitters(e, vm, ps)?.into_iter().map(|(child, _, _)| child));
        }
        systems.retain(|(ps, _, _)| !children.contains(ps));
        let legacy = legacy_candidates(e)?;
        let mut chosen = None;
        if !renderers.is_empty() || !systems.is_empty() || !legacy.is_empty() {
            for (order, cam) in camera::cameras(e)?.into_iter().enumerate().rev() {
                let (f, _) = props::component_fields(e, cam)?;
                let mask = mask_value(&f, "m_CullingMask");
                if !(renderers.iter().any(|&(_, layer)| layer_matches(mask, layer))
                    || systems.iter().any(|&(_, _, layer)| layer_matches(mask, layer))
                    || legacy.iter().any(|&(_, layer)| layer_matches(mask, layer)))
                    || !super::screen_camera(&f)
                {
                    continue;
                }
                let view = camera::view(e, cam)?;
                let [x, y, width, height] = view.pixel;
                if !(width > 0. && height > 0.) {
                    continue;
                }
                if let Some(camera) = camera_data(&view) {
                    chosen = Some((
                        camera,
                        mask,
                        ViewLayer {
                            order,
                            camera: cam,
                            rect: [x, screen.y - y - height, width, height],
                            renderers: 0,
                            skins: 0,
                        },
                    ));
                    break;
                }
            }
        }
        let mut uploads = Vec::new();
        // Image URIs registered with the host in this pass.
        let mut image_uris: HashMap<(usize, usize), String> = HashMap::new();
        if self.encoded.values().map(|png| png.len()).sum::<usize>() > 256 << 20 {
            self.encoded.clear();
        }
        let mut released = Vec::new();
        let mut next = BTreeMap::new();
        let mut next_particles = BTreeMap::new();
        let mut next_programs = BTreeMap::new();
        let program_mode = std::env::var_os("CRYSIRROR_UNITY_PROGRAMS").is_some();
        self.programs.begin_frame();
        let mut ops = Vec::new();
        let mut env = None;
        let prepared: Result<()> = (|| {
            if let Some((camera, mask, view)) = &mut chosen {
                let frame = if program_mode { Some(programs::Frame::new(e, view.camera, [screen.x, screen.y])?) } else { None };
                for (id, layer) in renderers {
                    if !layer_matches(*mask, layer) {
                        continue;
                    }
                    let Some(mid) = renderer::renderer_mesh(e, vm, id)? else {
                        continue;
                    };
                    let (fields, file) = props::component_fields(e, id)?;
                    let batch = fields.fields("m_StaticBatchInfo").and_then(|s| {
                        let n = usize::try_from(s.int("subMeshCount")?).ok()?;
                        (n > 0).then_some((usize::try_from(s.int("firstSubMesh")?).ok()?, n))
                    });
                    // A simulated Cloth replaces the skinned mesh with its
                    // renderer-local result.
                    let cloth = crate::native::bind::cloth::render_mesh(e, id)?;
                    let (mut matrix, name, skinned) = {
                        let w = e.world()?;
                        let go = w.owner(id)?;
                        let m = if batch.is_some() {
                            Mat4::IDENTITY
                        } else {
                            w.world_matrix(w.transform_of(go)?)?
                        };
                        (
                            m,
                            super::super::world::entity_label(&w.obj(go)?.name, id),
                            w.obj(id)?.class == renderer::CLASS_SKINNED_MESH_RENDERER && cloth.is_none(),
                        )
                    };
                    let revision = match &cloth {
                        Some(c) => Some(c.revision),
                        None => e.gfx()?.meshes.get(&mid).map(|m| m.revision),
                    };
                    let revision = match revision {
                        Some(v) => v,
                        None => {
                            mesh::mesh(e, mid)?;
                            e.gfx()?
                                .meshes
                                .get(&mid)
                                .context("decoded mesh absent")?
                                .revision
                        }
                    };
                    let renderer_world = matrix;
                    let skin_data = if skinned { e.gfx()?.meshes.get(&mid).and_then(|m| m.skin.clone()) } else { None };
                    let (rig, animation) = if skinned {
                        let Some(s) = skin_data.as_ref() else {
                            self.warn_once(e,format!("SkinnedMeshRenderer {id} {name}: mesh {mid} has no skin channels or blend shapes"));
                            continue;
                        };
                        let (rig, animation) = match skin::capture(e, vm, &fields, file, s) {
                            Ok(r) => r,
                            Err(err) => {
                                self.warn_once(
                                    e,
                                    format!("SkinnedMeshRenderer {id} {name}: {err:#}"),
                                );
                                continue;
                            }
                        };
                        if !rig.bones.is_empty() {
                            matrix = Mat4::IDENTITY;
                        }
                        (Some(rig), Some(animation))
                    } else {
                        (None, None)
                    };
                    // Renderer.shadowCastingMode (TwoSided only changes culling).
                    let mut casting = match fields.int("m_CastShadows").unwrap_or(1) {
                        0 => ShadowCasting::Off,
                        3 => ShadowCasting::Only,
                        _ => ShadowCasting::On,
                    };
                    let mut program_drawn = false;
                    let mut program_materials = None;
                    // Original shader programs for static meshes whose every
                    // submesh has a translated pass. A shadow-casting one
                    // keeps its PBR form as a shadow-only caster.
                    if let Some(frame) = frame.as_ref().filter(|_| casting.visible() && cloth.is_none()) {
                        // A skinned renderer deforms into its root bone's space
                        // (the renderer's own without bones).
                        let deformation = match (&rig, &skin_data) {
                            (Some(rig), Some(k)) => {
                                let made = (|| -> Result<(programs::Deformation, Mat4)> {
                                    let root = match props::object_id(e, vm, id, "m_RootBone")? {
                                        Some(r) if !rig.bones.is_empty() => e.world()?.world_matrix(r)?,
                                        _ => renderer_world,
                                    };
                                    let frames = skin::frame_weights(&k.shapes, &props::floats(fields.get("m_BlendShapeWeights"), 0).unwrap_or_default())?;
                                    let palette = if rig.bones.is_empty() { Vec::new() } else { skin::palette(e, rig, k, root)? };
                                    Ok((programs::Deformation { palette, frames }, root))
                                })();
                                match made {
                                    Ok(d) => Some(d),
                                    Err(err) => {
                                        self.warn_once(e, format!("renderer {id} {name}: program deformation: {err:#}"));
                                        None
                                    }
                                }
                            }
                            _ => None,
                        };
                        let program_ready = !skinned || deformation.is_some();
                        let object = deformation.as_ref().map_or(matrix, |(_, root)| *root);
                        let ids = if program_ready { renderer::shared_materials(e, vm, id)? } else { Vec::new() };
                        let count = mesh::mesh(e, mid)?.submeshes.len();
                        let subs: Vec<usize> = match batch {
                            Some((first, n)) => (first..first + n).collect(),
                            None => (0..count).collect(),
                        };
                        let mut specs = Vec::new();
                        for (k, &s) in subs.iter().enumerate() {
                            let Some(mat) = ids.get(k).or(ids.last()).copied().flatten() else { break };
                            match programs::draw(&mut self.programs, e, vm, host, client, frame, mid, s, mat, object, deformation.as_ref().map(|(d, _)| d), fields.bool("m_ReceiveShadows").unwrap_or(true), (id, k)) {
                                Ok(Some(spec)) => specs.push((k, spec)),
                                Ok(None) => break,
                                Err(err) => {
                                    self.warn_once(e, format!("renderer {id} {name}: program draw: {err:#}"));
                                    break;
                                }
                            }
                        }
                        if !specs.is_empty() && specs.len() == subs.len() {
                            for (k, spec) in specs {
                                let eid = 0x4000_0000u32 | ((id as u32 & 0x00ff_ffff) << 5) | (k as u32 & 31);
                                match self.program_entities.get(&eid) {
                                    None => ops.push(json!({"op":"spawn","entity":{"id":eid,"name":format!("{name}#{k}"),"geometry":serde_json::to_value(crysirror_scene::model::Geometry::Program(spec.clone()))?}})),
                                    Some(prev) if *prev != spec => ops.push(json!({"op":"set_program","id":eid,"program":spec})),
                                    Some(_) => {}
                                }
                                next_programs.insert(eid, spec);
                            }
                            view.renderers += 1;
                            if !casting.casts() {
                                continue;
                            }
                            casting = ShadowCasting::Only;
                            program_drawn = true;
                            let gfx = e.gfx()?;
                            let mut key = Vec::with_capacity(ids.len());
                            for (slot, m) in ids.iter().enumerate() {
                                key.push(match m {
                                    Some(m) => {
                                        let block = gfx.property_blocks.get(&(id, slot as i32)).or_else(|| gfx.property_blocks.get(&(id, -1))).cloned();
                                        Some((gfx.materials.get(m).cloned().context("program material not loaded")?, block))
                                    }
                                    None => None,
                                });
                            }
                            program_materials = Some(key);
                        }
                    }
                    let Some((transform, residual)) = split_transform(matrix) else {
                        continue;
                    };
                    let prev = self.retained.get(&id);
                    // A program-drawn renderer's shadow-only form is kept while
                    // its mesh, materials, blocks and texture pixels are unchanged.
                    let reuse = prev.filter(|p| {
                        p.geometry.mesh == mid
                            && p.geometry.revision == revision
                            && p.geometry.batch == batch
                            && p.geometry.rig == rig
                            && p.casting == casting
                            && matches!((&p.program_materials, &program_materials), (Some(a), Some(b)) if same_materials(a, b))
                            && texture_revisions(e, &p.geometry.materials).is_ok_and(|t| t == p.geometry.textures)
                    });
                    let mut geom = match reuse {
                        Some(p) => Geometry { residual, ..p.geometry.clone() },
                        None => {
                            let materials = model::materials(e, vm, id)?;
                            let textures = texture_revisions(e, &materials)?;
                            Geometry { mesh: mid, revision, batch, materials, rig, textures, residual }
                        }
                    };
                    let changed = prev.is_none_or(|p| p.geometry != geom);
                    let asset = if changed {
                        let decoded = match &cloth {
                            Some(c) => c.clone(),
                            None => mesh::mesh(e, mid)?,
                        };
                        let mut publish = |png: &[u8]| -> Result<String> {
                            let at = (png.as_ptr() as usize, png.len());
                            if let Some(uri) = image_uris.get(&at) {
                                return Ok(uri.clone());
                            }
                            let path = host.upload_model_image(client, png, "png")?;
                            let uri = path.relative().rsplit('/').next().unwrap_or_default().to_owned();
                            image_uris.insert(at, uri.clone());
                            Ok(uri)
                        };
                        let revision = |id| Ok(e.gfx()?.textures.get(&id).map_or(0, |p| p.revision));
                        let mut images = model::ModelImages {
                            encoded: &mut self.encoded, revision: Some(&revision), publish: Some(&mut publish),
                        };
                        let glb =
                            match model::build(&name, &decoded, &geom, animation.as_ref(), |tex| {
                                Ok(material::model_pixels(e, tex)?)
                            }, &mut images) {
                                Ok(glb) => glb,
                                Err(err) => {
                                    e.warn(format!("renderer {id} {name}: {err:#}"));
                                    None
                                }
                            };
                        geom.textures = texture_revisions(e, &geom.materials)?;
                        match glb {
                            Some(b) => {
                                let asset = host.upload_model(client, id as u32, &b)?;
                                uploads.push(asset.clone());
                                Some(asset)
                            }
                            None => None,
                        }
                    } else {
                        prev.and_then(|p| p.asset.clone())
                    };
                    if let Some(asset) = &asset {
                        if !program_drawn {
                            view.renderers += 1;
                            view.skins += usize::from(skinned);
                        }
                        if prev.and_then(|p| p.asset.as_ref()) != Some(asset) || prev.is_some_and(|p| p.casting != casting) {
                            if prev.is_some_and(|p| p.asset.is_some()) {
                                ops.push(json!({"op":"despawn","id":id as u32}));
                            }
                            ops.push(json!({"op":"spawn","entity":{"id":id as u32,"name":name,"geometry":{"kind":"scene","asset":asset.relative()},"transform":transform,"animation":animation,"shadow_casting":casting}}));
                        } else {
                            if prev.is_some_and(|p| p.transform != transform) {
                                ops.push(
                                json!({"op":"set_transform","id":id as u32,"transform":transform}),
                            );
                            }
                            if prev.is_some_and(|p| p.animation != animation) {
                                ops.push(json!({"op":"set_animation","id":id as u32,"animation":animation}));
                            }
                        }
                    } else if prev.is_some_and(|p| p.asset.is_some()) {
                        ops.push(json!({"op":"despawn","id":id as u32}));
                    }
                    next.insert(
                        id,
                        Retained {
                            geometry: geom,
                            transform,
                            asset,
                            animation,
                            casting,
                            program_materials,
                        },
                    );
                }
                for &(ps, renderer_id, layer) in &systems {
                    if !layer_matches(*mask, layer) {
                        continue;
                    }
                    let Some(entry) = self.particle_entry(e, vm, host, client, ps, renderer_id)? else { continue };
                    view.renderers += 1;
                    match self.particles.get(&ps) {
                        None => {
                            let name = {
                                let w = e.world()?;
                                super::super::world::entity_label(&w.obj(w.owner(ps)?)?.name, ps)
                            };
                            ops.push(json!({"op":"spawn","entity":{"id":ps as u32,"name":format!("particles:{name}"),"transform":entry.transform,"vfx":entry.system}}));
                        }
                        Some(prev) => {
                            if prev.transform != entry.transform {
                                ops.push(json!({"op":"set_transform","id":ps as u32,"transform":entry.transform}));
                            }
                            if prev.system != entry.system {
                                ops.push(json!({"op":"set_vfx","id":ps as u32,"vfx":entry.system}));
                            }
                        }
                    }
                    next_particles.insert(ps, entry);
                }
                for &(id, layer) in &legacy {
                    if !layer_matches(*mask, layer) {
                        continue;
                    }
                    let Some(entry) = self.legacy_entry(e, vm, host, client, id)? else { continue };
                    view.renderers += 1;
                    match self.particles.get(&id) {
                        None => {
                            let name = {
                                let w = e.world()?;
                                super::super::world::entity_label(&w.obj(w.owner(id)?)?.name, id)
                            };
                            ops.push(json!({"op":"spawn","entity":{"id":id as u32,"name":format!("legacy-particles:{name}"),"transform":entry.transform,"vfx":entry.system}}));
                        }
                        Some(prev) => {
                            if prev.transform != entry.transform {
                                ops.push(json!({"op":"set_transform","id":id as u32,"transform":entry.transform}));
                            }
                            if prev.system != entry.system {
                                ops.push(json!({"op":"set_vfx","id":id as u32,"vfx":entry.system}));
                            }
                        }
                    }
                    next_particles.insert(id, entry);
                }
                if view.renderers > 0 {
                    if self.camera.as_ref() != Some(camera) {
                        ops.push(json!({"op":"set_camera","camera":camera}));
                    }
                    let new = environment(e)?;
                    if self.environment.as_ref() != Some(&new) {
                        ops.push(json!({"op":"set_environment","environment":new}));
                    }
                    env = Some(new);
                }
            }
            for (&id, r) in &self.retained {
                if let Some(asset) = &r.asset {
                    if !next.contains_key(&id) {
                        ops.push(json!({"op":"despawn","id":id as u32}));
                    }
                    if next.get(&id).and_then(|n| n.asset.as_ref()) != Some(asset) {
                        released.push(asset.clone());
                    }
                }
            }
            for &id in self.particles.keys() {
                if !next_particles.contains_key(&id) {
                    ops.push(json!({"op":"despawn","id":id as u32}));
                }
            }
            for &id in self.program_entities.keys() {
                if !next_programs.contains_key(&id) {
                    ops.push(json!({"op":"despawn","id":id}));
                }
            }
            if !ops.is_empty() {
                host.submit_engine(client, 1, &serde_json::to_vec(&json!({"world":ops}))?)?;
            }
            Ok(())
        })();
        if let Err(err) = prepared {
            for p in uploads {
                if !self.retained.values().any(|r| r.asset.as_ref() == Some(&p)) {
                    host.release_model(client, &p)?;
                }
            }
            return Err(err);
        }
        self.retained = next;
        self.particles = next_particles;
        self.program_entities = next_programs;
        self.environment = env;
        let visible = chosen.filter(|(_, _, v)| v.renderers > 0);
        self.camera = visible.as_ref().map(|(c, _, _)| c.clone());
        for p in released {
            host.release_model(client, &p)?;
        }
        Ok(visible.map(|(_, _, v)| v))
    }
}

