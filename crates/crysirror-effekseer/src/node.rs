// SPDX-License-Identifier: MPL-2.0
//! Effect node tree (Effekseer.EffectNode.cpp `LoadParameter`, `Create`
//! and the node kinds' `LoadRendererParameter`).
use crate::curve::{EasingFloat, FCurveColor};
use crate::forcefield::{Field, LocalForceFields};
use crate::reader::Reader;
use crate::render_common::{Gradient, RendererCommon};
use crate::spawn::Spawn;
use crate::transform::{DynamicFactor, Rotation, Scaling, Translation};
use crate::value::{Color, EasingColor, EasingV2, RandColor, RandF, RandI, RandV2, RefMinMax};
use crate::version::*;
use anyhow::{Context, Result, bail};
use glam::{Vec2, Vec3};

/// `BindType`: 0 not bound, 1 at creation, 2 always, 3 not bound (root).
pub type Bind = i32;

#[derive(Clone, Debug)]
pub struct CommonValues {
    pub ref_max_generation: i32,
    pub ref_life: RefMinMax,
    pub ref_generation_time: RefMinMax,
    pub ref_generation_time_offset: RefMinMax,
    pub max_generation: i32,
    /// `TranslationParentBindType`: 0 not bound, 1 at creation, 2 always,
    /// 3 not bound (root), 4 not bound following the parent, 5 at creation
    /// following the parent.
    pub translation_bind: i32,
    pub rotation_bind: Bind,
    pub scaling_bind: Bind,
    pub remove_when_life_is_extinct: bool,
    pub remove_when_parent_is_removed: bool,
    pub remove_when_children_is_extinct: bool,
    pub life: RandI,
    pub generation_time: RandF,
    pub generation_time_offset: RandF,
}
impl Default for CommonValues {
    fn default() -> Self {
        Self {
            ref_max_generation: -1,
            ref_life: RefMinMax::default(),
            ref_generation_time: RefMinMax::default(),
            ref_generation_time_offset: RefMinMax::default(),
            max_generation: 1,
            translation_bind: 2,
            rotation_bind: 2,
            scaling_bind: 2,
            remove_when_life_is_extinct: true,
            remove_when_parent_is_removed: false,
            remove_when_children_is_extinct: false,
            life: RandI { max: 1, min: 1 },
            generation_time: RandF::fixed(1.),
            generation_time_offset: RandF::fixed(0.),
        }
    }
}

/// `AllTypeColorParameter`.
#[derive(Clone, Debug)]
pub enum AllColor {
    Fixed(Color),
    Random(RandColor),
    Easing(EasingColor),
    FCurve(FCurveColor),
    Gradient(Gradient),
}
impl AllColor {
    pub fn load(r: &mut Reader, version: i32) -> Result<Self> {
        Ok(match r.i32()? {
            0 => AllColor::Fixed(Color::load(r)?),
            1 => AllColor::Random(RandColor::load(r, version)?),
            2 => AllColor::Easing(EasingColor::load(r, version)?),
            3 => AllColor::FCurve(FCurveColor::load(r, version, 15, 255.)?),
            4 => {
                let n = r.count(8)?;
                let mut g = Gradient::default();
                for _ in 0..n {
                    let p = r.f32()?;
                    let c = r.f32s::<3>()?;
                    g.colors.push((p, c, r.f32()?));
                }
                let n = r.count(8)?;
                for _ in 0..n {
                    g.alphas.push((r.f32()?, r.f32()?));
                }
                AllColor::Gradient(g)
            }
            t => bail!("colour parameter type {t}"),
        })
    }
}

