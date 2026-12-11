// SPDX-License-Identifier: MPL-2.0
//! Cubism 3/4 model files (`.moc3`): a 64-byte header (magic `MOC3`,
//! version, endianness), a section offset table at 0x40 and, for each kind
//! of object, structure-of-arrays sections addressed by that table. The
//! table order and element types follow the core's reader
//! (`csmReviveMocInPlace` of Cubism Core 4.0.0, the 2019 build shipped with
//! Visual Novel Maker) and agree with the OpenL2D MOC3 description 2.1b.
//!
//! Every section is bounds-checked against the file; a section offset equal
//! to the file length is an empty section (as the core accepts). Versions
//! 4.02 and 5.00 add keyform colours and blend shapes; their sections follow
//! the table order of Cubism Core 5.1.0 (`live2dcubismcore.min.js` of the
//! Cubism SDK for Web), also as the OpenL2D description lists them.
//! Version 6 (Cubism 5.3) adds offscreen parts and packed blend modes; its
//! 15 table entries follow Cubism Core 6.0.1 (SDK for Web 5-r.5), whose
//! header grows to 0x7c0 bytes (the section table to 480 entries).
use anyhow::{Context, Result, bail, ensure};

/// moc3 format versions (header byte 4).
pub const V3_00: u8 = 1;
pub const V3_03: u8 = 2;
pub const V4_00: u8 = 3;
pub const V4_02: u8 = 4;
pub const V5_00: u8 = 5;
pub const V5_03: u8 = 6;

const MAX_COUNT: u32 = 1 << 24;

#[derive(Clone, Debug, Default)]
pub struct Canvas {
    pub pixels_per_unit: f32,
    pub origin: [f32; 2],
    pub size: [f32; 2],
    pub reverse_y: bool,
}

/// Fields shared by the objects driven by a keyform binding.
#[derive(Clone, Debug, Default)]
pub struct Keyed {
    pub keyform_binding: Vec<i32>,
    pub keyform_begin: Vec<i32>,
    pub keyform_count: Vec<i32>,
}

#[derive(Clone, Debug, Default)]
pub struct Parts {
    pub ids: Vec<String>,
    pub keyed: Keyed,
    pub visible: Vec<bool>,
    pub enabled: Vec<bool>,
    pub parent: Vec<i32>,
}

pub const DEFORMER_WARP: u32 = 0;
pub const DEFORMER_ROTATION: u32 = 1;

#[derive(Clone, Debug, Default)]
pub struct Deformers {
    pub ids: Vec<String>,
    pub keyform_binding: Vec<i32>,
    pub visible: Vec<bool>,
    pub enabled: Vec<bool>,
    pub parent_part: Vec<i32>,
    pub parent_deformer: Vec<i32>,
    pub kind: Vec<u32>,
    /// Index into the warp or rotation deformer arrays.
    pub specific: Vec<i32>,
}

#[derive(Clone, Debug, Default)]
pub struct Warps {
    pub keyed: Keyed,
    pub vertex_count: Vec<i32>,
    pub rows: Vec<u32>,
    pub columns: Vec<u32>,
    /// From 3.03: interpolate each cell as a quad instead of two triangles.
    pub quad_source: Vec<bool>,
}

#[derive(Clone, Debug, Default)]
pub struct Rotations {
    pub keyed: Keyed,
    pub base_angle: Vec<f32>,
}

#[derive(Clone, Debug, Default)]
pub struct ArtMeshes {
    pub ids: Vec<String>,
    pub keyed: Keyed,
    pub visible: Vec<bool>,
    pub enabled: Vec<bool>,
    pub parent_part: Vec<i32>,
    pub parent_deformer: Vec<i32>,
    pub texture: Vec<u32>,
    /// Bits 0..2 blend mode (0 normal, 1 additive, 2 multiplicative),
    /// bit 2 double-sided, bit 3 inverted mask.
    pub flags: Vec<u8>,
    pub vertex_count: Vec<i32>,
    pub uv_begin: Vec<i32>,
    pub index_begin: Vec<i32>,
    pub index_count: Vec<i32>,
    pub mask_begin: Vec<i32>,
    pub mask_count: Vec<i32>,
}

#[derive(Clone, Debug, Default)]
pub struct Parameters {
    pub ids: Vec<String>,
    pub max: Vec<f32>,
    pub min: Vec<f32>,
    pub default: Vec<f32>,
    pub repeat: Vec<bool>,
    pub decimal_places: Vec<u32>,
    pub binding_begin: Vec<i32>,
    pub binding_count: Vec<i32>,
}

#[derive(Clone, Debug, Default)]
pub struct RotationKeyforms {
    pub opacity: Vec<f32>,
    pub angle: Vec<f32>,
    pub origin_x: Vec<f32>,
    pub origin_y: Vec<f32>,
    pub scale: Vec<f32>,
    pub reflect_x: Vec<bool>,
    pub reflect_y: Vec<bool>,
}

#[derive(Clone, Debug, Default)]
pub struct DrawOrderGroups {
    pub object_begin: Vec<i32>,
    pub object_count: Vec<i32>,
    pub object_total: Vec<i32>,
    pub max_order: Vec<u32>,
    pub min_order: Vec<u32>,
}

