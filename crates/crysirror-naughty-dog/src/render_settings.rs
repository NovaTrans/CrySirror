// SPDX-License-Identifier: MPL-2.0
//! Per-area render settings, `dc1.psarc/render-settings.bin`.
//!
//! The module holds 238 `render-settings-2` records named
//! `*AREA-render-settings-NN*` (`*%s-render-settings-%02i*`, `sub_1271E4`).
//! Trigger regions select them with a `render-settings` entry (`StringId`
//! value, `menu-temple-ingame10`'s region names
//! `*menu-temple-render-settings-01*`); cutscenes call
//! `set-render-settings`. Field names and offsets come from the module's
//! `render-settings-menu-entries` (records `{":name", offset, type, step,
//! step, min, max}` per group) and the group bases from the EBOOT's
//! settings writer (`sub_123C1C`): lighting at 0 (`:ambient-scale` +0xcc),
//! particles at 0x440 (tint, ambient, light-scale and shadow-colour RGBI), the
//! tonemap at 0x4b0, `:fog` at 0x1b0 and `:sky-fog` at 0x3d0 (the writer
//! prints both groups from these offsets). The fog writer (`sub_7587F8`)
//! turns the group into the shader terms of a Gaussian fog: opacity
//! `density·(1 − exp(−(max((w − start)/range, 0)·max(1 − (y −
//! height-start)/height-range, 0))²))` at view depth `w` and height `y`,
//! `density` applying only with a multiplier of at least 1. Other groups
//! (shadow, sky-fog, wind, sky, skydome, rain, environment) are
//! not mapped.
use crate::dc::Dc;
use anyhow::Result;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tonemap {
    /// Native method at +0x4b0. None denotes an unresolved cross-method blend.
    pub exposure_method: Option<u32>,
    pub light_range: [f32; 2],
    pub manual_exposure: f32,
    pub adaption_time: f32,
    pub set_point: f32,
    pub white: f32,
    pub shoulder: f32,
    pub linear: f32,
    pub angle: f32,
    pub toe: f32,
    pub toe_numerator: f32,
    pub toe_denominator: f32,
    pub exposure_bias: f32,
}

/// Authored input levels, adjustments, and output controls, kept separate
/// until interpolation (these are not the particle tint or sun).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PostTint { fields: [[f32; 3]; 7] }
impl PostTint {
    /// Retail PPU 0x7833f8..0x7834c4 writes RGB scale and offset for the
    /// final post program, which consumes them after combining sharp/blur
    /// and bloom and before its filmic curve. The final multiply is not
    /// folded into the offset term.
    pub fn affine(self) -> Option<([f32; 3], [f32; 3])> {
        let [max, min, max_adj, min_adj, base, final_mul, final_add] = self.fields;
        let mut gain = [0.;3]; let mut offset = [0.;3];
        for i in 0..3 {
            let lo = min[i] + min_adj[i];
            let input_scale = base[i] / ((max[i] + max_adj[i]) - lo);
            gain[i] = input_scale * final_mul[i];
            offset[i] = final_add[i] - input_scale * (lo * base[i]);
            if !gain[i].is_finite() || !offset[i].is_finite() { return None; }
        }
        Some((gain,offset))
    }
}

