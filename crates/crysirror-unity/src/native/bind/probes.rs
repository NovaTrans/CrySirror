// SPDX-License-Identifier: MPL-2.0
//! Explicit real-time reflection probe requests from the Unity player.
//! The World renderer captures and filters the scene when this revision is visible.
use super::{on, props};
use crate::native::{Engine, Shared, host, world::Kind};
use crysirror_core::{service::HostServices, state::ClientId};
use crysirror_dotnet::clr::{Runtime, Value};
use crysirror_scene::{components::ReflectionProbeSpec, world::Transform};
use glam::Vec3;
use serde_json::json;
use std::collections::BTreeMap;

const OWNER: &str = "UnityEngine.ReflectionProbe";

#[derive(Default)]
pub(crate) struct Probes {
    next_render_id: i32,
    requests: BTreeMap<i32, i32>,
    published: BTreeMap<i32, (Transform, ReflectionProbeSpec)>,
}

impl Probes {
    fn schedule(&mut self, probe: i32) -> crate::native::R<i32> {
        let next = self
            .next_render_id
            .checked_add(1)
            .ok_or_else(|| host("ReflectionProbe render id space exhausted"))?;
        self.next_render_id = next;
        self.requests.insert(probe, next);
        Ok(next)
    }
}

pub(crate) fn install(vm: &mut Runtime, e: &Shared) {
    let (name, arity) = if e.unity_version.starts_with("2017.") {
        ("RenderProbe", 1)
    } else {
        ("ScheduleRender", 2)
    };
    // A render is finished once the probe was published at (or after) that
    // render id.
    on(vm, e, OWNER, &["IsFinishedRendering"], 1, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let render = a[1].as_i32()?;
        let probes = e.probes.lock().map_err(|_| host("reflection probe lock"))?;
        Ok(crate::native::math::boolean(probes.published.get(&id).is_some_and(|(_, s)| s.revision as i64 >= i64::from(render))))
    });
    on(vm, e, OWNER, &[name], arity, false, move |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        if !a[arity].is_null() {
            return Err(host(
                "ReflectionProbe capture into an explicit cubemap RenderTexture is unavailable",
            ));
        }
        let mut probes = e.probes.lock().map_err(|_| host("reflection probe lock"))?;
        Ok(Some(Value::I32(probes.schedule(id)?)))
    });
    for ty in [
        "UnityEngine.Experimental.Rendering.ScriptableRuntimeReflectionSystemSettings",
        "UnityEngine.Rendering.ScriptableRuntimeReflectionSystemSettings",
    ] {
        on(
            vm,
            e,
            ty,
            &["ScriptingDirtyReflectionSystemInstance"],
            0,
            true,
            |_, _, _| Ok(None),
        );
    }
}

pub(crate) fn present(
    e: &Engine,
    host: &mut dyn HostServices,
    client: ClientId,
) -> anyhow::Result<()> {
    let mut probes = e
        .probes
        .lock()
        .map_err(|_| anyhow::anyhow!("reflection probe lock"))?;
    if probes.requests.is_empty() && probes.published.is_empty() {
        return Ok(());
    }
    let w = e.world()?;
    probes.requests.retain(|id, _| w.objects.contains_key(id));
    let enabled = e.settings()?.quality.real_time_probes();
    let mut visible = BTreeMap::new();
    let mut commands = Vec::new();
    for (&id, &revision) in &probes.requests {
        let obj = w.obj(id)?;
        let Kind::Component(c) = &obj.kind else {
            continue;
        };
        if !enabled || !c.enabled || !w.active_in_hierarchy(c.go) {
            continue;
        }
        let read_vec = |key, fallback| {
            props::floats(c.fields.get(key), 3)
                .and_then(|v| v.get(..3).and_then(|a| <[f32; 3]>::try_from(a).ok()))
                .map(Vec3::from_array)
                .unwrap_or(fallback)
        };
        let matrix = w.world_matrix(w.transform_of(c.go)?)?;
        let local_center = read_vec("m_BoxOffset", Vec3::ZERO);
        let center = matrix.transform_point3(local_center);
        let size = read_vec("m_BoxSize", Vec3::splat(10.)).abs() * 0.5;
        if !center.is_finite() || !size.is_finite() || size.min_element() <= 0.0 {
            continue;
        }
        let transform = Transform {
            translation: crate::gltf::mirror_point(center.to_array()),
            ..Transform::identity()
        };
        let spec = ReflectionProbeSpec {
            extent: size
                .clamp(Vec3::splat(0.01), Vec3::splat(100000.))
                .to_array(),
            intensity: c
                .fields
                .float("m_IntensityMultiplier")
                .unwrap_or(1.)
                .clamp(0., 16.) as f32,
            blend_distance: c
                .fields
                .float("m_BlendDistance")
                .unwrap_or(1.)
                .clamp(0., 100000.) as f32,
            revision: revision as u32,
            source: None,
            parallax: c.fields.bool("m_BoxProjection").unwrap_or(false),
        };
        match probes.published.get(&id) {
            None => commands.push(json!({"op":"spawn","entity":{"id":id as u32,"name":crate::native::world::entity_label(&w.obj(c.go)?.name, id),"transform":transform,"reflection_probe":spec}})),
            Some((old_pos,old)) => {
                if old_pos != &transform { commands.push(json!({"op":"set_transform","id":id as u32,"transform":transform})); }
                if old != &spec { commands.push(json!({"op":"set_reflection_probe","id":id as u32,"probe":spec})); }
            }
        }
        visible.insert(id, (transform, spec));
    }
    for id in probes
        .published
        .keys()
        .filter(|id| !visible.contains_key(id))
    {
        commands.push(json!({"op":"despawn","id":*id as u32}));
    }
    drop(w);
    if !commands.is_empty() {
        host.submit_engine(client, 1, &serde_json::to_vec(&json!({"world":commands}))?)?;
    }
    probes.published = visible;
    Ok(())
}
