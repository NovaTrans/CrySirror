// SPDX-License-Identifier: MPL-2.0
//! Unity `Shader` (class 48) as program passes: the parsed form's passes
//! with their fixed-function state, keyword variants of each stage and the
//! parameter tables that place material and engine values in constant
//! buffers, textures and samplers. Programs are D3D11 DXBC containers
//! (platform 4) from the compressed per-platform blob.
use crate::managed::{Fields, Value};
use anyhow::{Context, Result, bail, ensure};
use std::collections::{BTreeMap, BTreeSet};

/// A numeric state value that may be bound to a material property.
#[derive(Clone, Debug, PartialEq)]
pub struct StateValue {
    pub value: f32,
    /// Material property supplying the value (`[_SrcBlend]`), if any.
    pub property: Option<String>,
}

impl StateValue {
    fn read(f: Option<&Fields>, default: f32) -> Self {
        let Some(f) = f else { return Self { value: default, property: None } };
        let name = f.string("name").unwrap_or("");
        Self {
            value: f.float("val").map_or(default, |v| v as f32),
            property: (!name.is_empty() && name != "<noninit>").then(|| name.to_owned()),
        }
    }
    /// The value with material floats applied.
    pub fn resolve(&self, floats: &dyn Fn(&str) -> Option<f32>) -> f32 {
        self.property.as_deref().and_then(floats).unwrap_or(self.value)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct BlendTarget {
    pub src: StateValue,
    pub dst: StateValue,
    pub src_alpha: StateValue,
    pub dst_alpha: StateValue,
    pub op: StateValue,
    pub op_alpha: StateValue,
    pub mask: StateValue,
}

/// Fixed-function pass state (UnityEngine.Rendering enums).
#[derive(Clone, Debug, PartialEq)]
pub struct PassState {
    pub blend: Vec<BlendTarget>,
    pub separate_blend: bool,
    /// CompareFunction (0 disabled, 4 LessEqual, 8 Always, ...).
    pub z_test: StateValue,
    pub z_write: StateValue,
    /// CullMode: 0 off, 1 front, 2 back.
    pub cull: StateValue,
    pub offset_factor: StateValue,
    pub offset_units: StateValue,
    pub alpha_to_mask: StateValue,
    pub tags: BTreeMap<String, String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ParamKind {
    /// `dim` components.
    Vector { dim: u32 },
    Matrix { rows: u32 },
}

/// A value placed in a constant buffer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Param {
    pub name: String,
    /// Byte offset within the buffer.
    pub offset: u32,
    /// Element count of an array parameter (0: not an array).
    pub array: u32,
    /// ShaderParamType: 0 float, 1 int, 2 bool, 3 half, 4 short, 5 uint.
    pub ty: i64,
    pub kind: ParamKind,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConstantBuffer {
    pub name: String,
    /// Register `b#`.
    pub slot: u32,
    pub size: u32,
    pub params: Vec<Param>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextureParam {
    pub name: String,
    /// Register `t#`.
    pub slot: u32,
    /// Register `s#` of its sampler, when it has one.
    pub sampler: Option<u32>,
    /// TextureDimension (2 = 2D, 3 = 3D, 4 = Cube, 5 = 2DArray).
    pub dim: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SubProgram {
    pub blob_index: u32,
    pub keywords: BTreeSet<String>,
    pub tier: i64,
    pub gpu_type: i64,
    pub buffers: Vec<ConstantBuffer>,
    /// Loose (global-scope) vector/matrix parameters, rare on D3D11.
    pub loose: Vec<Param>,
    pub textures: Vec<TextureParam>,
    /// Inline samplers: (sampler state code, register).
    pub samplers: Vec<(u32, u32)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Pass {
    pub name: String,
    /// 0 normal, 1 UsePass, 2 GrabPass.
    pub kind: i64,
    pub state: PassState,
    pub vertex: Vec<SubProgram>,
    pub fragment: Vec<SubProgram>,
    pub tags: BTreeMap<String, String>,
    /// Stages WebGPU lacks (geometry/hull/domain programs present).
    pub extra_stages: bool,
    /// GrabPass target name (`m_TextureName`; empty for `_GrabTexture`).
    pub texture_name: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SubShader {
    pub passes: Vec<Pass>,
    pub tags: BTreeMap<String, String>,
    pub lod: i64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ShaderInfo {
    pub name: String,
    pub fallback: String,
    pub sub_shaders: Vec<SubShader>,
    /// Texture properties' declared defaults (`white`, `black`, `gray`,
    /// `bump`, `red`; empty when unnamed).
    pub texture_defaults: BTreeMap<String, String>,
    /// Declared material properties in declaration order.
    pub properties: Vec<Property>,
    /// `Dependency "name" = "shader"` entries as (name, shader name).
    pub dependencies: Vec<(String, String)>,
}

/// A ShaderLab `Properties` entry (SerializedProperty).
#[derive(Clone, Debug, PartialEq)]
pub struct Property {
    pub name: String,
    pub description: String,
    pub attributes: Vec<String>,
    /// ShaderPropertyType: 0 Color, 1 Vector, 2 Float, 3 Range, 4 Texture.
    pub ty: i64,
    /// ShaderPropertyFlags bits as serialized.
    pub flags: i64,
    /// Default value; a Range holds (default, min, max).
    pub default: [f32; 4],
    pub texture_default: String,
    /// TextureDimension of a texture property.
    pub texture_dim: i64,
}

/// Unity's built-in default texture for a texture property default name
/// (Unity 2017–2019 values, RGBA). Unknown or empty names are gray, as
/// ShaderLab treats an unrecognised default.
pub fn default_texture_value(name: &str) -> [f32; 4] {
    match name.to_ascii_lowercase().as_str() {
        "white" => [1., 1., 1., 1.],
        "black" => [0., 0., 0., 0.],
        "bump" => [0.5, 0.5, 1., 0.5],
        "red" => [1., 0., 0., 0.],
        _ => [0.5, 0.5, 0.5, 0.5],
    }
}

/// ShaderLab tags; players serialize the keys upper-case (`QUEUE`,
/// `LIGHTMODE`), so keys are normalized to upper case.
fn tags(f: Option<&Fields>) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for t in f.and_then(|f| f.array("tags")).unwrap_or(&[]) {
        if let Value::Struct(t) = t
            && let (Some(k), Some(v)) = (t.string("first"), t.string("second"))
        {
            out.insert(k.to_ascii_uppercase(), v.to_owned());
        }
    }
    out
}

fn int(f: &Fields, k: &str) -> i64 {
    f.int(k).unwrap_or(0)
}

fn structs<'a>(f: &'a Fields, k: &str) -> impl Iterator<Item = &'a Fields> {
    f.array(k).unwrap_or(&[]).iter().filter_map(|v| match v {
        Value::Struct(s) => Some(s),
        _ => None,
    })
}

fn params(f: &Fields, names: &BTreeMap<i64, String>) -> Result<Vec<Param>> {
    let name = |i: i64| names.get(&i).cloned().with_context(|| format!("shader name index {i}"));
    let mut out = Vec::new();
    for v in structs(f, "m_VectorParams") {
        out.push(Param { name: name(int(v, "m_NameIndex"))?, offset: int(v, "m_Index") as u32, array: int(v, "m_ArraySize") as u32, ty: int(v, "m_Type"), kind: ParamKind::Vector { dim: int(v, "m_Dim").max(1) as u32 } });
    }
    for m in structs(f, "m_MatrixParams") {
        out.push(Param { name: name(int(m, "m_NameIndex"))?, offset: int(m, "m_Index") as u32, array: int(m, "m_ArraySize") as u32, ty: int(m, "m_Type"), kind: ParamKind::Matrix { rows: int(m, "m_RowCount").max(1) as u32 } });
    }
    // Struct parameters (arrays of structs) flatten their members.
    for s in structs(f, "m_StructParams") {
        let base = int(s, "m_Index") as u32;
        let stride = int(s, "m_StructSize") as u32;
        let count = int(s, "m_ArraySize").max(1) as u32;
        let members = params(s, names)?;
        let prefix = name(int(s, "m_NameIndex"))?;
        for e in 0..count {
            for m in &members {
                out.push(Param { name: format!("{prefix}[{e}].{}", m.name), offset: base + e * stride + m.offset, ..m.clone() });
            }
        }
    }
    Ok(out)
}

fn sub_program(f: &Fields, names: &BTreeMap<i64, String>) -> Result<SubProgram> {
    let name = |i: i64| names.get(&i).cloned().with_context(|| format!("shader name index {i}"));
    let mut slots = BTreeMap::new();
    for b in structs(f, "m_ConstantBufferBindings") {
        // Built-in resource shaders pack stage flags above the register
        // (0x0401_0000 = vertex b0); player shaders store the register.
        slots.insert(int(b, "m_NameIndex"), (int(b, "m_Index") as u32) & 0xffff);
    }
    let mut buffers = Vec::new();
    for cb in structs(f, "m_ConstantBuffers") {
        let n = int(cb, "m_NameIndex");
        buffers.push(ConstantBuffer { name: name(n)?, slot: *slots.get(&n).with_context(|| format!("constant buffer {} binding", name(n).unwrap_or_default()))?, size: int(cb, "m_Size") as u32, params: params(cb, names)? });
    }
    let textures = structs(f, "m_TextureParams")
        .map(|t| {
            let sampler = int(t, "m_SamplerIndex");
            Ok(TextureParam { name: name(int(t, "m_NameIndex"))?, slot: (int(t, "m_Index") as u32) & 0xffff, sampler: (sampler >= 0).then_some((sampler as u32) & 0xffff), dim: int(t, "m_Dim") })
        })
        .collect::<Result<_>>()?;
    let keywords = f
        .array("m_KeywordIndices")
        .unwrap_or(&[])
        .iter()
        .filter_map(|k| match k {
            Value::Int(i) => names.get(i).cloned(),
            _ => None,
        })
        .collect();
    let samplers = structs(f, "m_Samplers").map(|s| (int(s, "sampler") as u32, int(s, "bindPoint") as u32)).collect();
    Ok(SubProgram { blob_index: int(f, "m_BlobIndex") as u32, keywords, tier: int(f, "m_ShaderHardwareTier"), gpu_type: int(f, "m_GpuProgramType"), buffers, loose: params(f, names)?, textures, samplers })
}

fn blend(f: Option<&Fields>) -> BlendTarget {
    let get = |k: &str, d: f32| StateValue::read(f.and_then(|f| f.fields(k)), d);
    BlendTarget { src: get("srcBlend", 1.), dst: get("destBlend", 0.), src_alpha: get("srcBlendAlpha", 1.), dst_alpha: get("destBlendAlpha", 0.), op: get("blendOp", 0.), op_alpha: get("blendOpAlpha", 0.), mask: get("colMask", 15.) }
}

impl ShaderInfo {
    pub fn decode(fields: &Fields) -> Result<Self> {
        let form = fields.fields("m_ParsedForm").context("Shader.m_ParsedForm")?;
        let mut sub_shaders = Vec::new();
        for ss in structs(form, "m_SubShaders") {
            let mut passes = Vec::new();
            for p in structs(ss, "m_Passes") {
                let mut names = BTreeMap::new();
                for n in structs(p, "m_NameIndices") {
                    if let Some(k) = n.string("first") {
                        names.insert(int(n, "second"), k.to_owned());
                    }
                }
                let st = p.fields("m_State");
                let sv = |k: &str, d: f32| StateValue::read(st.and_then(|s| s.fields(k)), d);
                let state = PassState {
                    blend: (0..8).map(|i| blend(st.and_then(|s| s.fields(&format!("rtBlend{i}"))))).collect(),
                    separate_blend: st.and_then(|s| s.bool("rtSeparateBlend")).unwrap_or(false),
                    z_test: sv("zTest", 4.),
                    z_write: sv("zWrite", 1.),
                    cull: sv("culling", 2.),
                    offset_factor: sv("offsetFactor", 0.),
                    offset_units: sv("offsetUnits", 0.),
                    alpha_to_mask: sv("alphaToMask", 0.),
                    tags: tags(st.and_then(|s| s.fields("m_Tags"))),
                };
                let stage = |k: &str| -> Result<Vec<SubProgram>> {
                    p.fields(k).map_or(Ok(Vec::new()), |prog| structs(prog, "m_SubPrograms").map(|s| sub_program(s, &names)).collect())
                };
                let extra_stages = ["progGeometry", "progHull", "progDomain"].iter().any(|k| p.fields(k).and_then(|f| f.array("m_SubPrograms")).is_some_and(|a| !a.is_empty()));
                passes.push(Pass {
                    name: st.and_then(|s| s.string("m_Name")).unwrap_or("").to_owned(),
                    kind: int(p, "m_Type"),
                    state,
                    vertex: stage("progVertex")?,
                    fragment: stage("progFragment")?,
                    tags: tags(p.fields("m_Tags")),
                    extra_stages,
                    texture_name: p.string("m_TextureName").unwrap_or("").to_owned(),
                });
            }
            sub_shaders.push(SubShader { passes, tags: tags(ss.fields("m_Tags")), lod: int(ss, "m_LOD") });
        }
        let mut texture_defaults = BTreeMap::new();
        let mut properties = Vec::new();
        for p in structs(form.fields("m_PropInfo").unwrap_or(form), "m_Props") {
            let def = |i: usize| p.float(&format!("m_DefValue[{i}]")).unwrap_or(0.0) as f32;
            properties.push(Property {
                name: p.string("m_Name").unwrap_or("").to_owned(),
                description: p.string("m_Description").unwrap_or("").to_owned(),
                attributes: p.array("m_Attributes").unwrap_or(&[]).iter().filter_map(|a| match a { Value::String(s) => Some(s.clone()), _ => None }).collect(),
                ty: int(p, "m_Type"),
                flags: int(p, "m_Flags"),
                default: [def(0), def(1), def(2), def(3)],
                texture_default: p.fields("m_DefTexture").and_then(|d| d.string("m_DefaultName")).unwrap_or("").to_owned(),
                texture_dim: p.fields("m_DefTexture").map_or(2, |d| int(d, "m_TexDim")),
            });
            // SerializedPropertyType: 4 = Texture.
            if int(p, "m_Type") == 4
                && let Some(n) = p.string("m_Name")
            {
                let def = p.fields("m_DefTexture").and_then(|d| d.string("m_DefaultName")).unwrap_or("");
                texture_defaults.insert(n.to_owned(), def.to_owned());
            }
        }
        let dependencies = structs(form, "m_Dependencies")
            .filter_map(|d| Some((d.string("from")?.to_owned(), d.string("to")?.to_owned())))
            .collect();
        Ok(Self { name: form.string("m_Name").unwrap_or("").to_owned(), fallback: form.string("m_FallbackName").unwrap_or("").to_owned(), sub_shaders, texture_defaults, properties, dependencies })
    }
}

/// Decompressed D3D11 (platform 4) program blob of a Shader.
pub fn d3d11_blob(fields: &Fields) -> Result<Vec<u8>> {
    let element = |key: &str, i: usize| match fields.array(key).and_then(|a| a.get(i)) {
        Some(Value::Int(n)) => usize::try_from(*n).ok(),
        _ => None,
    };
    let index = fields.array("platforms").context("Shader.platforms")?.iter().position(|p| matches!(p, Value::Int(4))).context("shader has no D3D11 programs")?;
    let (offset, compressed, length) = (element("offsets", index), element("compressedLengths", index), element("decompressedLengths", index));
    let (Some(offset), Some(compressed), Some(length)) = (offset, compressed, length) else { bail!("shader blob table") };
    ensure!(length <= 256 << 20, "shader blob size");
    let Some(Value::Bytes(blob)) = fields.get("compressedBlob") else { bail!("Shader.compressedBlob") };
    Ok(lz4_flex::block::decompress(blob.get(offset..offset + compressed).context("shader blob range")?, length)?)
}

/// The DXBC container of program `index` in a decompressed blob.
pub fn program(blob: &[u8], index: u32) -> Result<&[u8]> {
    let word = |at: usize| -> Result<usize> { Ok(u32::from_le_bytes(blob.get(at..at + 4).context("shader blob header")?.try_into()?) as usize) };
    let count = word(0)?;
    ensure!((index as usize) < count, "shader program {index} of {count}");
    let at = 4 + 8 * index as usize;
    let (offset, length) = (word(at)?, word(at + 4)?);
    let entry = blob.get(offset..offset + length).context("shader program range")?;
    let start = entry.windows(4).position(|w| w == b"DXBC").context("shader program without DXBC")?;
    let size = u32::from_le_bytes(entry.get(start + 24..start + 28).context("DXBC size")?.try_into()?) as usize;
    entry.get(start..start + size).context("DXBC extends past its program")
}

/// The variant for enabled `keywords`: the one matching the most enabled
/// keywords, then with the fewest keywords not enabled (a `multi_compile`
/// without an empty option always carries one), then the first listed.
/// An exact match wins by construction.
pub fn select<'a>(variants: &'a [SubProgram], keywords: &BTreeSet<String>) -> Option<&'a SubProgram> {
    let tiered: Vec<&SubProgram> = variants.iter().filter(|v| v.tier == 0 || v.tier == 1).collect();
    let pool = if tiered.is_empty() { variants.iter().collect() } else { tiered };
    let mut best: Option<(&SubProgram, (usize, std::cmp::Reverse<usize>))> = None;
    for v in pool {
        let matched = v.keywords.intersection(keywords).count();
        let score = (matched, std::cmp::Reverse(v.keywords.len() - matched));
        if best.as_ref().is_none_or(|(_, b)| score > *b) {
            best = Some((v, score));
        }
    }
    best.map(|(v, _)| v)
}

/// Texture parameters paired with the `t#` registers a program declares.
/// Player shaders store the register; some built-in resource shaders
/// number textures by parameter order, which then pairs in register order.
pub fn resolve_textures<'a>(sub: &'a SubProgram, declared: &[u32]) -> Result<Vec<(&'a TextureParam, u32)>> {
    // A parameter the program never samples has no register to bind.
    if declared.is_empty() {
        return Ok(Vec::new());
    }
    if sub.textures.iter().all(|t| declared.contains(&t.slot)) {
        return Ok(sub.textures.iter().map(|t| (t, t.slot)).collect());
    }
    ensure!(sub.textures.len() == declared.len(), "shader textures {:?} do not match declared registers {declared:?}", sub.textures.iter().map(|t| (&t.name, t.slot)).collect::<Vec<_>>());
    let mut params: Vec<&TextureParam> = sub.textures.iter().collect();
    params.sort_by_key(|t| t.slot);
    let mut regs = declared.to_vec();
    regs.sort_unstable();
    Ok(params.into_iter().zip(regs).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn variant(index: u32, keywords: &[&str]) -> SubProgram {
        SubProgram { blob_index: index, keywords: keywords.iter().map(|k| (*k).to_owned()).collect(), tier: 0, gpu_type: 0, buffers: Vec::new(), loose: Vec::new(), textures: Vec::new(), samplers: Vec::new() }
    }

    fn set(keywords: &[&str]) -> BTreeSet<String> {
        keywords.iter().map(|k| (*k).to_owned()).collect()
    }

    #[test]
    fn select_prefers_exact_then_most_matched_then_fewest_extra() {
        let variants = [variant(0, &["DIRECTIONAL", "LOD_FADE_PERCENTAGE", "GEOM_TYPE_BRANCH"]), variant(1, &["DIRECTIONAL", "LOD_FADE_PERCENTAGE", "GEOM_TYPE_FROND"]), variant(2, &["DIRECTIONAL", "LOD_FADE_CROSSFADE", "GEOM_TYPE_FROND"])];
        // A multi_compile without an empty option: neither LOD keyword on.
        assert_eq!(select(&variants, &set(&["DIRECTIONAL", "GEOM_TYPE_FROND"])).unwrap().blob_index, 1);
        assert_eq!(select(&variants, &set(&["DIRECTIONAL", "GEOM_TYPE_FROND", "LOD_FADE_CROSSFADE"])).unwrap().blob_index, 2);
        let plain = [variant(0, &[]), variant(1, &["_NORMALMAP"]), variant(2, &["_NORMALMAP", "_EMISSION"])];
        assert_eq!(select(&plain, &set(&["_NORMALMAP", "DIRECTIONAL"])).unwrap().blob_index, 1);
        assert_eq!(select(&plain, &set(&["DIRECTIONAL"])).unwrap().blob_index, 0);
    }
}
