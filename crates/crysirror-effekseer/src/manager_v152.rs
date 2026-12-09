// SPDX-License-Identifier: MPL-2.0
//! The Effekseer 1.52 instance lifecycle (15x branch at 1.52m `cef844fb`:
//! Effekseer.Instance.cpp, Effekseer.InstanceGroup.cpp and the 1.52 parts of
//! Effekseer.Manager.cpp, built without `__EFFEKSEER_BUILD_VERSION16__`),
//! selected by [`Runtime::V152`]. It shares the manager's containers, groups,
//! chunks and node parameters and differs from 1.70e in:
//! - one random object per effect (`InstanceGlobal`) for every instance;
//! - `Initialize` running when an instance is created, including the
//!   children it generates at time 0, instead of a deferred first update;
//! - children generated inside their parent's update;
//! - positions evaluated from the living time (no force-field integration),
//!   with the old `LocationAbs` gravity/attraction and turbulence noise;
//! - instances removed at once (no fade-out state, no triggers, LODs or
//!   kill rules: 1.5 bodies carry none).
use super::*;
use crate::forcefield::Field;
use crate::transform::{Rotation, Scaling, apply_v3};

/// Per-instance values of the 1.52 transform (`m_GlobalPosition`,
/// `m_GlobalVelocity`, `m_GlobalRevisionLocation`/`Velocity`,
/// `modifyWithNoise_`).
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct V152State {
    global_position: Vec3,
    global_velocity: Vec3,
    revision_location: Vec3,
    revision_velocity: Vec3,
    noise: Vec3,
}