pub const ORDER_OBJECT_MESH: u32 = 0;
pub const ORDER_OBJECT_PART: u32 = 1;

#[derive(Clone, Debug, Default)]
pub struct DrawOrderObjects {
    pub kind: Vec<u32>,
    pub index: Vec<i32>,
    pub self_index: Vec<i32>,
}

#[derive(Clone, Debug, Default)]
pub struct Glue {
    pub ids: Vec<String>,
    pub keyed: Keyed,
    pub mesh_a: Vec<i32>,
    pub mesh_b: Vec<i32>,
    pub info_begin: Vec<i32>,
    pub info_count: Vec<i32>,
}

/// Blend shapes of one kind of target (warp deformers, art meshes; with
/// 5.00 parts, rotation deformers and glue): the target and its range of
/// blend shape keyform bindings.
#[derive(Clone, Debug, Default)]
pub struct BlendShapes {
    pub target: Vec<i32>,
    pub binding_begin: Vec<i32>,
    pub binding_count: Vec<i32>,
}

/// RGB keyform colours.
#[derive(Clone, Debug, Default)]
pub struct Colors {
    pub r: Vec<f32>,
    pub g: Vec<f32>,
    pub b: Vec<f32>,
}

/// The 4.02/5.00 additions (empty before 4.02).
#[derive(Clone, Debug, Default)]
pub struct Extensions {
    /// Per parameter: its editor keys (read for completeness).
    pub parameter_keys_begin: Vec<i32>,
    pub parameter_keys_count: Vec<i32>,
    /// Per warp, rotation and art mesh: the colour of its first keyform
    /// (keyform `k` of the object uses colour `begin + k`).
    pub warp_color_begin: Vec<i32>,
    pub rotation_color_begin: Vec<i32>,
    pub mesh_color_begin: Vec<i32>,
    pub multiply: Colors,
    pub screen: Colors,
    /// Per parameter: 0 normal, 1 blend shape, and its blend shape
    /// parameter bindings.
    pub parameter_type: Vec<u32>,
    pub parameter_blend_begin: Vec<i32>,
    pub parameter_blend_count: Vec<i32>,
    /// Blend shape parameter bindings: keys and the base (neutral) key.
    pub blend_keys_begin: Vec<i32>,
    pub blend_keys_count: Vec<i32>,
    pub blend_base_key: Vec<i32>,
    /// Blend shape keyform bindings: their parameter binding, keyforms (one
    /// per key, in the target's keyform arrays) and constraints.
    pub blend_parameter_binding: Vec<i32>,
    pub blend_keyform_begin: Vec<i32>,
    pub blend_keyform_count: Vec<i32>,
    pub blend_constraint_begin: Vec<i32>,
    pub blend_constraint_count: Vec<i32>,
    pub warp_blend_shapes: BlendShapes,
    pub mesh_blend_shapes: BlendShapes,
    pub constraint_indices: Vec<i32>,
    /// Constraints: a parameter and its (key, weight) curve.
    pub constraint_parameter: Vec<i32>,
    pub constraint_value_begin: Vec<i32>,
    pub constraint_value_count: Vec<i32>,
    pub constraint_keys: Vec<f32>,
    pub constraint_weights: Vec<f32>,
    /// 5.00, per keyform: multiply and screen colour indices (used by blend
    /// shape keyforms).
    pub warp_keyform_multiply: Vec<i32>,
    pub warp_keyform_screen: Vec<i32>,
    pub rotation_keyform_multiply: Vec<i32>,
    pub rotation_keyform_screen: Vec<i32>,
    pub mesh_keyform_multiply: Vec<i32>,
    pub mesh_keyform_screen: Vec<i32>,
    pub part_blend_shapes: BlendShapes,
    pub rotation_blend_shapes: BlendShapes,
    pub glue_blend_shapes: BlendShapes,
    /// 5.3 (v6): see [`Offscreens`].
    pub offscreens: Offscreens,
}

/// 5.3 (v6) offscreen parts: a part with an offscreen draws its subtree
/// into a separate target and composites it with its own opacity, colours,
/// blend mode and masks.
#[derive(Clone, Debug, Default)]
pub struct Offscreens {
    /// Per part: its offscreen, or −1.
    pub part_offscreen: Vec<i32>,
    /// Per art mesh: packed blend mode (colour blend in bits 0..8, alpha
    /// blend in bits 8..16).
    pub mesh_blend: Vec<u32>,
    /// Per offscreen: owner part, constant flags (as drawables' flags),
    /// packed blend mode and its range of `drawable_masks`.
    pub owner: Vec<i32>,
    pub flags: Vec<u8>,
    pub blend: Vec<u32>,
    pub mask_begin: Vec<i32>,
    pub mask_count: Vec<i32>,
    /// Per part keyform: its offscreen keyform, or −1.
    pub part_keyform: Vec<i32>,
    /// Per offscreen keyform: opacity and multiply/screen colour indices.
    pub keyform_opacity: Vec<f32>,
    pub keyform_multiply: Vec<i32>,
    pub keyform_screen: Vec<i32>,
    /// Blend shapes on offscreens (target: offscreen index).
    pub blend_shapes: BlendShapes,
}