/// The `:fog` group (record +0x1b0).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fog {
    pub colour: [f32; 3],
    pub multiplier: f32,
    pub distance_start: f32,
    pub distance_range: f32,
    pub height_start: f32,
    pub height_range: f32,
    pub density: f32,
    pub noise_strength: f32,
    pub noise_far_range: [f32;3],
    pub noise_near_range: [f32;3],
    pub noise_far_speed: [f32;3],
    pub noise_near_speed: [f32;3],
    pub noise_near_fade: f32,
    pub noise_floor_start:f32,
    pub noise_floor_range:f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RenderSettings {
    pub particle_layer_distances:[f32;2],
    pub particle_edge_fixing_amount:f32,
    /// First light-info in the lighting group (the sun), before normalization.
    pub sun_direction: [f32; 3],
    pub sun_colour: [f32; 3],
    pub sun_intensity: f32,
    pub sun_shadow_distance: f32,
    /// Authored final cascade. Explicit split arrays override the nominal shadow range.
    pub sun_shadow_end: f32,
    pub ambient_scale: f32,
    /// Misc group +0, material vertex uniform g_basis3InGameScalar.
    pub baked_vertex_scale: f32,
    /// PPU 0x75915c: RGB multiplied by intensity, followed by signed angular endpoints.
    /// Keep raw intensities during area blends; multiply when installing the environment.
    pub snow_rim_irgb: [f32; 4],
    pub snow_scatter_irgb: [f32; 4],
    pub snow_angles: [f32; 4],
    /// Values authored for the particle system, **not** a screen grade or a
    /// material multiplier for the world sun. RGB × intensity.
    pub particle_tint: [f32; 3],
    pub particle_ambient: [f32; 3],
    pub particle_light_scale: [f32; 3],
    pub particle_shadow_colour: [f32; 3],
    pub fog: Fog,
    /// +0x218 floor density relative to regular density; independent sky +0x3d0..3f0.
    pub floor_density_scale:f32,
    pub sky_fog:[f32;9],
    pub tonemap: Tonemap,
    pub post_tint: PostTint,
    /// Authored fraction of scene luminance mixed in before per-channel levels (native +0x598).
    pub post_desaturation: f32,
    pub dof: crysirror_scene::view::DepthOfField,
}

const LIGHTING_AMBIENT_SCALE: u32 = 0xcc;
const PARTICLES: u32 = 0x440;
const TONEMAP: u32 = 0x4b0;
const FOG: u32 = 0x1b0;