impl Manager {
    /// `Instance::Initialize(parent, instanceNumber, parentTime, globalMatrix)`.
    pub(super) fn initialize_v152(&mut self, id: usize, parent: Option<usize>, number: i32, parent_time: i32, global_matrix: Mat43) {
        let (node, global) = {
            let i = self.instances.get_mut(id);
            i.global_calculated = false;
            i.parent_calculated = false;
            i.parent = parent;
            i.first = false;
            (i.node, i.global)
        };
        let effect = self.global_effects[global].clone().unwrap();
        let n = &effect.effect.nodes[node];
        let results = self.globals.get(global).eq_results.clone();
        let mut rand = self.globals.get(global).rand;
        {
            let ctx = self.eq_ctx(&effect, global, &results, parent);
            let groups = self.instances.get(id).children_groups.clone();
            for (k, &child) in effect.effect.children[node].iter().enumerate() {
                let c = &effect.effect.nodes[child].common;
                let offset = apply_rf(&ctx, c.ref_generation_time_offset, c.generation_time_offset, &mut rand).value(&mut rand);
                let max = if c.ref_max_generation >= 0 { apply_f(&ctx, c.ref_max_generation, c.max_generation as f32, &mut rand) as i32 } else { c.max_generation };
                if let Some(&g) = groups.get(k) {
                    let gr = self.groups.get_mut(g);
                    gr.generated = 0;
                    gr.next_time = offset;
                    gr.max_generation = max;
                    gr.generation = GenerationState::Generating;
                }
            }
        }
        self.globals.get_mut(global).rand = rand;
        let Some(parent) = parent else {
            let i = self.instances.get_mut(id);
            i.state = State::Active;
            i.living = 0.;
            i.lived = f32::MAX;
            i.generation_location = Mat43::IDENTITY;
            i.global_matrix.reset(global_matrix);
            i.rendered = global_matrix;
            i.parent_matrix = Mat43::IDENTITY;
            self.update_children_group_matrix(id);
            self.generate_v152(id, 0.);
            return;
        };
        {
            let ctx = self.eq_ctx(&effect, global, &results, Some(parent));
            let life = apply_ri(&ctx, n.common.ref_life, n.common.life, &mut rand).value(&mut rand);
            let i = self.instances.get_mut(id);
            i.state = State::Active;
            i.living = 0.;
            i.lived = life;
        }
        self.globals.get_mut(global).rand = rand;
        self.calculate_matrix_v152(parent, 0.);
        let parent_matrix = self.instances.get(parent).global_matrix.current;
        let parent_color = self.instances.get(parent).color_inheritance;
        let cv = &n.common;
        let rc = &n.renderer;
        let mut rand = self.globals.get(global).rand;
        let ctx = self.eq_ctx(&effect, global, &results, Some(parent));
        let magnification = effect.effect.magnification;
        let (living, lived) = (0., self.instances.get(id).lived);
        let mut st = TranslationState::default();
        n.translation.init(&mut st, &ctx, &*effect, magnification, living, lived, &n.dynamic, &mut rand);
        let mut rot = RotationState::default();
        // 1.52 discards `Vec3f::Normalize()`'s result: rotation axes keep
        // their length (zero-length ones become +Y).
        let raw_axis = |a: Vec3| if a.length() < 0.001 { Vec3::Y } else { a };
        match &n.rotation {
            Rotation::AxisPva { axis, rotation, velocity, acceleration } => {
                rot.axis_values = [rotation.value(&mut rand), velocity.value(&mut rand), acceleration.value(&mut rand)];
                rot.axis_rotation = rot.axis_values[0];
                rot.axis = raw_axis(axis.value(&mut rand));
            }
            Rotation::AxisEasing { axis, easing } => {
                rot.axis_easing.start = easing.start.value(&mut rand);
                rot.axis_easing.end = easing.end.value(&mut rand);
                rot.axis_rotation = rot.axis_easing.start;
                rot.axis = raw_axis(axis.value(&mut rand));
            }
            r => r.init(&mut rot, &ctx, &n.dynamic, &mut rand),
        }
        let mut sc = ScalingState::default();
        n.scaling.init(&mut sc, &ctx, &n.dynamic, &mut rand);
        let model = |procedural: bool, index: i32| effect.model(procedural, index);
        let generation_location = n.spawn.matrix(number, parent_time, magnification, self.coordinate_system == crate::coordinate::CoordinateSystem::Lh, &model, &mut rand);
        let sound_delay = n.sound.as_ref().map_or(0, |s| s.delay.value(&mut rand) as i32);
        let mut uv = [UvState::default(); 6];
        rc.uvs[0].init(&mut uv[0], &mut rand);
        let mut custom = [CustomState::default(); 2];
        rc.custom1.init(&mut custom[0], &mut rand);
        rc.custom2.init(&mut custom[1], &mut rand);
        drop(ctx);
        self.globals.get_mut(global).rand = rand;
        let i = self.instances.get_mut(id);
        i.v152 = V152State { global_position: parent_matrix.row(3), ..V152State::default() };
        i.generation_location = generation_location;
        i.global_matrix.reset(global_matrix);
        if cv.translation_bind == 1 || cv.rotation_bind == 1 || cv.scaling_bind == 1 {
            i.parent_matrix = parent_matrix;
        }
        if matches!(rc.color_bind, 1 | 2) {
            i.color_parent = parent_color;
        }
        i.translation = st;
        i.rotation = rot;
        i.scaling = sc;
        i.sound_delay = sound_delay;
        i.uv = uv;
        i.custom = custom;
        self.initialize_rendered(id, n);
        if self.children_required_v152(id, 0.) {
            self.calculate_matrix_v152(id, 0.);
            self.update_children_group_matrix(id);
            self.generate_v152(id, 0.);
        }
    }
    /// `IsRequiredToCreateChildren`.
    fn children_required_v152(&self, id: usize, time: f32) -> bool {
        self.instances.get(id).children_groups.iter().any(|&g| {
            let gr = self.groups.get(g);
            gr.max_generation > gr.generated && gr.next_time <= time
        })
    }
    /// `GenerateChildrenInRequired`.
    fn generate_v152(&mut self, id: usize, time: f32) {
        let (global, parent) = {
            let i = self.instances.get(id);
            (i.global, i.parent)
        };
        let effect = self.global_effects[global].clone().unwrap();
        for g in self.instances.get(id).children_groups.clone() {
            let (node, container) = {
                let gr = self.groups.get(g);
                (gr.node, gr.container)
            };
            let n = &effect.effect.nodes[node];
            loop {
                let gr = self.groups.get(g);
                if !(gr.max_generation > gr.generated && gr.next_time <= time) {
                    break;
                }
                let number = gr.generated;
                if let Some(inst) = self.create_instance(node, container, g) {
                    self.groups.get_mut(g).instances.push(inst);
                    self.globals.get_mut(global).instance_count += 1;
                    let parent_time = self.instances.get(id).living.max(0.) as i32;
                    self.initialize_v152(inst, Some(id), number, parent_time, Mat43::IDENTITY);
                }
                self.groups.get_mut(g).generated += 1;
                let results = self.globals.get(global).eq_results.clone();
                let ctx = self.eq_ctx(&effect, global, &results, parent);
                let mut rand = self.globals.get(global).rand;
                let gt = apply_rf(&ctx, n.common.ref_generation_time, n.common.generation_time, &mut rand).value(&mut rand);
                self.globals.get_mut(global).rand = rand;
                self.groups.get_mut(g).next_time += gt.max(0.);
            }
        }
    }
    /// `Instance::Update(deltaFrame, shown = true)`.
    pub(super) fn update_instance_v152(&mut self, id: usize, delta: f32) {
        let (node, global) = {
            let i = self.instances.get_mut(id);
            i.global_calculated = false;
            i.parent_calculated = false;
            (i.node, i.global)
        };
        let effect = self.global_effects[global].clone().unwrap();
        let n = &effect.effect.nodes[node];
        let is_root = matches!(n.kind, Kind::Root);
        if self.instances.get(id).time_step_allowed && !is_root
            && let Some(sound) = &n.sound
        {
            let i = self.instances.get(id);
            let d = i.sound_delay as f32;
            if i.living <= d && d < i.living + delta && sound.wave >= 0 {
                self.play_sound_v152(id, sound);
            }
        }
        let original = self.instances.get(id).living;
        if self.instances.get(id).time_step_allowed {
            self.instances.get_mut(id).living += delta;
        }
        self.calculate_matrix_v152(id, delta);
        if let Some(p) = self.instances.get(id).parent
            && n.renderer.color_bind == 2
        {
            let c = self.instances.get(p).color_inheritance;
            self.instances.get_mut(id).color_parent = c;
        }
        if let Some(p) = self.instances.get(id).parent
            && self.instances.get(p).state != State::Active
        {
            self.calculate_parent_matrix_v152(id, delta);
            self.instances.get_mut(id).parent = None;
        }
        let i = self.instances.get(id);
        if i.time_step_allowed && (original <= i.lived || !n.common.remove_when_life_is_extinct) {
            self.generate_v152(id, original + delta);
        }
        self.update_children_group_matrix(id);
        let mut killed = false;
        if !is_root {
            let i = self.instances.get(id);
            if n.common.remove_when_life_is_extinct && i.living > i.lived {
                killed = true;
            }
            if n.common.remove_when_parent_is_removed && i.parent.is_none_or(|p| self.instances.get(p).state != State::Active) {
                self.instances.get_mut(id).parent = None;
                killed = true;
            }
            if !killed && n.common.remove_when_children_is_extinct {
                let groups = &self.instances.get(id).children_groups;
                let ended = groups
                    .iter()
                    .take_while(|&&g| {
                        let gr = self.groups.get(g);
                        gr.max_generation <= gr.generated && gr.instances.is_empty()
                    })
                    .count();
                if ended == effect.effect.children[node].len() {
                    killed = true;
                }
            }
        }
        if killed {
            if !effect.effect.children[node].is_empty()
                && let Some(p) = self.instances.get(id).parent
                && n.renderer.color_bind == 2
            {
                let c = self.instances.get(p).color_inheritance;
                self.instances.get_mut(id).color_parent = c;
            }
            self.kill_instance(id);
            return;
        }
        self.instances.get_mut(id).time_step_allowed = true;
    }
    /// `EffectNodeImplemented::PlaySound_`.
    fn play_sound_v152(&mut self, id: usize, sound: &crate::node::Sound) {
        let global = self.instances.get(id).global;
        let mut rand = self.globals.get(global).rand;
        let req = SoundRequest {
            handle: self.global_handles[global],
            wave: sound.wave,
            volume: sound.volume.value(&mut rand),
            pitch: sound.pitch.value(&mut rand),
            pan: sound.pan.value(&mut rand),
            mode_3d: sound.pan_type == 1,
            position: self.instances.get(id).global_matrix.current.row(3),
            distance: sound.distance,
        };
        self.globals.get_mut(global).rand = rand;
        self.sounds.push(req);
    }
    /// `Instance::CalculateMatrix`.
    pub(crate) fn calculate_matrix_v152(&mut self, id: usize, delta: f32) {
        if self.instances.get(id).global_calculated {
            return;
        }
        self.instances.get_mut(id).sequence = self.sequence;
        let (node, global, parent) = {
            let i = self.instances.get(id);
            (i.node, i.global, i.parent)
        };
        if parent.is_some() {
            self.calculate_parent_matrix_v152(id, delta);
        }
        let effect = self.global_effects[global].clone().unwrap();
        let n = &effect.effect.nodes[node];
        if !matches!(n.kind, Kind::Root) {
            let results = self.globals.get(global).eq_results.clone();
            let ctx = self.eq_ctx(&effect, global, &results, parent);
            let mut rand = self.globals.get(global).rand;
            let e = &effect.effect;
            let k = if e.version >= 8 || e.version < 2 { e.magnification } else { 1. };
            let target = self.globals.get(global).target;
            let df = &n.dynamic;
            let i = self.instances.items[id].as_mut().unwrap();
            let (living, lived) = (i.living, i.lived);
            let t = living / lived;
            let pva = |p: Vec3, v: Vec3, a: Vec3| p + v * living + a * (living * living * 0.5);
            let st = &i.translation;
            let mut local_position = match &n.translation {
                Translation::Fixed { eq, position } => apply_v3(&ctx, *eq, *position, df.tra, df.tra_inv, &mut rand),
                Translation::Pva(_) => pva(st.location, st.velocity, st.acceleration),
                Translation::Easing(ea) => ea.value(&st.easing, t),
                Translation::FCurve(f) => crate::curve::v3(f.values(living, lived)) + st.offset,
                _ => Vec3::ZERO,
            };
            if !n.spawn.rotate {
                local_position += i.generation_location.row(3);
            }
            let rs = &mut i.rotation;
            let mut local_angle = Vec3::ZERO;
            match &n.rotation {
                Rotation::Fixed { eq, angle } => local_angle = apply_v3(&ctx, *eq, *angle, df.rot, df.rot_inv, &mut rand),
                Rotation::Pva(_) => local_angle = pva(rs.angle, rs.velocity, rs.acceleration),
                Rotation::Easing(ea) => local_angle = ea.value(&rs.easing, t),
                Rotation::AxisPva { .. } => rs.axis_rotation = rs.axis_values[0] + rs.axis_values[1] * living + rs.axis_values[2] * (living * living * 0.5),
                Rotation::AxisEasing { easing, .. } => rs.axis_rotation = easing.value(&rs.axis_easing, t),
                Rotation::FCurve(f) => local_angle = crate::curve::v3(f.values(living, lived)) + rs.offset,
                _ => {}
            }
            let ss = &i.scaling;
            let local_scaling = match &n.scaling {
                Scaling::Fixed { eq, scale } => apply_v3(&ctx, *eq, *scale, df.scale, df.scale_inv, &mut rand),
                Scaling::Pva(_) => pva(ss.scale, ss.velocity, ss.acceleration),
                Scaling::Easing(ea) => ea.value(&ss.easing, t),
                Scaling::SinglePva { .. } => Vec3::splat(ss.single[0] + ss.single[1] * living + ss.single[2] * living * living * 0.5),
                Scaling::SingleEasing(ea) => Vec3::splat(ea.value(&ss.single_easing, t)),
                Scaling::FCurve(f) => crate::curve::v3(f.values(living, lived)) + ss.offset,
                _ => Vec3::ONE,
            };
            let mut current = if n.spawn.rotate { Mat43::translation(local_position).mul(&i.generation_location).row(3) } else { local_position };
            current += i.v152.noise;
            for el in n.force_fields.elements.iter().flatten() {
                if let Field::Turbulence { noise, power } = &el.field {
                    let m = e.magnification;
                    i.v152.noise += noise.get(current / m) * *power * m;
                }
            }
            drop(ctx);
            self.globals.get_mut(global).rand = rand;
            self.update_rendered(id, n);
            let i = self.instances.items[id].as_mut().unwrap();
            let rotation = match &n.rotation {
                Rotation::Fixed { .. } | Rotation::Pva(_) | Rotation::Easing(_) | Rotation::FCurve(_) => Mat43::rotation_zxy(local_angle.z, local_angle.x, local_angle.y),
                Rotation::AxisPva { .. } | Rotation::AxisEasing { .. } => Mat43::rotation_axis(i.rotation.axis, i.rotation.axis_rotation),
                _ => Mat43::IDENTITY,
            };
            let noise = i.v152.noise;
            let mut m = if n.spawn.rotate {
                Mat43::from_srt(local_scaling, &rotation, local_position).mul(&i.generation_location).mul(&Mat43::translation(noise))
            } else {
                Mat43::from_srt(local_scaling, &rotation, local_position + noise)
            };
            m = m.mul(&i.parent_matrix);
            if let Some(legacy) = n.force_fields.elements.get(3).and_then(Option::as_ref).filter(|el| el.is_global()) {
                let current = m.row(3);
                let v = &mut i.v152;
                v.global_velocity = current - v.global_position;
                v.global_position = current;
                match legacy.field {
                    Field::Gravity(g) => v.revision_location = g * k * (living * living * 0.5),
                    Field::Attractive { force, control, min_range, max_range } => {
                        let (mut force, control, min_range, max_range) = (force * k, control * k, min_range * k, max_range * k);
                        let position = v.global_position - v.global_velocity + v.revision_location;
                        let difference = target - position;
                        let distance = difference.length();
                        if distance > 0. {
                            let direction = difference / distance;
                            if min_range > 0. || max_range > 0. {
                                if distance >= max_range {
                                    force = 0.;
                                } else if distance > min_range {
                                    force *= 1. - (distance - min_range) / (max_range - min_range);
                                }
                            }
                            if delta > 0. {
                                let eps = 0.0001;
                                v.revision_velocity += direction * force * delta;
                                let speed = v.revision_velocity.length() + eps;
                                let current_direction = v.revision_velocity / speed;
                                v.revision_velocity = (direction * control + current_direction * (1. - control)) * speed;
                                v.revision_location += v.revision_velocity * delta;
                            }
                        }
                    }
                    _ => {}
                }
                m = m.mul(&Mat43::translation(v.revision_location));
            }
            i.global_matrix.current = m;
            i.rendered = m;
        }
        self.instances.get_mut(id).global_calculated = true;
    }
    /// `Instance::CalculateParentMatrix`.
    fn calculate_parent_matrix_v152(&mut self, id: usize, delta: f32) {
        if self.instances.get(id).parent_calculated {
            return;
        }
        let Some(parent) = self.instances.get(id).parent else { return };
        self.calculate_matrix_v152(parent, delta);
        let (node, global, group) = {
            let i = self.instances.get(id);
            (i.node, i.global, i.group)
        };
        let effect = self.global_effects[global].clone().unwrap();
        let n = &effect.effect.nodes[node];
        if !matches!(n.kind, Kind::Root) {
            let (gm, gt, gr, gs) = {
                let g = self.groups.get(group);
                (g.parent_matrix, g.parent_translation, g.parent_rotation, g.parent_scale)
            };
            let (t, r, s) = (n.common.translation_bind, n.common.rotation_bind, n.common.scaling_bind);
            let i = self.instances.get_mut(id);
            if t == 1 && r == 1 && s == 1 {
            } else if t == 2 && r == 2 && s == 2 {
                i.parent_matrix = gm;
            } else {
                let (ps, pr, pt) = i.parent_matrix.srt();
                let tt = if t == 1 { pt } else { gt };
                let rr = if r == 1 { pr } else { gr };
                let ss = if s == 1 { ps } else { gs };
                i.parent_matrix = Mat43::from_srt(ss, &rr, tt);
            }
        }
        self.instances.get_mut(id).parent_calculated = true;
    }
    /// The centre-middle colour of a 1.52 track instance
    /// (`EffectNodeTrack::SetValues` over `m_currentGroupValues`): bound to
    /// the parent colour, faded and multiplied by the global colour.
    pub(super) fn track_color_v152(&self, id: usize, n: &Node) -> Color {
        let Kind::Track { colors, .. } = &n.kind else { return Color::default() };
        let i = self.instances.get(id);
        let key = (Arc::as_ptr(self.global_effects[i.global].as_ref().unwrap()) as usize, i.node);
        let zero = Color([0; 4]);
        let st = self.track_current.get(&key).copied().unwrap_or(ColorState { color: zero, end: zero, offset: [0.; 4] });
        let mut c = colors[4].calculate(&st, i.living as i32 as f32, i.lived as i32 as f32);
        if matches!(n.renderer.color_bind, 1 | 2) {
            c = Color::mul(c, i.color_parent);
        }
        let fade = fade_alpha(&n.renderer, i.living, i.lived, i.removing_time, true);
        if fade != 1. {
            c.0[3] = (c.0[3] as f32 * fade) as u8;
        }
        if let Some(gc) = self.globals.get(i.global).global_color {
            c = Color::mul(c, gc);
        }
        c
    }
    /// `EffectNodeTrack::BeginRenderingGroup` keeps the drawn group's values.
    pub(crate) fn begin_track_group_v152(&mut self, g: usize) {
        let gr = self.groups.get(g);
        let key = (Arc::as_ptr(self.global_effects[gr.global].as_ref().unwrap()) as usize, gr.node);
        let st = gr.track_colors[4];
        self.track_current.insert(key, st);
    }
    /// The 1.52 `StopStoppingEffects` test: no instances, or only the root
    /// with every child generation finished.
    pub(super) fn finished_v152(&self, ds: &DrawSet) -> bool {
        let count = self.globals.get(ds.global).instance_count;
        if count == 0 {
            return true;
        }
        if count != 1 {
            return false;
        }
        let root = ds.container.and_then(|c| self.containers.get(c).groups.first().copied()).and_then(|g| self.groups.get(g).instances.first().copied());
        let Some(r) = root else { return false };
        let i = self.instances.get(r);
        i.state == State::Active
            && i.children_groups.iter().all(|&g| {
                let gr = self.groups.get(g);
                gr.max_generation <= gr.generated
            })
    }
}