#[derive(Clone, Debug, Default)]
pub struct Moc3 {
    pub version: u8,
    pub canvas: Canvas,
    pub parts: Parts,
    pub deformers: Deformers,
    pub warps: Warps,
    pub rotations: Rotations,
    pub meshes: ArtMeshes,
    pub parameters: Parameters,
    /// Part keyform draw orders.
    pub part_draw_order: Vec<f32>,
    pub warp_opacity: Vec<f32>,
    pub warp_position_begin: Vec<i32>,
    pub rotation_keyforms: RotationKeyforms,
    pub mesh_opacity: Vec<f32>,
    pub mesh_draw_order: Vec<f32>,
    pub mesh_position_begin: Vec<i32>,
    /// Keyform coordinates (x, y pairs).
    pub positions: Vec<f32>,
    pub parameter_binding_indices: Vec<i32>,
    pub keyform_binding_begin: Vec<i32>,
    pub keyform_binding_count: Vec<i32>,
    pub parameter_binding_keys_begin: Vec<i32>,
    pub parameter_binding_keys_count: Vec<i32>,
    pub keys: Vec<f32>,
    /// Texture coordinates (u, v pairs).
    pub uvs: Vec<f32>,
    pub position_indices: Vec<i16>,
    pub drawable_masks: Vec<i32>,
    pub draw_order_groups: DrawOrderGroups,
    pub draw_order_objects: DrawOrderObjects,
    pub glue: Glue,
    pub glue_weight: Vec<f32>,
    pub glue_position_index: Vec<i16>,
    pub glue_intensity: Vec<f32>,
    pub extensions: Extensions,
}

struct Reader<'a> {
    b: &'a [u8],
    big: bool,
    /// Next entry of the section offset table.
    table: usize,
}
impl Reader<'_> {
    fn u32_at(&self, at: usize) -> Result<u32> {
        let s: [u8; 4] = self.b.get(at..at + 4).context("moc3 read past the end")?.try_into()?;
        Ok(if self.big { u32::from_be_bytes(s) } else { u32::from_le_bytes(s) })
    }
    /// The next section offset and `n` elements of `size` bytes there.
    fn section(&mut self, n: u32, size: usize) -> Result<&[u8]> {
        let offset = self.u32_at(self.table)? as usize;
        self.table += 4;
        let len = n as usize * size;
        if len == 0 {
            return Ok(&[]);
        }
        ensure!(offset % 4 == 0 || size < 4, "moc3 section offset {offset:#x} misaligned");
        self.b.get(offset..offset + len).with_context(|| format!("moc3 section at {offset:#x} ({len} bytes) outside the file"))
    }
    fn skip(&mut self) {
        self.table += 4;
    }
    fn u32s(&mut self, n: u32) -> Result<Vec<u32>> {
        let big = self.big;
        Ok(self.section(n, 4)?.chunks_exact(4).map(|c| {
            let c: [u8; 4] = c.try_into().unwrap();
            if big { u32::from_be_bytes(c) } else { u32::from_le_bytes(c) }
        }).collect())
    }
    fn i32s(&mut self, n: u32) -> Result<Vec<i32>> {
        Ok(self.u32s(n)?.into_iter().map(|v| v as i32).collect())
    }
    fn f32s(&mut self, n: u32) -> Result<Vec<f32>> {
        let v: Vec<f32> = self.u32s(n)?.into_iter().map(f32::from_bits).collect();
        ensure!(v.iter().all(|x| x.is_finite()), "moc3 non-finite value");
        Ok(v)
    }
    fn bools(&mut self, n: u32) -> Result<Vec<bool>> {
        Ok(self.u32s(n)?.into_iter().map(|v| v != 0).collect())
    }
    fn i16s(&mut self, n: u32) -> Result<Vec<i16>> {
        let big = self.big;
        Ok(self.section(n, 2)?.chunks_exact(2).map(|c| {
            let c: [u8; 2] = c.try_into().unwrap();
            if big { i16::from_be_bytes(c) } else { i16::from_le_bytes(c) }
        }).collect())
    }
    fn bytes(&mut self, n: u32) -> Result<Vec<u8>> {
        Ok(self.section(n, 1)?.to_vec())
    }
    fn ids(&mut self, n: u32) -> Result<Vec<String>> {
        Ok(self.section(n, 64)?.chunks_exact(64).map(|c| {
            let end = c.iter().position(|&b| b == 0).unwrap_or(64);
            String::from_utf8_lossy(&c[..end]).into_owned()
        }).collect())
    }
    fn keyed(&mut self, n: u32) -> Result<Keyed> {
        Ok(Keyed { keyform_binding: self.i32s(n)?, keyform_begin: self.i32s(n)?, keyform_count: self.i32s(n)? })
    }
    fn blend_shapes(&mut self, n: u32) -> Result<BlendShapes> {
        Ok(BlendShapes { target: self.i32s(n)?, binding_begin: self.i32s(n)?, binding_count: self.i32s(n)? })
    }
    fn colors(&mut self, n: u32) -> Result<Colors> {
        Ok(Colors { r: self.f32s(n)?, g: self.f32s(n)?, b: self.f32s(n)? })
    }
}