/// A scalar of a ring: fixed, random or eased.
#[derive(Clone, Debug)]
pub enum RingScalar {
    Fixed(f32),
    Random(RandF),
    Easing(EasingFloat),
}
fn load_float_easing(r: &mut Reader, version: i32) -> Result<EasingFloat> {
    if version >= VERSION_16_ALPHA9 {
        let size = r.count(1 << 20)?;
        EasingFloat::load(r, size, version, VERSION_16_ALPHA9, VERSION_16_ALPHA9)
    } else {
        EasingFloat::load(r, 28, version, VERSION_16_ALPHA9, VERSION_16_ALPHA9)
    }
}
impl RingScalar {
    fn load(r: &mut Reader, version: i32) -> Result<Self> {
        Ok(match r.i32()? {
            0 => RingScalar::Fixed(r.f32()?),
            1 => RingScalar::Random(RandF::load(r)?),
            2 => RingScalar::Easing(load_float_easing(r, version)?),
            t => bail!("ring scalar type {t}"),
        })
    }
    /// Pre-1.5 viewing angle converted to start/end angles.
    fn legacy_angles(&self) -> (RingScalar, RingScalar) {
        let s = |v: f32| (360. - v) / 2. + 90.;
        let e = |v: f32| 360. - (360. - v) / 2. + 90.;
        match self {
            RingScalar::Fixed(v) => (RingScalar::Fixed(s(*v)), RingScalar::Fixed(e(*v))),
            RingScalar::Random(v) => (RingScalar::Random(RandF { max: s(v.min), min: s(v.max) }), RingScalar::Random(RandF { max: e(v.max), min: e(v.min) })),
            RingScalar::Easing(v) => {
                let mut a = v.clone();
                let mut b = v.clone();
                a.start = RandF { max: s(v.start.min), min: s(v.start.max) };
                a.end = RandF { max: s(v.end.min), min: s(v.end.max) };
                b.start = RandF { max: e(v.start.max), min: e(v.start.min) };
                b.end = RandF { max: e(v.end.max), min: e(v.end.min) };
                (RingScalar::Easing(a), RingScalar::Easing(b))
            }
        }
    }
}
#[derive(Clone, Debug)]
pub enum RingLocation {
    Fixed(Vec2),
    Pva { p: RandV2, v: RandV2, a: RandV2 },
    Easing(EasingV2),
}
impl RingLocation {
    fn load(r: &mut Reader) -> Result<Self> {
        Ok(match r.i32()? {
            0 => RingLocation::Fixed(Vec2::from_array(r.f32s::<2>()?)),
            1 => RingLocation::Pva { p: RandV2::load(r)?, v: RandV2::load(r)?, a: RandV2::load(r)? },
            2 => RingLocation::Easing(EasingV2::load(r)?),
            t => bail!("ring location type {t}"),
        })
    }
    fn magnify(&mut self, k: f32) {
        let sc = |v: &mut RandV2| {
            v.max *= k;
            v.min *= k;
        };
        match self {
            RingLocation::Fixed(v) => *v *= k,
            RingLocation::Pva { p, v, a } => {
                sc(p);
                sc(v);
                sc(a);
            }
            RingLocation::Easing(e) => {
                sc(&mut e.start);
                sc(&mut e.end);
            }
        }
    }
}

/// `TextureUVType`: stretched, or tiled with edge and loop settings.
#[derive(Clone, Copy, Debug, Default)]
pub struct TextureUvType {
    pub tile: bool,
    pub edge_head: i32,
    pub edge_tail: i32,
    pub loop_begin: f32,
    pub loop_end: f32,
}
impl TextureUvType {
    fn load(r: &mut Reader) -> Result<Self> {
        if r.i32()? == 1 {
            Ok(Self { tile: true, edge_head: r.i32()?, edge_tail: r.i32()?, loop_begin: r.f32()?, loop_end: r.f32()? })
        } else {
            Ok(Self::default())
        }
    }
}

