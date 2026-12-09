// SPDX-License-Identifier: MPL-2.0
//! Program draws: geometry drawn by client-supplied shader programs (WGSL
//! translated from original bytecode) instead of the PBR material model.
//! The immutable part (stages, vertex streams, indices, binding layout)
//! is an uploaded package asset; constant data, textures, samplers and
//! fixed-function state are per entity and replaceable (`set_program`).
//!
//! The package is a GLB container: its JSON carries
//! `extras.crysirror_program` ([`ProgramPackage`]) and the BIN chunk the
//! vertex and index data it addresses by byte range.
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};

/// Vertex attribute format of a stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AttributeFormat {
    Float32x1,
    Float32x2,
    Float32x3,
    Float32x4,
    Uint32x4,
    Sint32x4,
    Unorm8x4,
}

impl AttributeFormat {
    pub fn size(self) -> u32 {
        match self {
            Self::Float32x1 => 4,
            Self::Float32x2 => 8,
            Self::Float32x3 => 12,
            Self::Float32x4 | Self::Uint32x4 | Self::Sint32x4 => 16,
            Self::Unorm8x4 => 4,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Attribute {
    pub location: u32,
    pub format: AttributeFormat,
    pub offset: u32,
}

/// One vertex buffer: `stride` bytes per vertex from `bytes` of the BIN chunk.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VertexStream {
    pub stride: u32,
    pub attributes: Vec<Attribute>,
    /// Byte range in the BIN chunk.
    pub bytes: [u32; 2],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextureKind {
    D1,
    D2,
    D2Array,
    D3,
    Cube,
    CubeArray,
    D2Multisampled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextureSample {
    Float,
    Sint,
    Uint,
    Depth,
}

/// A binding a program stage declares.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum BindingLayout {
    /// Constant buffer of `size` 16-byte registers.
    Uniform { group: u32, binding: u32, size: u32 },
    Texture { group: u32, binding: u32, dim: TextureKind, sample: TextureSample },
    /// Read-only storage buffer of 32-bit words.
    Storage { group: u32, binding: u32 },
    Sampler { group: u32, binding: u32, comparison: bool },
}

impl BindingLayout {
    pub fn slot(&self) -> (u32, u32) {
        match *self {
            Self::Uniform { group, binding, .. } | Self::Texture { group, binding, .. } | Self::Storage { group, binding } | Self::Sampler { group, binding, .. } => (group, binding),
        }
    }
}

/// The immutable part of a program draw.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProgramPackage {
    /// WGSL of the vertex stage (entry `vs_main`).
    pub vertex: String,
    /// WGSL of the fragment stage (entry `fs_main`); vertex group 0,
    /// fragment group 1.
    pub fragment: String,
    pub streams: Vec<VertexStream>,
    /// u32 index data byte range, or none for non-indexed draws.
    pub indices: Option<[u32; 2]>,
    pub vertex_count: u32,
    pub bindings: Vec<BindingLayout>,
    /// Vertex deformation before the vertex stage.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skin: Option<ProgramSkin>,
}

/// Blend shapes and linear blend skinning applied to Float32x4 streams
/// (stride 16, one attribute at offset 0) before the vertex stage, the way
/// engines deform meshes ahead of their vertex programs: active blend
/// shapes add their deltas, then each vertex becomes
/// `Σ weight · palette[joint] · v` (positions with w = 1, normals and
/// tangent directions with w = 0; tangent w is kept).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProgramSkin {
    /// Indices of the deformed streams in `streams`.
    pub positions: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub normals: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tangents: Option<u32>,
    /// Per vertex: four u32 joint indices, then (`weights`) four f32
    /// weights; empty ranges for blend shapes only.
    pub joints: [u32; 2],
    pub weights: [u32; 2],
    /// Blend shape delta ranges, each of [`MORPH_DELTA_BYTES`] records:
    /// vertex index (u32), position, normal and tangent deltas (3 × f32 each).
    #[serde(default)]
    pub morphs: Vec<[u32; 2]>,
}

/// Bytes of one blend shape delta record.
pub const MORPH_DELTA_BYTES: u32 = 40;

/// The per-frame deformation of a skinned program draw.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SkinPose {
    /// Column-major joint matrices (into the draw's object space).
    pub palette: Vec<[f32; 16]>,
    /// Active blend shapes: (index in `ProgramSkin::morphs`, weight).
    #[serde(default)]
    pub morphs: Vec<(u32, f32)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Compare {
    Never,
    Less,
    Equal,
    LessEqual,
    Greater,
    NotEqual,
    GreaterEqual,
    Always,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Factor {
    Zero,
    One,
    Src,
    OneMinusSrc,
    SrcAlpha,
    OneMinusSrcAlpha,
    Dst,
    OneMinusDst,
    DstAlpha,
    OneMinusDstAlpha,
    SrcAlphaSaturated,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BlendOp {
    Add,
    Subtract,
    ReverseSubtract,
    Min,
    Max,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BlendComponent {
    pub src: Factor,
    pub dst: Factor,
    pub op: BlendOp,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Cull {
    None,
    Front,
    Back,
}

/// Fixed-function state of a program draw.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProgramState {
    /// Color and alpha blending; none writes the fragment unblended.
    pub blend: Option<[BlendComponent; 2]>,
    /// RGBA write mask bits (1 = R ... 8 = A).
    pub write_mask: u8,
    pub depth_compare: Compare,
    pub depth_write: bool,
    pub cull: Cull,
    pub depth_bias: i32,
    pub depth_bias_slope: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Filter {
    Nearest,
    Linear,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Address {
    Repeat,
    Clamp,
    Mirror,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SamplerSpec {
    pub group: u32,
    pub binding: u32,
    pub mag: Filter,
    pub min: Filter,
    pub mip: Filter,
    pub address: [Address; 3],
    pub compare: Option<Compare>,
    pub anisotropy: u16,
}

/// Constant data of one uniform binding (16-byte registers as u32 words).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UniformData {
    pub group: u32,
    pub binding: u32,
    pub words: Vec<u32>,
}

/// A texture binding: a client image asset, a frame texture of the
/// renderer (`scene`), or a 1×1 texel (`fallback`, linear RGBA) when the
/// original references none.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TextureData {
    pub group: u32,
    pub binding: u32,
    pub image: Option<String>,
    #[serde(default)]
    pub srgb: bool,
    pub fallback: [f32; 4],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scene: Option<SceneTexture>,
    /// Store the image's bottom row first (texture coordinate v = 0 at the
    /// image bottom, as Unity's Direct3D textures are laid out).
    #[serde(default)]
    pub bottom_up: bool,
}

/// Frame textures a program may sample. `Color` and `ReversedDepth` carry
/// this frame's values only for draws after the opaque stage (queue > 2500;
/// opaque draws get `fallback`); `ShadowMask` is bound for every draw.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SceneTexture {
    /// The opaque HDR color before the transparent stage (linear).
    Color,
    /// The opaque depth, reversed (near 1, far 0) in the red channel and
    /// bottom row first, as Direct3D-convention programs read a camera
    /// depth render texture by clip-space screen position. (`Color` keeps
    /// the top row first, as a copy of the presented target.)
    ReversedDepth,
    /// Sun shadow visibility (1 lit, 0 shadowed, the light's shadow
    /// strength applied) of the opaque depth in red, bottom row first: a
    /// screen-space shadow mask addressed by clip-space screen position.
    ShadowMask,
}

/// The per-entity part of a program draw.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProgramSpec {
    /// Client asset of the [`ProgramPackage`] container.
    pub package: String,
    pub uniforms: Vec<UniformData>,
    pub textures: Vec<TextureData>,
    pub samplers: Vec<SamplerSpec>,
    pub state: ProgramState,
    /// Render queue: up to 2500 in the opaque stage, then in order in the
    /// transparent stage.
    pub queue: u16,
    /// Deformation of a package with a [`ProgramSkin`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skin: Option<SkinPose>,
}

fn asset_path(p: &str) -> Result<()> {
    ensure!(!p.is_empty() && p.len() <= 4096 && !p.starts_with('/') && !p.contains("..") && !p.contains('\\'), "invalid program asset reference");
    Ok(())
}

impl ProgramSpec {
    pub fn validate(&self) -> Result<()> {
        asset_path(&self.package)?;
        ensure!(self.uniforms.len() <= 32 && self.textures.len() <= 64 && self.samplers.len() <= 32, "program binding count");
        for u in &self.uniforms {
            ensure!(u.group < 2 && u.binding < 32 && u.words.len() <= 4096 * 4 && u.words.len() % 4 == 0, "program uniform data");
        }
        for t in &self.textures {
            ensure!(t.group < 2 && t.fallback.iter().all(|v| v.is_finite()), "program texture binding");
            if let Some(i) = &t.image {
                asset_path(i)?;
            }
        }
        for s in &self.samplers {
            ensure!(s.group < 2 && (1..=16).contains(&s.anisotropy.max(1)), "program sampler");
        }
        ensure!(self.state.depth_bias_slope.is_finite(), "program depth bias");
        if let Some(k) = &self.skin {
            ensure!(k.palette.len() <= 4096 && k.morphs.len() <= 4096, "program skin size");
            ensure!(k.palette.iter().flatten().all(|v| v.is_finite()) && k.morphs.iter().all(|(_, w)| w.is_finite()), "program skin values");
        }
        Ok(())
    }
}

/// A [`ProgramPackage`] as a GLB container: JSON `extras.crysirror_program`
/// and the vertex/index bytes as its BIN chunk.
pub fn encode_package(package: &ProgramPackage, bin: &[u8]) -> Result<Vec<u8>> {
    glb(serde_json::json!({
        "asset": {"version": "2.0", "generator": "crysirror program package"},
        "buffers": [{"byteLength": bin.len()}],
        "extras": {"crysirror_program": package},
    }), bin)
}

/// Read a [`encode_package`] container, validating its ranges.
pub fn decode_package(bytes: &[u8]) -> Result<(ProgramPackage, &[u8])> {
    let (value, bin) = read_glb(bytes)?;
    let Some(p) = value.get("extras").and_then(|e| e.get("crysirror_program")) else { bail!("GLB without a program package") };
    let package: ProgramPackage = serde_json::from_value(p.clone())?;
    let inside = |r: [u32; 2]| r[0] <= r[1] && (r[1] as usize) <= bin.len();
    ensure!(package.streams.iter().all(|s| inside(s.bytes) && s.stride > 0 && s.attributes.iter().all(|a| a.offset + a.format.size() <= s.stride)), "program vertex streams");
    ensure!(package.indices.is_none_or(|r| inside(r) && (r[1] - r[0]) % 4 == 0), "program indices");
    ensure!(package.vertex.len() <= 4 << 20 && package.fragment.len() <= 4 << 20, "program source size");
    if let Some(k) = &package.skin {
        let n = package.vertex_count;
        let deformable = |i: u32| package.streams.get(i as usize).is_some_and(|s| s.stride == 16 && s.bytes[1] - s.bytes[0] == n * 16 && s.attributes.len() == 1 && s.attributes[0].offset == 0 && s.attributes[0].format == AttributeFormat::Float32x4);
        ensure!(deformable(k.positions) && k.normals.is_none_or(deformable) && k.tangents.is_none_or(deformable), "program skin streams");
        let skinned = k.joints[1] > k.joints[0];
        ensure!(inside(k.joints) && inside(k.weights) && (!skinned || (k.joints[1] - k.joints[0] == n * 16 && k.weights[1] - k.weights[0] == n * 16)), "program skin influences");
        ensure!(k.morphs.len() <= 4096 && k.morphs.iter().all(|&r| inside(r) && (r[1] - r[0]) % MORPH_DELTA_BYTES == 0), "program blend shapes");
    }
    Ok((package, bin))
}

/// A program texture as a GLB container whose BIN chunk is one encoded
/// image (PNG). Generated model assets carry it, so the image is not kept
/// as a decoded upload.
pub fn encode_texture(png: &[u8]) -> Result<Vec<u8>> {
    glb(serde_json::json!({
        "asset": {"version": "2.0", "generator": "crysirror program texture"},
        "buffers": [{"byteLength": png.len()}],
        "extras": {"crysirror_texture": {"encoding": "png"}},
    }), png)
}

/// The encoded image of an [`encode_texture`] container.
pub fn decode_texture(bytes: &[u8]) -> Result<&[u8]> {
    let (value, bin) = read_glb(bytes)?;
    ensure!(value.get("extras").and_then(|e| e.get("crysirror_texture")).is_some(), "GLB without a program texture");
    let len = value.pointer("/buffers/0/byteLength").and_then(serde_json::Value::as_u64).context("program texture length")? as usize;
    bin.get(..len).context("program texture bytes")
}

fn glb(json: serde_json::Value, bin: &[u8]) -> Result<Vec<u8>> {
    let mut json = serde_json::to_vec(&json)?;
    while json.len() % 4 != 0 {
        json.push(b' ');
    }
    let pad = (4 - bin.len() % 4) % 4;
    let total = 12 + 8 + json.len() + 8 + bin.len() + pad;
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(b"glTF");
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&(u32::try_from(total)?).to_le_bytes());
    out.extend_from_slice(&(json.len() as u32).to_le_bytes());
    out.extend_from_slice(b"JSON");
    out.extend_from_slice(&json);
    out.extend_from_slice(&((bin.len() + pad) as u32).to_le_bytes());
    out.extend_from_slice(b"BIN\0");
    out.extend_from_slice(bin);
    out.extend(std::iter::repeat_n(0, pad));
    Ok(out)
}

fn read_glb(bytes: &[u8]) -> Result<(serde_json::Value, &[u8])> {
    let word = |at: usize| -> Result<usize> { Ok(u32::from_le_bytes(bytes.get(at..at + 4).context("truncated program GLB")?.try_into()?) as usize) };
    ensure!(bytes.get(..4) == Some(b"glTF") && word(4)? == 2, "program asset is not a GLB container");
    let json_len = word(12)?;
    ensure!(bytes.get(16..20) == Some(b"JSON"), "program GLB JSON chunk");
    let json = bytes.get(20..20 + json_len).context("program GLB JSON")?;
    let at = 20 + json_len;
    let bin = if at + 8 <= bytes.len() {
        let len = word(at)?;
        ensure!(bytes.get(at + 4..at + 8) == Some(b"BIN\0"), "program GLB BIN chunk");
        bytes.get(at + 8..at + 8 + len).context("program GLB BIN")?
    } else {
        &[]
    };
    Ok((serde_json::from_slice(json)?, bin))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texture_container_roundtrips_unpadded_bytes() {
        let png = [0x89, b'P', b'N', b'G', 1, 2, 3];
        let glb = encode_texture(&png).unwrap();
        assert_eq!(glb.len() % 4, 0);
        assert_eq!(decode_texture(&glb).unwrap(), png);
        assert!(decode_package(&glb).is_err());
    }

    #[test]
    fn package_round_trips_through_its_glb_container() {
        let p = ProgramPackage {
            vertex: "@vertex fn vs_main() {}".into(),
            fragment: "@fragment fn fs_main() {}".into(),
            streams: vec![VertexStream { stride: 12, attributes: vec![Attribute { location: 0, format: AttributeFormat::Float32x3, offset: 0 }], bytes: [0, 36] }],
            indices: Some([36, 48]),
            vertex_count: 3,
            bindings: vec![BindingLayout::Uniform { group: 0, binding: 0, size: 4 }],
            skin: None,
        };
        let bin: Vec<u8> = (0..48).collect();
        let glb = encode_package(&p, &bin).unwrap();
        let (q, b) = decode_package(&glb).unwrap();
        assert_eq!(q, p);
        assert_eq!(&b[..48], &bin[..]);
    }

    #[test]
    fn skin_ranges_must_cover_every_vertex_of_a_float4_stream() {
        let stream = VertexStream { stride: 16, attributes: vec![Attribute { location: 0, format: AttributeFormat::Float32x4, offset: 0 }], bytes: [0, 32] };
        let skin = ProgramSkin { positions: 0, normals: None, tangents: None, joints: [32, 64], weights: [64, 96], morphs: vec![[96, 136]] };
        let package = |skin: ProgramSkin| ProgramPackage { vertex: String::new(), fragment: String::new(), streams: vec![stream.clone()], indices: None, vertex_count: 2, bindings: Vec::new(), skin: Some(skin) };
        let bin = vec![0u8; 136];
        assert!(decode_package(&encode_package(&package(skin.clone()), &bin).unwrap()).is_ok());
        // Influences for one vertex only, a partial blend-shape record, a
        // missing stream.
        for bad in [ProgramSkin { weights: [64, 80], ..skin.clone() }, ProgramSkin { morphs: vec![[96, 130]], ..skin.clone() }, ProgramSkin { normals: Some(1), ..skin.clone() }] {
            assert!(decode_package(&encode_package(&package(bad), &bin).unwrap()).is_err());
        }
        // Blend shapes alone need no influences.
        assert!(decode_package(&encode_package(&package(ProgramSkin { joints: [32, 32], weights: [32, 32], ..skin }), &bin).unwrap()).is_ok());
    }
}
