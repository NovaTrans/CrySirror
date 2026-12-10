// SPDX-License-Identifier: MPL-2.0
//! `JOINT_HIERARCHY` skeletons.
//!
//! The item payload is `{8, joint count, JH block, flip data, names, …}`;
//! names are `{StringId, string pointer}` pairs. The JH block (ICE joint
//! hierarchy, magic `0x4a48010a`) holds its hierarchy hash at +4 (clips
//! name the hash they animate), the joint count (`u16` +0xc), the animated
//! joint count (`u16` +0x10) and block-relative offsets: +0x28 per-joint
//! records `{flags, parent, first child, next sibling}`, +0x2c the default
//! local pose of the animated joints (48 bytes: scale, quaternion x y z w,
//! translation; the animated joints come first) and +0x44 one 3 × 4
//! row-major inverse bind matrix per joint (`x' = R·x + t`, metres). On
//! `npc-normal-base` and the player rig in `actor27.psarc/proto.pak` these
//! give a human skeleton rooted at the feet (ankles 0.12 m, pelvis 1.06 m).
use crate::mesh::Loaded;
use anyhow::{Context, Result, ensure};
use glam::{Affine3A, Mat4, Quat, Vec3};

pub const MAGIC: u32 = 0x4a48_010a;

#[derive(Clone, Debug)]
pub struct Skeleton {
    pub hash: u32,
    pub names: Vec<String>,
    /// Parent joint, `None` for roots (not necessarily a lower index).
    pub parents: Vec<Option<usize>>,
    /// Joints `0..animated` carry clip channels.
    pub animated: usize,
    /// glTF column-major inverse bind matrices.
    pub inverse_bind: Vec<[f32; 16]>,
    /// Animation-default local transforms (translation, rotation, scale).
    pub rest: Vec<(Vec3, Quat, Vec3)>,
}

/// The skeleton of a `JOINT_HIERARCHY` payload.
pub fn read(p: &Loaded, payload: usize) -> Result<Skeleton> {
    let jh = p.ptr(payload + 8)?;
    ensure!(p.u32(jh)? == MAGIC, "ND joint hierarchy magic");
    let hash = p.u32(jh + 4)?;
    let count = usize::from(p.u16(jh + 0xc)?);
    let animated = usize::from(p.u16(jh + 0x10)?);
    ensure!(count > 0 && count <= 1024 && animated <= count, "ND joint counts");
    let (records, inverse) = (jh + p.u32(jh + 0x28)? as usize, jh + p.u32(jh + 0x44)? as usize);
    let names_at = p.ptr(payload + 0x10)?;
    let mut names = Vec::with_capacity(count);
    let mut parents = Vec::with_capacity(count);
    let mut world = Vec::with_capacity(count);
    let mut inverse_bind = Vec::with_capacity(count);
    for j in 0..count {
        names.push(p.ptr(names_at + 8 * j + 4).ok().map(|a| cstr(p, a)).unwrap_or_else(|| format!("joint{j}")));
        let parent = p.u32(records + 16 * j + 4)? as i32;
        ensure!(parent < count as i32, "ND joint parent");
        parents.push((parent >= 0).then_some(parent as usize));
        let m: [f32; 12] = std::array::from_fn(|k| p.f32(inverse + 48 * j + 4 * k).unwrap_or(f32::NAN));
        ensure!(m.iter().all(|v| v.is_finite()), "ND inverse bind matrix");
        // Row-major 3 × 4 (`x' = R·x + t`) → column-major 4 × 4.
        let ib = [m[0], m[4], m[8], 0., m[1], m[5], m[9], 0., m[2], m[6], m[10], 0., m[3], m[7], m[11], 1.];
        inverse_bind.push(ib);
        let inv = Affine3A::from_mat3_translation(glam::Mat3::from_cols_array(&[m[0], m[4], m[8], m[1], m[5], m[9], m[2], m[6], m[10]]), Vec3::new(m[3], m[7], m[11]));
        world.push(inv.inverse());
    }
    let mut rest: Vec<_> = (0..count)
        .map(|j| {
            let local = match parents[j] {
                Some(pj) => world[pj].inverse() * world[j],
                None => world[j],
            };
            let (s, r, t) = Mat4::from(local).to_scale_rotation_translation();
            (t, r.normalize(), s)
        })
        .collect();
    // Inverse bind matrices locate the skin in model space. The ICE local
    // default poses initialize animation channels which a clip does not write.
    let defaults = p.u32(jh + 0x2c)? as usize;
    if defaults != 0 {
        for (j, local) in rest.iter_mut().take(animated).enumerate() {
            let at = jh + defaults + 48 * j;
            let vec3 = |offset| -> Result<Vec3> {
                Ok(Vec3::new(p.f32(offset)?, p.f32(offset + 4)?, p.f32(offset + 8)?))
            };
            let scale = vec3(at)?;
            let rotation = Quat::from_xyzw(p.f32(at + 16)?, p.f32(at + 20)?, p.f32(at + 24)?, p.f32(at + 28)?);
            let translation = vec3(at + 32)?;
            ensure!(scale.is_finite() && translation.is_finite() && rotation.is_finite() && rotation.length_squared() > 1e-8, "invalid ND joint default transform");
            *local = (translation, rotation.normalize(), scale);
        }
    }
    let mut skeleton = Skeleton { hash, names, parents, animated, inverse_bind, rest };
    skeleton.bind_constraint_roots(p, jh, &world)?;
    for j in 0..count {
        let mut at = j;
        let mut steps = 0;
        while let Some(parent) = skeleton.parents[at] {
            at = parent;
            steps += 1;
            ensure!(steps <= count, "ND joint hierarchy cycle");
        }
    }
    Ok(skeleton)
}