impl Moc3 {
    pub fn parse(b: &[u8]) -> Result<Self> {
        ensure!(b.len() >= 0x2c0 && &b[..4] == b"MOC3", "not a moc3 file");
        let version = b[4];
        ensure!((V3_00..=V5_03).contains(&version), "moc3 version {version} is not supported (1..=6: 3.00 to 5.3)");
        ensure!(version < V5_03 || b.len() >= 0x7c0, "not a moc3 file");
        let mut r = Reader { b, big: b[5] != 0, table: 0x48 };
        let count_at = r.u32_at(0x40)? as usize;
        let canvas_at = r.u32_at(0x44)? as usize;
        let counts: Vec<u32> = (0..if version >= V5_03 { 38 } else if version >= V5_00 { 35 } else if version >= V4_02 { 32 } else { 23 })
            .map(|i| r.u32_at(count_at + i * 4))
            .collect::<Result<_>>()?;
        ensure!(counts.iter().all(|&c| c <= MAX_COUNT), "moc3 object count over the limit");
        let c = |i: usize| counts[i];
        let (parts, deformers, warps, rotations, meshes, parameters) = (c(0), c(1), c(2), c(3), c(4), c(5));
        let (part_kf, warp_kf, rot_kf, mesh_kf, positions) = (c(6), c(7), c(8), c(9), c(10));
        let (pb_indices, kf_bindings, p_bindings, keys, uvs, pos_indices, masks) = (c(11), c(12), c(13), c(14), c(15), c(16), c(17));
        let (dog, dog_objects, glue, glue_info, glue_kf) = (c(18), c(19), c(20), c(21), c(22));
        let f = |at: usize| -> Result<f32> { Ok(f32::from_bits(r.u32_at(canvas_at + at)?)) };
        let canvas = Canvas {
            pixels_per_unit: f(0)?,
            origin: [f(4)?, f(8)?],
            size: [f(12)?, f(16)?],
            reverse_y: b.get(canvas_at + 20).context("moc3 canvas")? & 1 != 0,
        };
        ensure!(
            canvas.pixels_per_unit.is_finite() && canvas.pixels_per_unit > 0. && canvas.size.iter().all(|v| v.is_finite() && *v > 0.),
            "moc3 canvas"
        );
        let mut m = Moc3 { version, canvas, ..Default::default() };
        r.skip();
        m.parts.ids = r.ids(parts)?;
        m.parts.keyed = r.keyed(parts)?;
        m.parts.visible = r.bools(parts)?;
        m.parts.enabled = r.bools(parts)?;
        m.parts.parent = r.i32s(parts)?;
        r.skip();
        let d = &mut m.deformers;
        d.ids = r.ids(deformers)?;
        d.keyform_binding = r.i32s(deformers)?;
        d.visible = r.bools(deformers)?;
        d.enabled = r.bools(deformers)?;
        d.parent_part = r.i32s(deformers)?;
        d.parent_deformer = r.i32s(deformers)?;
        d.kind = r.u32s(deformers)?;
        d.specific = r.i32s(deformers)?;
        m.warps.keyed = r.keyed(warps)?;
        m.warps.vertex_count = r.i32s(warps)?;
        m.warps.rows = r.u32s(warps)?;
        m.warps.columns = r.u32s(warps)?;
        m.rotations.keyed = r.keyed(rotations)?;
        m.rotations.base_angle = r.f32s(rotations)?;
        for _ in 0..4 {
            r.skip();
        }
        let a = &mut m.meshes;
        a.ids = r.ids(meshes)?;
        a.keyed = r.keyed(meshes)?;
        a.visible = r.bools(meshes)?;
        a.enabled = r.bools(meshes)?;
        a.parent_part = r.i32s(meshes)?;
        a.parent_deformer = r.i32s(meshes)?;
        a.texture = r.u32s(meshes)?;
        a.flags = r.bytes(meshes)?;
        a.vertex_count = r.i32s(meshes)?;
        a.uv_begin = r.i32s(meshes)?;
        a.index_begin = r.i32s(meshes)?;
        a.index_count = r.i32s(meshes)?;
        a.mask_begin = r.i32s(meshes)?;
        a.mask_count = r.i32s(meshes)?;
        r.skip();
        let p = &mut m.parameters;
        p.ids = r.ids(parameters)?;
        p.max = r.f32s(parameters)?;
        p.min = r.f32s(parameters)?;
        p.default = r.f32s(parameters)?;
        p.repeat = r.bools(parameters)?;
        p.decimal_places = r.u32s(parameters)?;
        p.binding_begin = r.i32s(parameters)?;
        p.binding_count = r.i32s(parameters)?;
        m.part_draw_order = r.f32s(part_kf)?;
        m.warp_opacity = r.f32s(warp_kf)?;
        m.warp_position_begin = r.i32s(warp_kf)?;
        let k = &mut m.rotation_keyforms;
        k.opacity = r.f32s(rot_kf)?;
        k.angle = r.f32s(rot_kf)?;
        k.origin_x = r.f32s(rot_kf)?;
        k.origin_y = r.f32s(rot_kf)?;
        k.scale = r.f32s(rot_kf)?;
        k.reflect_x = r.bools(rot_kf)?;
        k.reflect_y = r.bools(rot_kf)?;
        m.mesh_opacity = r.f32s(mesh_kf)?;
        m.mesh_draw_order = r.f32s(mesh_kf)?;
        m.mesh_position_begin = r.i32s(mesh_kf)?;
        m.positions = r.f32s(positions)?;
        m.parameter_binding_indices = r.i32s(pb_indices)?;
        m.keyform_binding_begin = r.i32s(kf_bindings)?;
        m.keyform_binding_count = r.i32s(kf_bindings)?;
        m.parameter_binding_keys_begin = r.i32s(p_bindings)?;
        m.parameter_binding_keys_count = r.i32s(p_bindings)?;
        m.keys = r.f32s(keys)?;
        m.uvs = r.f32s(uvs)?;
        m.position_indices = r.i16s(pos_indices)?;
        m.drawable_masks = r.i32s(masks)?;
        let g = &mut m.draw_order_groups;
        g.object_begin = r.i32s(dog)?;
        g.object_count = r.i32s(dog)?;
        g.object_total = r.i32s(dog)?;
        g.max_order = r.u32s(dog)?;
        g.min_order = r.u32s(dog)?;
        let o = &mut m.draw_order_objects;
        o.kind = r.u32s(dog_objects)?;
        o.index = r.i32s(dog_objects)?;
        o.self_index = r.i32s(dog_objects)?;
        r.skip();
        m.glue.ids = r.ids(glue)?;
        m.glue.keyed = r.keyed(glue)?;
        m.glue.mesh_a = r.i32s(glue)?;
        m.glue.mesh_b = r.i32s(glue)?;
        m.glue.info_begin = r.i32s(glue)?;
        m.glue.info_count = r.i32s(glue)?;
        m.glue_weight = r.f32s(glue_info)?;
        m.glue_position_index = r.i16s(glue_info)?;
        m.glue_intensity = r.f32s(glue_kf)?;
        m.warps.quad_source = if version >= V3_03 { r.bools(warps)? } else { vec![false; warps as usize] };
        if version >= V4_02 {
            let e = &mut m.extensions;
            r.skip();
            e.parameter_keys_begin = r.i32s(parameters)?;
            e.parameter_keys_count = r.i32s(parameters)?;
            e.warp_color_begin = r.i32s(warps)?;
            e.rotation_color_begin = r.i32s(rotations)?;
            e.mesh_color_begin = r.i32s(meshes)?;
            e.multiply = r.colors(c(23))?;
            e.screen = r.colors(c(24))?;
            e.parameter_type = r.u32s(parameters)?;
            e.parameter_blend_begin = r.i32s(parameters)?;
            e.parameter_blend_count = r.i32s(parameters)?;
            e.blend_keys_begin = r.i32s(c(25))?;
            e.blend_keys_count = r.i32s(c(25))?;
            e.blend_base_key = r.i32s(c(25))?;
            e.blend_parameter_binding = r.i32s(c(26))?;
            e.blend_keyform_begin = r.i32s(c(26))?;
            e.blend_keyform_count = r.i32s(c(26))?;
            e.blend_constraint_begin = r.i32s(c(26))?;
            e.blend_constraint_count = r.i32s(c(26))?;
            e.warp_blend_shapes = r.blend_shapes(c(27))?;
            e.mesh_blend_shapes = r.blend_shapes(c(28))?;
            e.constraint_indices = r.i32s(c(29))?;
            e.constraint_parameter = r.i32s(c(30))?;
            e.constraint_value_begin = r.i32s(c(30))?;
            e.constraint_value_count = r.i32s(c(30))?;
            e.constraint_keys = r.f32s(c(31))?;
            e.constraint_weights = r.f32s(c(31))?;
            if version >= V5_00 {
                e.warp_keyform_multiply = r.i32s(warp_kf)?;
                e.warp_keyform_screen = r.i32s(warp_kf)?;
                e.rotation_keyform_multiply = r.i32s(rot_kf)?;
                e.rotation_keyform_screen = r.i32s(rot_kf)?;
                e.mesh_keyform_multiply = r.i32s(mesh_kf)?;
                e.mesh_keyform_screen = r.i32s(mesh_kf)?;
                e.part_blend_shapes = r.blend_shapes(c(32))?;
                e.rotation_blend_shapes = r.blend_shapes(c(33))?;
                e.glue_blend_shapes = r.blend_shapes(c(34))?;
            }
            if version >= V5_03 {
                let o = &mut e.offscreens;
                o.part_offscreen = r.i32s(parts)?;
                o.mesh_blend = r.u32s(meshes)?;
                // Runtime mask pointers of each offscreen.
                r.skip();
                o.owner = r.i32s(c(35))?;
                o.flags = r.bytes(c(35))?;
                o.blend = r.u32s(c(35))?;
                o.mask_begin = r.i32s(c(35))?;
                o.mask_count = r.i32s(c(35))?;
                o.part_keyform = r.i32s(part_kf)?;
                o.keyform_opacity = r.f32s(c(36))?;
                o.keyform_multiply = r.i32s(c(36))?;
                o.keyform_screen = r.i32s(c(36))?;
                o.blend_shapes = r.blend_shapes(c(37))?;
            }
        }
        m.validate()?;
        Ok(m)
    }

