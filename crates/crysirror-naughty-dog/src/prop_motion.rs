// SPDX-License-Identifier: MPL-2.0
//! Retail per-body binding motion. The game stores angular and linear
//! velocity separately (+152/+164). Sampling a moving attachment is not
//! fast-forwarding the actor's animation.
use glam::{Mat4, Quat, Vec3};

#[derive(Clone, Copy, Debug)]
pub struct MassFrame {
    /// Body frame in art-group space at bind, before live joint deformation.
    pub bind: Mat4,
    pub local_center: Vec3,
    pub inverse_inertia: Vec3,
    pub inverse_mass: f32,
    pub convex: bool,
}

/// A stiff spring between a body-local pivot and the keyframed ceiling pivot
/// (the latter in art-group coordinates), in metres.
#[derive(Clone, Copy, Debug)]
pub struct Attachment { pub at: Vec3, pub fixed: Vec3, pub rest: f32 }
#[derive(Clone, Debug)]
pub struct DrivenJoint {pub name:String, pub parent_bind_inverse:Mat4, pub joint_bind:Mat4}

#[derive(Clone, Copy, Default)]
pub(crate) struct Motion {
    pub(crate) predict: bool,
    pub(crate) linear: Vec3,
    pub(crate) angular: Vec3,
    previous: Option<(Vec3, Quat)>,
}

impl Motion {
    /// Clear the sampled binding history when its body leaves the physics
    /// world, without revoking the owner's independent prediction request.
    pub(crate) fn reset_binding_history(&mut self) {
        let predict = self.predict;
        *self = Self::default();
        self.predict = predict;
    }

    pub(crate) fn sample(&mut self, frame: Mat4, dt: f32) {
        let (_, q, p) = frame.to_scale_rotation_translation();
        let Some((old, r)) = self.previous.replace((p, q)) else {
            return;
        };
        // Native 0x3e6928: dt <= epsilon skips the velocity write. Short
        // positive steps below 1/300 s write zero rather than dividing.
        if !self.predict || dt <= f32::EPSILON {
            return;
        }
        let inv = if dt >= 1. / 300. { dt.recip() } else { 0. };
        self.linear = (p - old) * inv;
        let mut delta = (q * r.conjugate()).normalize();
        if delta.w < 0. {
            delta = -delta;
        }
        self.angular = delta.to_scaled_axis() * inv;
    }

