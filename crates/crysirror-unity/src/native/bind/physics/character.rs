// SPDX-License-Identifier: MPL-2.0
//! CharacterController movement: collide-and-slide of the controller
//! capsule against the scene's eligible colliders. Each pass sweeps the
//! remaining motion, stops `skinWidth` short of the first contact and
//! slides along the contact plane (three passes, as PhysX's CCT recursion
//! depth). Contacts are classified Below/Sides/Above against `slopeLimit`.
use super::*;
use crate::native::bind::props;
use std::collections::HashMap;
use std::sync::Mutex;

const CC: &str = "UnityEngine.CharacterController";
const SIDES: i32 = 1;
const ABOVE: i32 = 2;
const BELOW: i32 = 4;

#[derive(Clone, Copy, Default)]
struct Motion {
    flags: i32,
    velocity: Vec3,
}

fn motions() -> R<std::sync::MutexGuard<'static, HashMap<i32, Motion>>> {
    static M: std::sync::OnceLock<Mutex<HashMap<i32, Motion>>> = std::sync::OnceLock::new();
    M.get_or_init(Default::default).lock().map_err(|_| host("character controller lock"))
}

fn capsule_at(e: &Engine, id: i32, position: Vec3) -> R<(ShapeQuery, f32, f32)> {
    let (f, _) = props::component_fields(e, id)?;
    let num = |path: &str, d: f64| props::num(props::field(&f, path)).unwrap_or(d) as f32;
    let height = num("m_Height", 2.0);
    let radius = num("m_Radius", 0.5);
    let skin = num("m_SkinWidth", 0.08);
    let slope = num("m_SlopeLimit", 45.0);
    let center = props::floats(props::field(&f, "m_Center"), 3).map_or(Vec3::ZERO, |c| Vec3::new(c[0], c[1], c[2]));
    let tr = { let w = e.world()?; w.transform_of(w.owner(id)?)? };
    let (scale, rotation) = { let w = e.world()?; let m = w.world_matrix(tr)?; let (s, r, _) = m.to_scale_rotation_translation(); (s, r) };
    let r = radius * scale.x.abs().max(scale.z.abs());
    let half = (height * scale.y.abs() * 0.5 - r).max(0.0);
    let c = position + rotation * (center * scale);
    let axis = Vec3::Y * half;
    Ok((geometry::capsule(c - axis, c + axis, r)?, skin, slope))
}

fn move_controller(e: &Engine, vm: &mut Runtime, id: i32, motion: Vec3) -> R<i32> {
    let tr = { let w = e.world()?; w.transform_of(w.owner(id)?)? };
    let start = e.world()?.world_position(tr)?;
    let own = e.world()?.owner(id)?;
    let mut position = start;
    let mut remaining = motion;
    let mut flags = 0;
    let colliders: Vec<i32> = geometry::eligible(e, -1, false)?
        .into_iter()
        .filter(|&c| e.world().ok().and_then(|w| w.owner(c).ok()) != Some(own))
        .collect();
    let (_, skin, slope) = capsule_at(e, id, position)?;
    let cos_slope = slope.to_radians().cos();
    for _ in 0..3 {
        let distance = remaining.length();
        if distance < 1e-5 {
            break;
        }
        let (moving, _, _) = capsule_at(e, id, position)?;
        let mut first: Option<SurfaceHit> = None;
        for &c in &colliders {
            let Some(target) = geometry::placed(e, vm, c)? else { continue };
            if let Some(hit) = moving.sweep(remaining, distance + skin, &target).map_err(anyhow_err)?
                && first.as_ref().is_none_or(|f| hit.distance < f.distance)
            {
                first = Some(hit);
            }
        }
        let Some(hit) = first else {
            position += remaining;
            break;
        };
        let travel = (hit.distance - skin).max(0.0).min(distance);
        position += remaining.normalize() * travel;
        let normal = hit.normal.try_normalize().unwrap_or(Vec3::Y);
        flags |= if normal.y >= cos_slope { BELOW } else if normal.y <= -cos_slope { ABOVE } else { SIDES };
        let left = remaining - remaining.normalize() * travel;
        remaining = left - normal * left.dot(normal).min(0.0);
    }
    e.world()?.set_world_position(tr, position)?;
    let dt = e.clock()?.delta.max(1e-6);
    motions()?.insert(id, Motion { flags, velocity: (position - start) / dt });
    Ok(flags)
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    on(vm, e, CC, &["Move_Injected"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let motion = e.layouts.vec3(vm, &a[1])?;
        Ok(Some(Value::I32(move_controller(e, vm, id, motion)?)))
    });
    on(vm, e, CC, &["INTERNAL_CALL_Move"], 2, true, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let motion = e.layouts.vec3(vm, &a[1])?;
        Ok(Some(Value::I32(move_controller(e, vm, id, motion)?)))
    });
    // SimpleMove: horizontal speed per second plus accumulated gravity.
    for (names, arity) in [(&["SimpleMove_Injected"][..], 1usize), (&["INTERNAL_CALL_SimpleMove"][..], 2)] {
        on(vm, e, CC, names, arity, arity == 2, |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let speed = e.layouts.vec3(vm, &a[1])?;
            let dt = e.clock()?.delta;
            let previous = motions()?.get(&id).copied().unwrap_or_default();
            let gravity = auto::physics_vec3(e, vm, "m_Gravity", Vec3::new(0.0, -9.81, 0.0))?;
            let vy = if previous.flags & BELOW != 0 { 0.0 } else { previous.velocity.y } + gravity.y * dt;
            let flags = move_controller(e, vm, id, Vec3::new(speed.x * dt, vy * dt, speed.z * dt))?;
            Ok(boolean(flags & BELOW != 0))
        });
    }
    on(vm, e, CC, &["get_isGrounded"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(boolean(motions()?.get(&id).is_some_and(|m| m.flags & BELOW != 0)))
    });
    on(vm, e, CC, &["get_collisionFlags"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(Some(Value::I32(motions()?.get(&id).map_or(0, |m| m.flags))))
    });
    on(vm, e, CC, &["get_velocity_Injected", "INTERNAL_get_velocity"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let v = motions()?.get(&id).map_or(Vec3::ZERO, |m| m.velocity);
        e.layouts.put_vec3(vm, &a[1], v)?;
        Ok(None)
    });
}