    /// Cross-references between sections stay inside their targets.
    fn validate(&self) -> Result<()> {
        fn range(begin: i32, count: i32, len: usize, what: &str) -> Result<()> {
            if count == 0 {
                return Ok(());
            }
            ensure!(begin >= 0 && count > 0 && (begin as usize).checked_add(count as usize).is_some_and(|e| e <= len), "moc3 {what} range {begin}+{count} outside {len}");
            Ok(())
        }
        fn index(i: i32, len: usize, what: &str) -> Result<()> {
            ensure!(i == -1 || (i >= 0 && (i as usize) < len), "moc3 {what} index {i} outside {len}");
            Ok(())
        }
        let kb = self.keyform_binding_begin.len();
        let keyed = |k: &Keyed, kf: usize, what: &str| -> Result<()> {
            for i in 0..k.keyform_binding.len() {
                index(k.keyform_binding[i], kb, what)?;
                range(k.keyform_begin[i], k.keyform_count[i], kf, what)?;
            }
            Ok(())
        };
        keyed(&self.parts.keyed, self.part_draw_order.len(), "part keyform")?;
        keyed(&self.warps.keyed, self.warp_opacity.len(), "warp keyform")?;
        keyed(&self.rotations.keyed, self.rotation_keyforms.opacity.len(), "rotation keyform")?;
        keyed(&self.meshes.keyed, self.mesh_opacity.len(), "art mesh keyform")?;
        keyed(&self.glue.keyed, self.glue_intensity.len(), "glue keyform")?;
        for i in 0..kb {
            range(self.keyform_binding_begin[i], self.keyform_binding_count[i], self.parameter_binding_indices.len(), "keyform binding")?;
        }
        for &i in &self.parameter_binding_indices {
            index(i, self.parameter_binding_keys_begin.len(), "parameter binding")?;
            ensure!(i >= 0, "moc3 parameter binding index");
        }
        for i in 0..self.parameter_binding_keys_begin.len() {
            range(self.parameter_binding_keys_begin[i], self.parameter_binding_keys_count[i], self.keys.len(), "binding keys")?;
        }
        let p = &self.parameters;
        for i in 0..p.ids.len() {
            range(p.binding_begin[i], p.binding_count[i], self.parameter_binding_keys_begin.len(), "parameter bindings")?;
            ensure!(p.min[i] <= p.max[i], "moc3 parameter {} range", p.ids[i]);
        }
        for i in 0..self.parts.parent.len() {
            index(self.parts.parent[i], self.parts.ids.len(), "part parent")?;
        }
        let d = &self.deformers;
        for i in 0..d.ids.len() {
            index(d.parent_part[i], self.parts.ids.len(), "deformer part")?;
            index(d.parent_deformer[i], d.ids.len(), "deformer parent")?;
            match d.kind[i] {
                DEFORMER_WARP => index(d.specific[i], self.warps.rows.len(), "warp deformer")?,
                DEFORMER_ROTATION => index(d.specific[i], self.rotations.base_angle.len(), "rotation deformer")?,
                k => bail!("moc3 deformer {} has unknown type {k}", d.ids[i]),
            }
            ensure!(d.specific[i] >= 0, "moc3 deformer specific index");
        }
        let points = self.positions.len() / 2;
        for i in 0..self.warps.rows.len() {
            let (r, c) = (self.warps.rows[i] as usize, self.warps.columns[i] as usize);
            ensure!(r > 0 && c > 0 && (r + 1) * (c + 1) == self.warps.vertex_count[i] as usize, "moc3 warp grid");
            let k = &self.warps.keyed;
            for f in k.keyform_begin[i]..k.keyform_begin[i] + k.keyform_count[i] {
                range(self.warp_position_begin[f as usize] / 2, self.warps.vertex_count[i], points, "warp positions")?;
            }
        }
        let a = &self.meshes;
        for i in 0..a.ids.len() {
            index(a.parent_part[i], self.parts.ids.len(), "art mesh part")?;
            index(a.parent_deformer[i], d.ids.len(), "art mesh deformer")?;
            range(a.uv_begin[i] / 2, a.vertex_count[i], self.uvs.len() / 2, "art mesh uvs")?;
            range(a.index_begin[i], a.index_count[i], self.position_indices.len(), "art mesh indices")?;
            range(a.mask_begin[i], a.mask_count[i], self.drawable_masks.len(), "art mesh masks")?;
            ensure!(a.index_count[i] % 3 == 0, "moc3 art mesh index count");
            let n = a.vertex_count[i];
            let begin = a.index_begin[i].max(0) as usize;
            ensure!(
                self.position_indices[begin..begin + a.index_count[i] as usize].iter().all(|&v| v >= 0 && i32::from(v) < n),
                "moc3 art mesh {} index outside its vertices",
                a.ids[i]
            );
            for f in a.keyed.keyform_begin[i]..a.keyed.keyform_begin[i] + a.keyed.keyform_count[i] {
                range(self.mesh_position_begin[f as usize] / 2, n, points, "art mesh positions")?;
            }
        }
        for &m in &self.drawable_masks {
            index(m, a.ids.len(), "mask")?;
        }
        let o = &self.draw_order_objects;
        for i in 0..o.kind.len() {
            match o.kind[i] {
                ORDER_OBJECT_MESH => index(o.index[i], a.ids.len(), "draw order mesh")?,
                ORDER_OBJECT_PART => index(o.index[i], self.parts.ids.len(), "draw order part")?,
                k => bail!("moc3 draw order object type {k}"),
            }
            index(o.self_index[i], self.draw_order_groups.object_begin.len(), "draw order group")?;
        }
        for i in 0..self.draw_order_groups.object_begin.len() {
            range(self.draw_order_groups.object_begin[i], self.draw_order_groups.object_count[i], o.kind.len(), "draw order group")?;
        }
        let g = &self.glue;
        for i in 0..g.ids.len() {
            index(g.mesh_a[i], a.ids.len(), "glue mesh")?;
            index(g.mesh_b[i], a.ids.len(), "glue mesh")?;
            range(g.info_begin[i], g.info_count[i], self.glue_weight.len(), "glue info")?;
        }
        if self.version >= V4_02 {
            self.validate_extensions()?;
        }
        Ok(())
    }