#[derive(Clone, Debug)]
pub enum Kind {
    Root,
    None,
    /// Billboard: 0 billboard, 1 Y-axis, 2 fixed, 3 rotated billboard,
    /// 4 directional billboard.
    Sprite { order: i32, billboard: i32, color: AllColor, vertex_colors: Option<[Color; 4]>, corners: [Vec2; 4] },
    Ribbon { uv: TextureUvType, time_type: i32, viewpoint_dependent: bool, color: AllColor, vertex_colors: Option<[Color; 2]>, width: Option<[f32; 2]>, spline_division: i32 },
    /// `shape` 0 donut, 1 crescent (with fades and angles).
    Ring {
        order: i32,
        billboard: i32,
        crescent: bool,
        fades: [f32; 2],
        angles: (RingScalar, RingScalar),
        vertex_count: i32,
        outer: RingLocation,
        inner: RingLocation,
        center_ratio: RingScalar,
        colors: [AllColor; 3],
    },
    Model { procedural: bool, index: i32, billboard: i32, culling: i32, color: AllColor },
    /// Colours left, centre, right, left-middle, centre-middle, right-middle;
    /// sizes front, middle, back.
    Track { uv: TextureUvType, sizes: [f32; 3], spline_division: i32, smoothing: i32, time_type: i32, colors: Box<[AllColor; 6]> },
}
impl Kind {
    pub fn is_rendered_kind(&self) -> bool {
        !matches!(self, Kind::Root | Kind::None)
    }
}

/// Sound playback of a node.
#[derive(Clone, Debug)]
pub struct Sound {
    pub wave: i32,
    pub volume: RandF,
    pub pitch: RandF,
    /// 0 2D, 1 3D.
    pub pan_type: i32,
    pub pan: RandF,
    pub distance: f32,
    pub delay: RandI,
}

/// Trigger index per event: (type, index); type 0 none.
pub type Trigger = Option<(u8, u8)>;

#[derive(Clone, Debug)]
pub struct Node {
    pub kind: Kind,
    pub generation: i32,
    pub rendered: bool,
    pub rendering_priority: i32,
    pub common: CommonValues,
    /// (max follow speed, steering speed) for following translation binds.
    pub steering: Option<(RandF, RandF)>,
    pub triggers: [Trigger; 3],
    /// (matching LODs mask, behaviour 0 hide / 1 don't spawn / 2 don't spawn or hide).
    pub lods: (i32, i32),
    pub translation: Translation,
    pub force_fields: LocalForceFields,
    pub rotation: Rotation,
    pub scaling: Scaling,
    pub spawn: Spawn,
    /// Depth offset, scaled with camera, scaled with particle scale, z sort,
    /// drawing priority, soft particle, suppression of scaling by depth,
    /// depth clipping.
    pub depth: Depth,
    pub kill: Kill,
    /// Kill rules test the position in the effect's scaled and rotated frame.
    pub kill_scale_rotation: bool,
    pub dynamic: DynamicFactor,
    pub renderer: RendererCommon,
    pub sound: Option<Sound>,
    pub children: Vec<Node>,
}
#[derive(Clone, Copy, Debug, Default)]
pub struct Depth {
    pub offset: f32,
    pub scaled_with_camera: bool,
    pub scaled_with_particle_scale: bool,
    pub z_sort: i32,
    pub drawing_priority: i32,
    pub soft_particle: f32,
    pub suppression_of_scaling_by_depth: f32,
    pub clipping: f32,
}
#[derive(Clone, Copy, Debug, Default)]
pub enum Kill {
    #[default]
    None,
    Box { center: Vec3, size: Vec3, inside: bool },
    Plane { axis: Vec3, offset: f32 },
    Sphere { center: Vec3, radius: f32, inside: bool },
}

/// Effect-level loading context.
pub struct Ctx {
    pub version: i32,
    pub magnification: f32,
}
impl Ctx {
    fn dynamic_magnification(&self) -> bool {
        self.version >= 8 || self.version < 2
    }
}