/// The record named `name` (a `StringId`) of the loaded `render-settings`
/// module.
pub fn read(dc: &Dc, name: u32) -> Result<Option<RenderSettings>> {
    let Some(module) = dc.module(crate::dc::sid("render-settings")) else { return Ok(None) };
    let Some(at) = module.entries.iter().find(|(n, _)| *n == name).map(|(_, a)| *a) else { return Ok(None) };
    let m = &dc.mem;
    if m.type_of(at).ok() != Some(crate::dc::sid("render-settings-2")) {
        return Ok(None);
    }
    let f = |o: u32| m.f32(at + o);
    let rgbi = |o: u32| -> Result<[f32; 3]> {
        let i = f(o + 12)?;
        Ok([f(o)? * i, f(o + 4)? * i, f(o + 8)? * i])
    };
    let t = |o: u32| f(TONEMAP + o);
    // PPU 0x783594: the authored override factor is shared with streak DOF.
    // The radius (+0x5d8) is not read by the retail spatial post job.
    let override_factor = f(0x5a8)?;
    let mix = |a: u32, b: u32| -> Result<f32> { Ok(f(a)?*(1.-override_factor)+f(b)?*override_factor) };
    let dof_strength=f(0x5dc)?;
    let profile = [f(0x5e0)?,f(0x5e4)?,f(0x5e8)?,f(0x5ec)?];
    let g1=[1.,0.96545446,0.86881495,0.72876328,0.56978279,0.41523677,0.28206292,0.17859112,0.10539921];
    let g2=[1.,0.93210244,0.75483954,0.53109598,0.32465246,0.17242162,0.079559513,0.031894792,0.011108996];
    let dof=crysirror_scene::view::DepthOfField{
        distances:[mix(0x600,0x624)?,mix(0x604,0x628)?,mix(0x608,0x62c)?,mix(0x60c,0x630)?],
        strengths:[mix(0x5f0,0x614)?*dof_strength,mix(0x5fc,0x620)?*dof_strength].map(|v|v.max(0.)),
        kernel:std::array::from_fn(|i|(profile[0]*g1[i]+profile[1]*g2[i]+profile[2]*(9-i) as f32/9.+profile[3]).max(0.)),
    };
    Ok(Some(RenderSettings {
        particle_layer_distances:[f(0x49c)?,f(0x4a0)?],
        particle_edge_fixing_amount:f(0x828)?,
        dof,
        sun_direction: [f(0x20)?, f(0x24)?, f(0x28)?],
        sun_colour: [f(0)?, f(4)?, f(8)?],
        sun_intensity: f(0xc)?,
        sun_shadow_distance: f(0xc0)?,
        // PPU 0x7a48a0: boundaries[0] is the near clip; entries 1..=count
        // come from authored distances or from weights normalised to range.
        sun_shadow_end: match (m.u32(at + 0x164)?, m.u32(at + 0x168)?) {
            (n @ 1..=4, 1) => f(0x16c + 4*(n-1))?,
            _ => f(0xc0)?.min(f(0x7e4)?).min(1000.),
        },
        ambient_scale: f(LIGHTING_AMBIENT_SCALE)?,
        baked_vertex_scale: f(0x7e0)?,
        snow_rim_irgb: [f(0x7a8)?,f(0x7ac)?,f(0x7b0)?,f(0x7b4)?],
        snow_scatter_irgb:[f(0x7b8)?,f(0x7bc)?,f(0x7c0)?,f(0x7c4)?],
        snow_angles:[f(0x7c8)?,f(0x7cc)?,f(0x7d0)?,f(0x7d4)?],
        particle_tint: rgbi(PARTICLES)?,
        particle_ambient: rgbi(PARTICLES + 0x20)?,
        particle_light_scale: rgbi(PARTICLES + 0x30)?,
        particle_shadow_colour: rgbi(PARTICLES + 0x40)?,
        floor_density_scale:f(0x218)?,
        sky_fog:[f(0x3d0)?,f(0x3d4)?,f(0x3d8)?,f(0x3dc)?,f(0x3e0)?,f(0x3e4)?,f(0x3e8)?,f(0x3ec)?,f(0x3f0)?],
        fog: Fog {
            colour: [f(FOG)?, f(FOG + 4)?, f(FOG + 8)?],
            multiplier: f(FOG + 0xc)?,
            distance_start: f(FOG + 0x10)?,
            distance_range: f(FOG + 0x14)?,
            height_start: f(FOG + 0x18)?,
            height_range: f(FOG + 0x1c)?,
            density: f(FOG + 0x20)?,
            noise_strength: f(0x1d8)?,
            noise_far_range: [f(0x1dc)?,f(0x1e0)?,f(0x1e4)?],
            noise_far_speed: [f(0x1e8)?,f(0x1ec)?,f(0x1f0)?],
            noise_near_fade:f(0x1fc)?,
            noise_floor_start:f(0x1f4)?,
            noise_floor_range:f(0x1f8)?,
            noise_near_range: [f(0x200)?,f(0x204)?,f(0x208)?],
            noise_near_speed: [f(0x20c)?,f(0x210)?,f(0x214)?],
        },
        post_desaturation: f(0x598)?,
        post_tint: {
            let rgb = |o| -> Result<[f32;3]> { Ok([f(o)?, f(o+4)?, f(o+8)?]) };
            PostTint { fields: [rgb(0x520)?, rgb(0x530)?, rgb(0x540)?, rgb(0x550)?,
                                rgb(0x560)?, rgb(0x580)?, rgb(0x58c)?] }
        },
        tonemap: Tonemap {
            exposure_method: Some(m.u32(at + TONEMAP)?),
            light_range: [t(4)?, t(8)?],
            manual_exposure: t(0xc)?,
            adaption_time: t(0x14)?,
            set_point: t(0x18)?,
            white: t(0x20)?,
            shoulder: t(0x24)?,
            linear: t(0x28)?,
            angle: t(0x2c)?,
            toe: t(0x30)?,
            toe_numerator: t(0x34)?,
            toe_denominator: t(0x38)?,
            exposure_bias: t(0x3c)?,
        },
    }))
}