    /// 4.02/5.00 cross-references: colour indices of every keyform, blend
    /// shape bindings, their keyforms (one per key) and constraints.
    fn validate_extensions(&self) -> Result<()> {
        fn range(begin: i32, count: i32, len: usize, what: &str) -> Result<()> {
            ensure!(
                count >= 0 && (count == 0 || (begin >= 0 && (begin as usize).checked_add(count as usize).is_some_and(|e| e <= len))),
                "moc3 {what} range {begin}+{count} outside {len}"
            );
            Ok(())
        }
        fn index(i: i32, len: usize, what: &str) -> Result<()> {
            ensure!(i >= 0 && (i as usize) < len, "moc3 {what} index {i} outside {len}");
            Ok(())
        }
        let e = &self.extensions;
        let colors = e.multiply.r.len();
        ensure!(e.screen.r.len() == colors, "moc3 multiply and screen colour counts differ");
        for (keyed, begin, what) in [
            (&self.warps.keyed, &e.warp_color_begin, "warp colours"),
            (&self.rotations.keyed, &e.rotation_color_begin, "rotation colours"),
            (&self.meshes.keyed, &e.mesh_color_begin, "art mesh colours"),
        ] {
            for i in 0..begin.len() {
                range(begin[i], keyed.keyform_count[i], colors, what)?;
            }
        }
        let p = &self.parameters;
        for i in 0..p.ids.len() {
            ensure!(e.parameter_type[i] <= 1, "moc3 parameter {} has unknown type {}", p.ids[i], e.parameter_type[i]);
            range(e.parameter_blend_begin[i], e.parameter_blend_count[i], e.blend_keys_begin.len(), "parameter blend shape bindings")?;
            range(e.parameter_keys_begin[i], e.parameter_keys_count[i], self.keys.len(), "parameter keys")?;
        }
        for i in 0..e.blend_keys_begin.len() {
            range(e.blend_keys_begin[i], e.blend_keys_count[i], self.keys.len(), "blend shape keys")?;
            ensure!(e.blend_keys_count[i] == 0 || (0..e.blend_keys_count[i]).contains(&e.blend_base_key[i]), "moc3 blend shape base key");
        }
        for i in 0..e.constraint_parameter.len() {
            index(e.constraint_parameter[i], p.ids.len(), "constraint parameter")?;
            range(e.constraint_value_begin[i], e.constraint_value_count[i], e.constraint_keys.len(), "constraint values")?;
        }
        for &c in &e.constraint_indices {
            index(c, e.constraint_parameter.len(), "constraint")?;
        }
        for k in 0..e.blend_parameter_binding.len() {
            let pb = e.blend_parameter_binding[k];
            index(pb, e.blend_keys_begin.len(), "blend shape parameter binding")?;
            // The keyform slots reach the last key of the binding.
            ensure!(e.blend_keyform_count[k] >= e.blend_keys_count[pb as usize], "moc3 blend shape keyform binding {k} has fewer keyforms than keys");
            range(e.blend_constraint_begin[k], e.blend_constraint_count[k], e.constraint_indices.len(), "blend shape constraints")?;
        }
        if self.version >= V5_03 {
            let o = &e.offscreens;
            let offscreens = o.owner.len();
            for &i in &o.part_offscreen {
                ensure!(i == -1 || (i >= 0 && (i as usize) < offscreens), "moc3 part offscreen index {i} outside {offscreens}");
            }
            for i in 0..offscreens {
                index(o.owner[i], self.parts.ids.len(), "offscreen owner")?;
                ensure!(o.part_offscreen[o.owner[i] as usize] == i as i32, "moc3 offscreen {i} is not its owner's offscreen");
                range(o.mask_begin[i], o.mask_count[i], self.drawable_masks.len(), "offscreen masks")?;
            }
            let keyforms = o.keyform_opacity.len();
            for &k in &o.part_keyform {
                ensure!(k == -1 || (k >= 0 && (k as usize) < keyforms), "moc3 part keyform offscreen index {k} outside {keyforms}");
            }
            for k in 0..keyforms {
                index(o.keyform_multiply[k], colors, "offscreen multiply colour")?;
                index(o.keyform_screen[k], colors, "offscreen screen colour")?;
            }
            // An offscreen owner's keyforms all carry offscreen keyforms.
            for &p in &o.owner {
                let p = p as usize;
                let k = &self.parts.keyed;
                for f in k.keyform_begin[p]..k.keyform_begin[p] + k.keyform_count[p] {
                    ensure!(o.part_keyform[f as usize] >= 0, "moc3 offscreen owner {} keyform {f} has no offscreen keyform", self.parts.ids[p]);
                }
            }
            for i in 0..o.blend_shapes.target.len() {
                index(o.blend_shapes.target[i], offscreens, "offscreen blend shape")?;
                range(o.blend_shapes.binding_begin[i], o.blend_shapes.binding_count[i], e.blend_parameter_binding.len(), "blend shape bindings")?;
                for k in o.blend_shapes.binding_begin[i].max(0)..o.blend_shapes.binding_begin[i].max(0) + o.blend_shapes.binding_count[i] {
                    range(e.blend_keyform_begin[k as usize], e.blend_keyform_count[k as usize], keyforms, "offscreen blend shape keyforms")?;
                }
            }
        }
        let v5 = self.version >= V5_00;
        let warp_points = |f: usize, n: i32| range(self.warp_position_begin[f] / 2, n, self.positions.len() / 2, "warp blend shape positions");
        let mesh_points = |f: usize, n: i32| range(self.mesh_position_begin[f] / 2, n, self.positions.len() / 2, "art mesh blend shape positions");
        let rotation_kf = self.rotation_keyforms.opacity.len();
        let kinds: [(&BlendShapes, usize, usize, &str); 5] = [
            (&e.warp_blend_shapes, self.warps.rows.len(), self.warp_opacity.len(), "warp"),
            (&e.mesh_blend_shapes, self.meshes.ids.len(), self.mesh_opacity.len(), "art mesh"),
            (&e.part_blend_shapes, self.parts.ids.len(), self.part_draw_order.len(), "part"),
            (&e.rotation_blend_shapes, self.rotations.base_angle.len(), rotation_kf, "rotation"),
            (&e.glue_blend_shapes, self.glue.ids.len(), self.glue_intensity.len(), "glue"),
        ];
        for (kind, (shapes, targets, keyforms, what)) in kinds.into_iter().enumerate() {
            for i in 0..shapes.target.len() {
                index(shapes.target[i], targets, what)?;
                range(shapes.binding_begin[i], shapes.binding_count[i], e.blend_parameter_binding.len(), "blend shape bindings")?;
                let t = shapes.target[i] as usize;
                for k in shapes.binding_begin[i].max(0)..shapes.binding_begin[i].max(0) + shapes.binding_count[i] {
                    let k = k as usize;
                    range(e.blend_keyform_begin[k], e.blend_keyform_count[k], keyforms, "blend shape keyforms")?;
                    for f in e.blend_keyform_begin[k]..e.blend_keyform_begin[k] + e.blend_keyform_count[k] {
                        let f = f as usize;
                        match kind {
                            0 => warp_points(f, self.warps.vertex_count[t])?,
                            1 => mesh_points(f, self.meshes.vertex_count[t])?,
                            _ => {}
                        }
                        if v5 {
                            let (m, s) = match kind {
                                0 => (e.warp_keyform_multiply[f], e.warp_keyform_screen[f]),
                                1 => (e.mesh_keyform_multiply[f], e.mesh_keyform_screen[f]),
                                3 => (e.rotation_keyform_multiply[f], e.rotation_keyform_screen[f]),
                                _ => (0, 0),
                            };
                            if kind != 2 && kind != 4 {
                                index(m, colors, "blend shape multiply colour")?;
                                index(s, colors, "blend shape screen colour")?;
                            }
                        }
                    }
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    /// The Cubism sample models of a local CubismWebSamples checkout
    /// (Live2D Free Material License: used locally, never committed).
    #[test]
    #[ignore = "requires local/reference/CubismWebSamples (sample models are not distributed)"]
    fn sample_models_parse() {
        let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../../local/reference/CubismWebSamples/Samples/Resources");
        for name in ["Haru", "Hiyori", "Mark", "Natori", "Rice", "Wanko", "Mao", "Ren"] {
            let b = std::fs::read(format!("{root}/{name}/{name}.moc3")).unwrap();
            let m = Moc3::parse(&b).unwrap_or_else(|e| panic!("{name}: {e:#}"));
            eprintln!("{name}: v{} {} parameters, {} parts, {} meshes, {} deformers", m.version, m.parameters.ids.len(), m.parts.ids.len(), m.meshes.ids.len(), m.deformers.ids.len());
        }
    }
}