impl Node {
    pub fn load(r: &mut Reader, ctx: &Ctx, generation: i32) -> Result<Node> {
        let version = ctx.version;
        let node_type = r.i32()?;
        let mut kind_id = node_type;
        let mut node = Node {
            kind: Kind::None,
            generation,
            rendered: true,
            rendering_priority: -1,
            common: CommonValues::default(),
            steering: None,
            triggers: [None; 3],
            lods: (0b1111, 0),
            translation: Translation::None,
            force_fields: LocalForceFields::default(),
            rotation: Rotation::None,
            scaling: Scaling::None,
            spawn: Spawn::root(),
            depth: Depth { clipping: f32::MAX, suppression_of_scaling_by_depth: 1., ..Default::default() },
            kill: Kill::None,
            kill_scale_rotation: false,
            dynamic: DynamicFactor::default(),
            renderer: RendererCommon::default(),
            sound: None,
            children: Vec::new(),
        };
        if node_type == -1 {
            node.kind = Kind::Root;
            node.common.max_generation = 1;
        } else {
            if version >= 10 {
                node.rendered = r.i32()? != 0;
            }
            if version >= 13 {
                node.rendering_priority = r.i32()?;
            }
            let size = r.count(1 << 16)?;
            let mut b = Reader::new(r.bytes(size)?);
            let c = &mut node.common;
            if version >= 14 {
                c.ref_max_generation = b.i32()?;
                c.ref_life = RefMinMax::load(&mut b)?;
                c.ref_generation_time = RefMinMax::load(&mut b)?;
                c.ref_generation_time_offset = RefMinMax::load(&mut b)?;
                load_common_body(c, &mut b, true)?;
            } else if version >= 9 {
                load_common_body(c, &mut b, true)?;
            } else {
                load_common_body(c, &mut b, false)?;
            }
            if version >= 1600 && matches!(node.common.translation_bind, 4 | 5) {
                node.steering = Some((RandF::load(r)?, RandF::load(r)?));
            }
            if version >= VERSION_17_ALPHA1 {
                let flags = r.u8()?;
                for (i, t) in node.triggers.iter_mut().enumerate() {
                    if flags & (1 << i) != 0 {
                        *t = Some((r.u8()?, r.u8()?));
                    }
                }
            }
            if version >= VERSION_17_ALPHA3 {
                node.lods = (r.i32()?, r.i32()?);
            }
            node.translation = Translation::load(r, version).context("translation")?;
            if ctx.dynamic_magnification() {
                node.translation.magnify(ctx.magnification, &mut node.dynamic);
            }
            if version >= 1500 {
                node.force_fields = LocalForceFields::load(r, version).context("force fields")?;
            }
            if version <= VERSION_16_ALPHA1 {
                // LocationAbs of earlier versions, kept as a force field.
                let t = r.i32()?;
                let size = r.count(1 << 10)?;
                let mut b = Reader::new(r.bytes(size)?);
                match t {
                    1 => node.force_fields.set_legacy(Field::Gravity(Vec3::from_array(b.f32s::<3>()?))),
                    2 => node.force_fields.set_legacy(Field::Attractive { force: b.f32()?, control: b.f32()?, min_range: b.f32()?, max_range: b.f32()? }),
                    _ => {}
                }
            }
            node.rotation = Rotation::load(r, version).context("rotation")?;
            node.scaling = Scaling::load(r, version).context("scaling")?;
            node.spawn = Spawn::load(r, version).context("spawn")?;
            if ctx.dynamic_magnification() {
                node.spawn.magnify(ctx.magnification);
            }
            if version >= 12 {
                let d = &mut node.depth;
                d.offset = r.f32()?;
                d.scaled_with_camera = r.i32()? > 0;
                d.scaled_with_particle_scale = r.i32()? > 0;
                if version >= 15 {
                    d.suppression_of_scaling_by_depth = r.f32()?;
                    d.clipping = r.f32()?;
                }
                if version >= 13 {
                    d.z_sort = r.i32()?;
                    d.drawing_priority = r.i32()?;
                }
                d.soft_particle = r.f32()?;
                d.offset *= ctx.magnification;
                d.soft_particle *= ctx.magnification;
                if d.clipping < f32::MAX / 10. {
                    d.clipping *= ctx.magnification;
                }
            }
            if version >= VERSION_17_ALPHA5 {
                let t = r.i32()?;
                node.kill_scale_rotation = r.i32()? != 0;
                let m = ctx.magnification;
                node.kill = match t {
                    1 => Kill::Box { center: Vec3::from_array(r.f32s::<3>()?) * m, size: Vec3::from_array(r.f32s::<3>()?) * m, inside: r.i32()? != 0 },
                    2 => {
                        let axis = Vec3::from_array(r.f32s::<3>()?);
                        let offset = r.f32()? * m;
                        Kill::Plane { axis: axis / axis.length(), offset }
                    }
                    3 => Kill::Sphere { center: Vec3::from_array(r.f32s::<3>()?) * m, radius: r.f32()? * m, inside: r.i32()? != 0 },
                    _ => Kill::None,
                };
            }
            let df = &mut node.dynamic;
            for i in 0..3 {
                df.tra_inv[i] = 1. / df.tra[i];
                df.rot_inv[i] = 1. / df.rot[i];
                df.scale_inv[i] = 1. / df.scale[i];
            }
            node.renderer = RendererCommon::load(r, version).context("renderer common")?;
            node.renderer.load_tail(r, version).context("renderer common tail")?;
            kind_id = r.i32()?;
            if kind_id != node_type {
                bail!("node renderer type {kind_id} differs from node type {node_type}");
            }
            node.kind = load_kind(r, ctx, node_type, &mut node.renderer).with_context(|| format!("node kind {node_type} at {}", r.pos))?;
            node.renderer.distortion_intensity *= ctx.magnification;
            if version >= 1 && r.i32()? == 1 {
                node.sound = Some(Sound { wave: r.i32()?, volume: RandF::load(r)?, pitch: RandF::load(r)?, pan_type: r.i32()?, pan: RandF::load(r)?, distance: r.f32()?, delay: RandI::load(r)? });
            }
        }
        let _ = kind_id;
        let count = r.count(1 << 12)?;
        for _ in 0..count {
            let at = r.pos;
            node.children.push(Node::load(r, ctx, generation + 1).with_context(|| format!("node of generation {} at {at}", generation + 1))?);
        }
        Ok(node)
    }
}
fn load_common_body(c: &mut CommonValues, b: &mut Reader, new: bool) -> Result<()> {
    c.max_generation = b.i32()?;
    c.translation_bind = b.i32()?;
    c.rotation_bind = b.i32()?;
    c.scaling_bind = b.i32()?;
    c.remove_when_life_is_extinct = b.i32()? != 0;
    c.remove_when_parent_is_removed = b.i32()? != 0;
    c.remove_when_children_is_extinct = b.i32()? != 0;
    c.life = RandI::load(b)?;
    if new {
        c.generation_time = RandF::load(b)?;
        c.generation_time_offset = RandF::load(b)?;
    } else {
        c.generation_time = RandF::fixed(b.f32()?);
        c.generation_time_offset = RandF::fixed(b.f32()?);
    }
    Ok(())
}
fn load_kind(r: &mut Reader, ctx: &Ctx, node_type: i32, rc: &mut RendererCommon) -> Result<Kind> {
    let version = ctx.version;
    let m = ctx.magnification;
    Ok(match node_type {
        0 => Kind::None,
        2 => {
            let order = r.i32()?;
            if version < 3 {
                r.i32()?;
            }
            let billboard = r.i32()?;
            let color = AllColor::load(r, version)?;
            let vertex_colors = if r.i32()? == 1 { Some([Color::load(r)?, Color::load(r)?, Color::load(r)?, Color::load(r)?]) } else { None };
            let pos_type = r.i32()?;
            let mut corners = [Vec2::new(-0.5, -0.5), Vec2::new(0.5, -0.5), Vec2::new(-0.5, 0.5), Vec2::new(0.5, 0.5)];
            if pos_type == 1 || (pos_type == 0 && version >= 8) {
                for c in &mut corners {
                    *c = Vec2::from_array(r.f32s::<2>()?);
                }
            }
            if version < 3 {
                rc.textures[0] = r.i32()?;
            }
            if ctx.dynamic_magnification() {
                for c in &mut corners {
                    *c *= m;
                }
            }
            Kind::Sprite { order, billboard, color, vertex_colors, corners }
        }
        3 => {
            let uv = if version >= 15 { TextureUvType::load(r)? } else { TextureUvType::default() };
            let time_type = if version >= VERSION_17_ALPHA1 { r.i32()? } else { 0 };
            if version < 3 {
                r.i32()?;
            }
            let viewpoint_dependent = r.i32()? != 0;
            let color = AllColor::load(r, version)?;
            let vertex_colors = if r.i32()? == 1 { Some([Color::load(r)?, Color::load(r)?]) } else { None };
            let pos_type = r.i32()?;
            let mut width = None;
            if pos_type == 1 || (pos_type == 0 && version >= 8) {
                width = Some([r.f32()?, r.f32()?]);
            }
            let spline_division = if version >= 13 { r.i32()? } else { 1 };
            if version < 3 {
                r.i32()?;
            }
            if version >= 8 {
                if let Some(w) = &mut width {
                    w[0] *= m;
                    w[1] *= m;
                }
            }
            Kind::Ribbon { uv, time_type, viewpoint_dependent, color, vertex_colors, width, spline_division }
        }
        4 => {
            let order = r.i32()?;
            if version < 3 {
                r.i32()?;
            }
            let billboard = r.i32()?;
            let mut crescent = false;
            let mut fades = [0.; 2];
            let mut angles = (RingScalar::Fixed(0.), RingScalar::Fixed(360.));
            if version >= 15 {
                crescent = r.i32()? == 1;
                if crescent {
                    fades = [r.f32()?, r.f32()?];
                    angles = (RingScalar::load(r, version)?, RingScalar::load(r, version)?);
                }
            }
            let vertex_count = r.i32()?;
            let viewing = RingScalar::load(r, VERSION_15)?;
            if version < 15 {
                crescent = true;
                angles = viewing.legacy_angles();
            }
            let mut outer = RingLocation::load(r)?;
            let mut inner = RingLocation::load(r)?;
            let center_ratio = RingScalar::load(r, version)?;
            let colors = [AllColor::load(r, version)?, AllColor::load(r, version)?, AllColor::load(r, version)?];
            if version < 3 {
                r.i32()?;
            }
            if version >= 8 {
                outer.magnify(m);
                inner.magnify(m);
            }
            Kind::Ring { order, billboard, crescent, fades, angles, vertex_count, outer, inner, center_ratio, colors }
        }
        5 => {
            let procedural = if version >= VERSION_16_ALPHA3 { r.i32()? == 1 } else { false };
            let index;
            if !procedural {
                if version >= 7 {
                    r.f32()?;
                }
                index = r.i32()?;
                if version < 15 {
                    rc.textures[1] = r.i32()?;
                    rc.linear[1] = rc.linear[0];
                    rc.clamp[1] = rc.clamp[0];
                }
            } else {
                index = r.i32()?;
            }
            let billboard = if version >= 12 { r.i32()? } else { 2 };
            if version < 15 && r.i32()? > 0 && !rc.distortion {
                rc.material = crate::render_common::Material::Lighting;
            }
            let culling = r.i32()?;
            let color = AllColor::load(r, version)?;
            if (VERSION_16_ALPHA1..VERSION_16_ALPHA3).contains(&version) && r.i32()? == 1 {
                rc.falloff = Some(crate::render_common::Falloff { blend: r.i32()?, begin: Color::load(r)?, end: Color::load(r)?, pow: r.f32()? });
            }
            Kind::Model { procedural, index, billboard, culling, color }
        }
        6 => {
            let uv = if version >= 15 { TextureUvType::load(r)? } else { TextureUvType::default() };
            let mut sizes = [0f32; 3];
            for s in &mut sizes {
                if r.i32()? == 0 {
                    *s = r.f32()?;
                }
            }
            let spline_division = if version >= 13 { r.i32()? } else { 1 };
            let (smoothing, time_type) = if version >= VERSION_17_ALPHA1 { (r.i32()?, r.i32()?) } else { (0, 0) };
            // Stored left, left-middle, centre, centre-middle, right,
            // right-middle; kept as left, centre, right, then the middles.
            let (l, lm) = (AllColor::load(r, version)?, AllColor::load(r, version)?);
            let (c, cm) = (AllColor::load(r, version)?, AllColor::load(r, version)?);
            let (rr, rm) = (AllColor::load(r, version)?, AllColor::load(r, version)?);
            let colors = Box::new([l, c, rr, lm, cm, rm]);
            if version >= 8 {
                for s in &mut sizes {
                    *s *= m;
                }
            }
            Kind::Track { uv, sizes, spline_division, smoothing, time_type, colors }
        }
        t => bail!("node type {t}"),
    })
}