impl Skeleton {
    /// A full-weight parent-position and rotation constraint on the same
    /// root and source can be represented by a fixed relative transform.
    /// ICE CmdConstraintParentPos and CmdConstraintRot reference different
    /// buffers: world matrices have a leading identity, local SQT does not.
    fn bind_constraint_roots(&mut self, p: &Loaded, jh: usize, world: &[Affine3A]) -> Result<()> {
        let count = self.parents.len();
        let programs = usize::from(p.u16(jh + 0x16)? >> 8);
        let table = jh + p.u32(jh + 0x4c)? as usize;
        for i in 0..programs {
            let size = p.u32(table + i * 8)? as usize;
            let program = jh + p.u32(table + i * 8 + 4)? as usize;
            let bytes = p.data.get(program..program + size).context("ND joint command program")?;
            let word = |at: usize| -> Result<usize> {
                let b = bytes.get(at..at + 2).context("ND constraint argument")?;
                Ok(usize::from(u16::from_be_bytes([b[0], b[1]])))
            };
            let mut positions = vec![None; count];
            let mut rotations = vec![None; count];
            let mut pos = 0;
            while pos + 2 <= size {
                let command = word(pos)?;
                if command == 0 { break; }
                let argc = command >> 8;
                let op = command & 0xff;
                let end = pos + 2 * (argc + 1);
                ensure!(end <= size, "ND joint command length");
                if matches!(op, 51 | 52) && argc == 3 && word(pos + 4)? == 12 {
                    let records = word(pos + 6)?;
                    for k in 0..word(pos + 2)? {
                        if op == 51 {
                            let row = records + k * 4;
                            let (matrix, dest) = (word(row)?, word(row + 2)?);
                            if dest % 48 == 33 && matrix >= 64 && matrix % 64 == 0 && matrix / 64 <= count && dest / 48 < count {
                                positions[dest / 48] = Some(matrix / 64 - 1);
                            }
                        } else {
                            let row = records + k * 8;
                            let (parent, local, dest) = (word(row)?, word(row + 4)?, word(row + 6)?);
                            let source = local / 48;
                            if dest % 48 == 17 && dest / 48 < count && local % 48 == 16 && source < count &&
                                word(row + 2)? == 0 && parent == self.parents[source].map_or(0, |j| (j + 1) * 64) {
                                rotations[dest / 48] = Some(source);
                            }
                        }
                    }
                }
                pos = end;
            }
            for (j, source) in positions.into_iter().enumerate() {
                let Some(source) = source else { continue };
                if self.parents[j].is_some() || rotations[j] != Some(source) || source == j { continue; }
                let local = world[source].inverse() * world[j];
                let (s, r, t) = Mat4::from(local).to_scale_rotation_translation();
                self.parents[j] = Some(source);
                self.rest[j] = (t, r.normalize(), s);
            }
        }
        Ok(())
    }

    /// Joints ordered so that every parent precedes its children.
    pub fn order(&self) -> Vec<usize> {
        let mut out = Vec::with_capacity(self.parents.len());
        let mut done = vec![false; self.parents.len()];
        fn visit(j: usize, parents: &[Option<usize>], done: &mut [bool], out: &mut Vec<usize>) {
            if done[j] {
                return;
            }
            if let Some(p) = parents[j] {
                visit(p, parents, done, out);
            }
            done[j] = true;
            out.push(j);
        }
        for j in 0..self.parents.len() {
            visit(j, &self.parents, &mut done, &mut out);
        }
        out
    }
}

fn cstr(p: &Loaded, at: usize) -> String {
    let bytes = p.data.get(at..).unwrap_or_default();
    let end = bytes.iter().take(256).position(|b| *b == 0).unwrap_or(0);
    String::from_utf8_lossy(&bytes[..end]).into_owned()
}

/// The first `JOINT_HIERARCHY` of a relocated package.
pub fn of_package(p: &Loaded) -> Result<Option<Skeleton>> {
    match p.directory.items.iter().find(|i| i.kind == "JOINT_HIERARCHY") {
        Some(item) => read(p, item.payload_offset as usize).map(Some).context("ND joint hierarchy"),
        None => Ok(None),
    }
}