    /// Native 0x3e130c: add mass-scaled linear impulse and inertia-scaled
    /// torque about the original local center in the current orientation.
    pub(crate) fn impulse(&mut self, frame: Mat4, m: MassFrame, point: Vec3, impulse: Vec3) {
        let center = frame.transform_point3(m.local_center);
        let (_, q, _) = frame.to_scale_rotation_translation();
        self.linear += impulse * m.inverse_mass;
        let torque = (point - center).cross(impulse);
        self.angular += q * (m.inverse_inertia * (q.conjugate() * torque));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn enabled_prediction_short_arc_and_native_short_tick() {
        let mut m = Motion::default();
        m.predict = true;
        m.sample(Mat4::IDENTITY, 0.1);
        m.sample(
            Mat4::from_rotation_translation(Quat::from_rotation_y(-0.1), Vec3::X * 0.3),
            0.1,
        );
        assert!(m.linear.distance(Vec3::X * 3.) < 1e-5 && m.angular.distance(-Vec3::Y) < 1e-5);
        m.sample(Mat4::IDENTITY, 0.001);
        assert_eq!((m.linear, m.angular), (Vec3::ZERO, Vec3::ZERO));
    }
}

/// A solver instance is allocated only for a prop actually released by a
/// script. Passive collision and animation do not allocate a second world.
pub(crate) struct Sim {
    pub(crate) world: crysirror_physics::PhysicsWorld,
    next: u32,
}
impl Sim {
    pub(crate) fn new() -> anyhow::Result<Self> {
        Ok(Self {
            world: crysirror_physics::PhysicsWorld::new(1, Default::default())?,
            next: 1,
        })
    }
    fn add(
        &mut self,
        desc: crysirror_physics::BodyDesc,
        tri: &[[Vec3; 3]],
    ) -> anyhow::Result<crysirror_physics::BodyHandle> {
        use crysirror_physics::{BodyKey, ColliderDesc, Shape};
        let mut vs = Vec::new();
        let mut ids = std::collections::HashMap::new();
        let mut tris = Vec::new();
        for t in tri {
            let id = t.map(|v| {
                *ids.entry(v.to_array().map(f32::to_bits))
                    .or_insert_with(|| {
                        let i = vs.len() as u32;
                        vs.push(v);
                        i
                    })
            });
            if id[0] != id[1] && id[0] != id[2] && id[1] != id[2] {
                tris.push(id);
            }
        }
        let key = BodyKey {
            id: self.next,
            generation: 1,
        };
        self.next = self
            .next
            .checked_add(1)
            .ok_or_else(|| anyhow::anyhow!("prop body handle exhaustion"))?;
        self.world.upsert(
            key,
            &desc,
            &[ColliderDesc {
                shape: if desc.kind==crysirror_physics::BodyKind::Dynamic { Shape::ConvexHull{points:vs.into()} } else {Shape::TriMesh {
                    vertices: vs.into(),
                    indices: tris.into(),
                }},
                ..Default::default()
            }],
        )
    }
    /// Original stiff springs constrain both compression and extension.
    /// Rapier 0.22's rope solver implements a maximum only (including when
    /// given equal limits). Project the bilateral scalar Jacobian at each
    /// original pivot with the disc's own angular and linear inverse mass;
    /// solve positions and velocities, retaining all tangential motion.
    pub(crate) fn constrain(&mut self,h:crysirror_physics::BodyHandle,m:MassFrame,frame:Mat4,a:&[Attachment])->anyhow::Result<()> {
        if a.is_empty(){return Ok(())}
        let state=self.world.state(h)?;
        let (mut x,mut q)=(state.pose.translation,state.pose.rotation);
        let (mut v,mut w)=(state.linear_velocity,state.angular_velocity);
        for velocities in [false,true] {
            for _ in 0..16 {
                let mut error=0f32;
                for c in a {
                    let r=q*(c.at-m.local_center);
                    let delta=x+r-frame.transform_point3(c.fixed);
                    let len=delta.length();if len<1e-6{continue}
                    let n=delta/len;
                    let cross=r.cross(n);let ang=q*(m.inverse_inertia*(q.conjugate()*cross));
                    let eff=m.inverse_mass+cross.dot(ang);
                    if eff<=1e-8{continue}
                    let violation=if velocities{n.dot(v+w.cross(r))}else{len-c.rest};
                    error=error.max(violation.abs());
                    let impulse=-violation/eff;
                    if velocities {v+=n*(impulse*m.inverse_mass);w+=ang*impulse;}
                    else {x+=n*(impulse*m.inverse_mass);q=(Quat::from_scaled_axis(ang*impulse)*q).normalize();}
                }
                if error<1e-5 {break}
            }
        }
        self.world.set_pose(h,crysirror_physics::Pose{translation:x,rotation:q},true)?;
        self.world.set_velocity(h,v,w,true)
    }
    pub(crate) fn fixed(&mut self, triangles: &[[Vec3; 3]]) -> anyhow::Result<()> {
        if !triangles.is_empty() {
            self.add(Default::default(), triangles)?;
        }
        Ok(())
    }
    pub(crate) fn dynamic(
        &mut self,
        center: Vec3,
        q: Quat,
        mass: f32,
        world_tris: &[[Vec3; 3]],
        mv: Motion,
    ) -> anyhow::Result<crysirror_physics::BodyHandle> {
        use crysirror_physics::{BodyDesc, BodyKind, Pose};
        let tris = world_tris
            .iter()
            .map(|t| t.map(|p| q.conjugate() * (p - center)))
            .collect::<Vec<_>>();
        self.add(
            BodyDesc {
                kind: BodyKind::Dynamic,
                pose: Pose {
                    translation: center,
                    rotation: q,
                },
                linear_velocity: mv.linear,
                angular_velocity: mv.angular,
                mass: Some(mass),
                ccd: true,
                ..Default::default()
            },
            &tris,
        )
    }
}