fn mix3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
}

impl RenderSettings {
    /// Group-2 forward shader bank, PPU 7588d0..758980, plus independent
    /// particle tint and ambient. FP73 reads only floor.zw, density.xy and
    /// fog.rgb. Do not substitute generic Gaussian/post fog or clamp a
    /// negative start distance. Degenerate ranges remain unclassified.
    pub fn particle_field_lighting(&self)->Option<crysirror_scene::view::ParticleFieldLighting>{
        let f=self.fog;
        if [f.distance_range,f.height_range,f.noise_floor_range].iter().any(|v|!v.is_finite() || *v==0.){return None}
        let a=f32::from_bits(0x3f99be61)/f.distance_range;
        let density=if f.multiplier<1.{0.}else{f.density};
        let v=crysirror_scene::view::ParticleFieldLighting{tint:self.particle_tint,ambient:self.particle_ambient,fog_scatter_add:f.noise_strength*0.5,
            range:[a,-f.distance_start*a,-1./f.height_range,f.height_start/f.height_range+1.],
            floor_height:[-1./f.noise_floor_range,f.noise_floor_start/f.noise_floor_range+1.],
            density:[density,1.-density],fog_color:f.colour};
        v.finite().then_some(v)
    }

    /// Separate group-6 post bank (77C374), not the group-2 forward/particle
    /// bank. The normal preset gates regular density on *exactly* one at
    /// +0x1bc; remote density uses >=1 at +0x3dc and its own debug veto.
    pub fn post_fog(&self)->Option<crysirror_scene::view::PostFogLayers>{
        let f=self.fog;
        let [r,g,b,enabled,start,range,height,height_range,remote_density]=self.sky_fog;
        if [f.distance_range,f.height_range,f.noise_floor_range,range,height_range].iter().any(|x| !x.is_finite()||*x==0.){return None}
        let a=f32::from_bits(0x3f99be61)/f.distance_range;
        let s=f32::from_bits(0x3f99be61)/range;
        let density=if f.multiplier==1.{f.density}else{0.};
        let floor=(density*self.floor_density_scale).min(1.);
        let data=crysirror_scene::view::PostFogLayers{
            range:[a,-f.distance_start*a,-1./f.height_range,1.+f.height_start/f.height_range],
            floor_height:[-1./f.noise_floor_range,1.+f.noise_floor_start/f.noise_floor_range],
            density:[density,1.-density,floor,1.-floor],color:f.colour,
            remote_range:[s,-start*s,-1./height_range,1.+height/height_range],
            remote_density:if enabled>=1.{remote_density}else{0.},remote_color:[r,g,b],
        };
        data.finite().then_some(data)
    }

    /// Field-wise blend toward `other` (`set-render-settings a b t`,
    /// `sub_127BA4`).
    pub fn blend(&self, other: &Self, t: f32) -> Self {
        let m = |a: f32, b: f32| a + (b - a) * t;
        let (a, b) = (&self.tonemap, &other.tonemap);
        let (fa, fb) = (&self.fog, &other.fog);
        Self {
            sun_direction: mix3(self.sun_direction, other.sun_direction, t),
            sun_colour: mix3(self.sun_colour, other.sun_colour, t),
            sun_intensity: m(self.sun_intensity, other.sun_intensity),
            sun_shadow_distance: m(self.sun_shadow_distance, other.sun_shadow_distance),
            sun_shadow_end: m(self.sun_shadow_end, other.sun_shadow_end),
            ambient_scale: m(self.ambient_scale, other.ambient_scale),
            baked_vertex_scale: m(self.baked_vertex_scale, other.baked_vertex_scale),
            snow_rim_irgb: std::array::from_fn(|i|m(self.snow_rim_irgb[i],other.snow_rim_irgb[i])),
            snow_scatter_irgb: std::array::from_fn(|i|m(self.snow_scatter_irgb[i],other.snow_scatter_irgb[i])),
            snow_angles: std::array::from_fn(|i|m(self.snow_angles[i],other.snow_angles[i])),
            post_desaturation: self.post_desaturation+(other.post_desaturation-self.post_desaturation)*t,
            post_tint: PostTint { fields: std::array::from_fn(|i|
                mix3(self.post_tint.fields[i],other.post_tint.fields[i],t)) },
            particle_tint: mix3(self.particle_tint, other.particle_tint, t),
            particle_layer_distances:std::array::from_fn(|i|m(self.particle_layer_distances[i],other.particle_layer_distances[i])),
            particle_edge_fixing_amount:m(self.particle_edge_fixing_amount,other.particle_edge_fixing_amount),
            particle_ambient: mix3(self.particle_ambient, other.particle_ambient, t),
            particle_light_scale: mix3(self.particle_light_scale, other.particle_light_scale, t),
            particle_shadow_colour: mix3(self.particle_shadow_colour, other.particle_shadow_colour, t),
            floor_density_scale:m(self.floor_density_scale,other.floor_density_scale),
            sky_fog:std::array::from_fn(|i|m(self.sky_fog[i],other.sky_fog[i])),
            fog: Fog {
                colour: mix3(fa.colour, fb.colour, t),
                multiplier: m(fa.multiplier, fb.multiplier),
                distance_start: m(fa.distance_start, fb.distance_start),
                distance_range: m(fa.distance_range, fb.distance_range),
                height_start: m(fa.height_start, fb.height_start),
                height_range: m(fa.height_range, fb.height_range),
                density: m(fa.density, fb.density),
                noise_strength:m(fa.noise_strength,fb.noise_strength),
                noise_near_fade:m(fa.noise_near_fade,fb.noise_near_fade),
                noise_floor_start:m(fa.noise_floor_start,fb.noise_floor_start),
                noise_floor_range:m(fa.noise_floor_range,fb.noise_floor_range),
                noise_far_range:mix3(fa.noise_far_range,fb.noise_far_range,t),
                noise_near_range:mix3(fa.noise_near_range,fb.noise_near_range,t),
                noise_far_speed:mix3(fa.noise_far_speed,fb.noise_far_speed,t),
                noise_near_speed:mix3(fa.noise_near_speed,fb.noise_near_speed,t),
            },
            dof: crysirror_scene::view::DepthOfField{
                distances:std::array::from_fn(|i|m(self.dof.distances[i],other.dof.distances[i])),
                strengths:std::array::from_fn(|i|m(self.dof.strengths[i],other.dof.strengths[i])),
                kernel:std::array::from_fn(|i|m(self.dof.kernel[i],other.dof.kernel[i])),
            },
            tonemap: Tonemap {
                // Do not assume which disparate method the original chooses
                // partway through a scripted transition.
                exposure_method: if a.exposure_method == b.exposure_method || t <= 0. { a.exposure_method }
                    else if t >= 1. { b.exposure_method } else { None },
                light_range: [m(a.light_range[0], b.light_range[0]), m(a.light_range[1], b.light_range[1])],
                manual_exposure: m(a.manual_exposure, b.manual_exposure),
                adaption_time: m(a.adaption_time, b.adaption_time),
                set_point: m(a.set_point, b.set_point),
                white: m(a.white, b.white),
                shoulder: m(a.shoulder, b.shoulder),
                linear: m(a.linear, b.linear),
                angle: m(a.angle, b.angle),
                toe: m(a.toe, b.toe),
                toe_numerator: m(a.toe_numerator, b.toe_numerator),
                toe_denominator: m(a.toe_denominator, b.toe_denominator),
                exposure_bias: m(a.exposure_bias, b.exposure_bias),
            },
        }
    }
}
