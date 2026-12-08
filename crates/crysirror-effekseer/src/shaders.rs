// SPDX-License-Identifier: MPL-2.0
//! Fragment stages of the 1.52 OpenGL standard renderer
//! (EffekseerRendererGL, as RPG Maker MZ's effekseer.wasm compiles them),
//! written as GLSL ES 1.00 programs over named varyings, plus the
//! per-vertex varying values their vertex stages produce from a batch.
//!
//! Hosts draw each batch with [`program`] and [`varyings`] (for example as
//! a `crysirror_scene::projected_mesh::MeshProgram` part). Samplers are bound
//! in declaration order: the colour texture (white proxy when absent), then
//! the lit normal map (normal proxy when absent).
use crate::render::{Batch, Vertex};

/// Unlit sprite/ring/ribbon/track/model fragment stage: colour × texture,
/// discarding non-positive alpha.
pub const UNLIT: &str = "varying vec4 v_VColor;\nvarying vec2 v_UV1;\nuniform sampler2D ColorTexture;\n\
void main() {\n\tgl_FragColor = v_VColor * texture2D(ColorTexture, v_UV1);\n\tif (gl_FragColor.w <= 0.0) discard;\n}\n";
pub const UNLIT_VARYINGS: [&str; 2] = ["v_VColor", "v_UV1"];

/// `Lighting` fragment stage (sprite and model forms reduce to this): the
/// normal map in the interpolated tangent frame, Lambert diffuse plus
/// ambient on colour × texture.
pub const LIT: &str = "varying vec4 v_VColor;\nvarying vec2 v_UV1;\nvarying vec3 v_WorldN;\nvarying vec3 v_WorldT;\nvarying vec3 v_WorldB;\n\
uniform sampler2D ColorTexture;\nuniform sampler2D NormalTexture;\n\
uniform vec4 LightDirection;\nuniform vec4 LightColor;\nuniform vec4 LightAmbient;\n\
void main() {\n\
\tvec3 texNormal = (texture2D(NormalTexture, v_UV1.xy).xyz - 0.5) * 2.0;\n\
\tmat3 normalMatrix = mat3(v_WorldT.xyz, v_WorldB.xyz, v_WorldN.xyz);\n\
\tvec3 localNormal = normalize(normalMatrix * texNormal);\n\
\tfloat diffuse = max(0.0, dot(localNormal, LightDirection.xyz));\n\
\tgl_FragColor = v_VColor * texture2D(ColorTexture, v_UV1.xy);\n\
\tgl_FragColor.xyz = gl_FragColor.xyz * (LightColor.xyz * diffuse + LightAmbient.xyz);\n\
\tif (gl_FragColor.w <= 0.0) discard;\n}\n";
pub const LIT_VARYINGS: [&str; 5] = ["v_VColor", "v_UV1", "v_WorldN", "v_WorldT", "v_WorldB"];

/// Renderer light defaults (`Renderer::Impl`): direction (1, 1, 1)
/// normalized, white light, ambient 40/255.
pub const LIGHT_DIRECTION: [f32; 4] = [0.577_350_26, 0.577_350_26, 0.577_350_26, 0.];
pub const LIGHT_COLOR: [f32; 4] = [1., 1., 1., 1.];
pub const LIGHT_AMBIENT: [f32; 4] = [40. / 255., 40. / 255., 40. / 255., 1.];
/// Normal proxy texel bound for a lit batch without a normal map.
pub const NORMAL_PROXY: [u8; 4] = [127, 127, 255, 255];

/// The fragment program of a batch, its varying names and the std140
/// parameter words. Material programs bind the material textures and
/// `background` ([`MaterialDraw::textures`](crate::render::MaterialDraw)
/// plus a null texture); the others the colour texture and, lit, the normal
/// map.
pub fn program(b: &Batch, f: &Frame) -> (String, &'static [&'static str], Vec<u32>) {
    if let Some(m) = &b.material {
        (material_fragment(&m.file), &MATERIAL_VARYINGS, material_params(&m.file, &m.uniforms, f))
    } else if b.lighting {
        let params = [LIGHT_DIRECTION, LIGHT_COLOR, LIGHT_AMBIENT].concat().iter().map(|v| v.to_bits()).collect();
        (LIT.into(), &LIT_VARYINGS, params)
    } else {
        (UNLIT.into(), &UNLIT_VARYINGS, Vec::new())
    }
}
/// The varying values of one vertex, in [`program`] order: what the 1.52
/// GL vertex stages pass on. The standard vertex colour is the normalized
/// byte colour times the batch's emissive scale.
pub fn varyings(b: &Batch, v: &Vertex, f: &Frame) -> Vec<[f32; 4]> {
    let c = v.color.map(|c| f32::from(c) / 255.);
    let v3 = |d: glam::Vec3| [d.x, d.y, d.z, 0.];
    if let Some(m) = &b.material {
        let p = f.clip * v.position.extend(1.);
        let screen = [(p.x / p.w + 1.) * 0.5, (p.y / p.w + 1.) * 0.5, 0., 0.];
        let uv2 = if m.model { v.uv } else { v.uv2 };
        return vec![
            c,
            [v.uv[0], v.uv[1], 0., 0.],
            [uv2[0], uv2[1], 0., 0.],
            v3(v.position),
            v3(v.normal),
            v3(v.tangent),
            v3(v.binormal),
            screen,
            v.custom[0],
            v.custom[1],
        ];
    }
    let e = b.emissive;
    let mut out = vec![[c[0] * e, c[1] * e, c[2] * e, c[3]], [v.uv[0], v.uv[1], 0., 0.]];
    if b.lighting {
        for d in [v.normal, v.tangent, v.binormal] {
            out.push(v3(d));
        }
    }
    out
}

/// Texture slots the GL material compiler declares (`UserTextureSlotMax`);
/// later material textures read as constants.
pub const MATERIAL_TEXTURE_SLOTS: usize = 6;
/// Varyings of the material fragment stage, in [`varyings`] order.
pub const MATERIAL_VARYINGS: [&str; 10] =
    ["v_VColor", "v_UV1", "v_UV2", "v_WorldP", "v_WorldN", "v_WorldT", "v_WorldB", "v_ScreenUV", "v_CustomData1", "v_CustomData2"];
/// Texel of a null texture in WebGL.
pub const NULL_TEXTURE: [u8; 4] = [0, 0, 0, 255];

/// Per-draw inputs of material programs.
#[derive(Clone, Copy, Debug)]
pub struct Frame {
    /// Renderer time in seconds (`predefined_uniform.x`).
    pub time: f32,
    pub camera_position: glam::Vec3,
    /// World to GL clip space (column vectors).
    pub clip: glam::Mat4,
}

fn gl_type(n: usize) -> &'static str {
    ["float", "float", "vec2", "vec3", "vec4"][n]
}

/// The standard-pass fragment stage the GL material compiler generates for
/// a material (`GLSL::ShaderGenerator` as MZ's effekseer.wasm builds it),
/// in the plain GLSL ES 1.00 form of the mesh programs: varyings and
/// samplers declared without macros, `texture2D` and `gl_FragColor`. The
/// samplers are the first [`MATERIAL_TEXTURE_SLOTS`] material textures, then
/// `background`.
pub fn material_fragment(m: &crate::material::MaterialFile) -> String {
    let mut g = String::from(
        "#define MOD mod\n#define FRAC fract\n#define LERP mix\n\n\
         float atan2(in float y, in float x) {\n    return x == 0.0 ? sign(y)* 3.141592 / 2.0 : atan(y, x);\n}\n\n\
         varying vec4 v_VColor;\nvarying vec2 v_UV1;\nvarying vec2 v_UV2;\nvarying vec3 v_WorldP;\nvarying vec3 v_WorldN;\n\
         varying vec3 v_WorldT;\nvarying vec3 v_WorldB;\nvarying vec2 v_ScreenUV;\n",
    );
    for k in 0..2 {
        let n = m.custom_count(k);
        if n > 0 {
            g += &format!("varying {} v_CustomData{};\n", gl_type(n), k + 1);
        }
    }
    let slots = m.textures.len().min(MATERIAL_TEXTURE_SLOTS);
    for t in &m.textures[..slots] {
        g += &format!("uniform sampler2D {};\n", t.name);
    }
    g += "uniform sampler2D background;\n\nuniform vec4 mUVInversedBack;\nuniform vec4 predefined_uniform;\nuniform vec4 cameraPosition;\n";
    if m.lit {
        g += "uniform vec4 lightDirection;\nuniform vec4 lightColor;\nuniform vec4 lightAmbientColor;\n";
    }
    for u in &m.uniforms {
        g += &format!("uniform vec4 {u};\n");
    }
    g += "\nvec2 GetUV(vec2 uv)\n{\n\tuv.y = mUVInversedBack.x + mUVInversedBack.y * uv.y;\n\treturn uv;\n}\n\n\
          vec2 GetUVBack(vec2 uv)\n{\n\tuv.y = mUVInversedBack.z + mUVInversedBack.w * uv.y;\n\treturn uv;\n}\n\n";
    if m.lit {
        g += MATERIAL_LIT_FUNCTIONS;
    }
    g += "void main()\n{\n\tvec2 uv1 = v_UV1;\n\tvec2 uv2 = v_UV2;\n\tvec3 worldPos = v_WorldP;\n\tvec3 worldNormal = v_WorldN;\n\
          \tvec3 worldTangent = v_WorldT;\n\tvec3 worldBinormal = v_WorldB;\n\tvec3 pixelNormalDir = worldNormal;\n\
          \tvec4 vcolor = v_VColor;\n\tvec3 objectScale = vec3(1.0, 1.0, 1.0);\n";
    for k in 0..2 {
        let n = m.custom_count(k);
        if n > 0 {
            g += &format!("{} customData{} = v_CustomData{};\n", gl_type(n), k + 1, k + 1);
        }
    }
    let mut code = m
        .code
        .replace("$F1$", "float")
        .replace("$F2$", "vec2")
        .replace("$F3$", "vec3")
        .replace("$F4$", "vec4")
        .replace("$TIME$", "predefined_uniform.x")
        .replace("$UV$", "uv")
        .replace("$MOD", "mod");
    for (i, t) in m.textures.iter().enumerate() {
        let (p, s) = (format!("$TEX_P{}$", t.index), format!("$TEX_S{}$", t.index));
        code = if i < slots {
            code.replace(&p, &format!("texture2D({},GetUV(", t.name)).replace(&s, "))")
        } else {
            code.replace(&p, "vec4(").replace(&s, ",0.0,1.0)")
        };
    }
    g += &code;
    g += if m.lit {
        "\n\tvec3 viewDir = normalize(cameraPosition.xyz - worldPos);\n\
         \tvec3 diffuse = calcDirectionalLightDiffuseColor(baseColor, pixelNormalDir, lightDirection.xyz, ambientOcclusion);\n\
         \tvec3 specular = lightColor.xyz * lightScale * calcLightingGGX(pixelNormalDir, viewDir, lightDirection.xyz, roughness, 0.9);\n\n\
         \tvec4 Output =  vec4(metallic * specular + (1.0 - metallic) * diffuse + baseColor * lightAmbientColor.xyz * ambientOcclusion, opacity);\n\
         \tOutput.xyz = Output.xyz + emissive.xyz;\n\n\
         \tif(opacityMask <= 0.0) discard;\n\tif(opacity <= 0.0) discard;\n\n\tgl_FragColor = Output;\n}\n"
    } else {
        "\n\tif(opacityMask <= 0.0) discard;\n\tif(opacity <= 0.0) discard;\n\n\tgl_FragColor = vec4(emissive, opacity);\n}\n"
    };
    g
}

const MATERIAL_LIT_FUNCTIONS: &str = "const float lightScale = 3.14;\n\n\
float saturate(float v)\n{\n\treturn max(min(v, 1.0), 0.0);\n}\n\n\
float calcD_GGX(float roughness, float dotNH)\n{\n\tfloat alpha = roughness*roughness;\n\tfloat alphaSqr = alpha*alpha;\n\tfloat pi = 3.14159;\n\
\tfloat denom = dotNH * dotNH *(alphaSqr-1.0) + 1.0;\n\treturn (alpha / denom) * (alpha / denom) / pi;\n}\n\n\
float calcF(float F0, float dotLH)\n{\n\tfloat dotLH5 = pow(1.0-dotLH,5.0);\n\treturn F0 + (1.0-F0)*(dotLH5);\n}\n\n\
float calcG_Schlick(float roughness, float dotNV, float dotNL)\n{\n\tfloat k = (roughness + 1.0) * (roughness + 1.0) / 8.0;\n\
\tfloat gV = dotNV*(1.0 - k) + k;\n\tfloat gL = dotNL*(1.0 - k) + k;\n\n\treturn 1.0 / (gV * gL);\n}\n\n\
float calcLightingGGX(vec3 N, vec3 V, vec3 L, float roughness, float F0)\n{\n\tvec3 H = normalize(V+L);\n\n\
\tfloat dotNL = saturate( dot(N,L) );\n\tfloat dotLH = saturate( dot(L,H) );\n\tfloat dotNH = saturate( dot(N,H) ) - 0.001;\n\
\tfloat dotNV = saturate( dot(N,V) ) + 0.001;\n\n\tfloat D = calcD_GGX(roughness, dotNH);\n\tfloat F = calcF(F0, dotLH);\n\
\tfloat G = calcG_Schlick(roughness, dotNV, dotNL);\n\n\treturn dotNL * D * F * G / 4.0;\n}\n\n\
vec3 calcDirectionalLightDiffuseColor(vec3 diffuseColor, vec3 normal, vec3 lightDir, float ao)\n{\n\tvec3 color = vec3(0.0,0.0,0.0);\n\n\
\tfloat NoL = dot(normal,lightDir);\n\tcolor.xyz = lightColor.xyz * lightScale * max(NoL,0.0) * ao / 3.14;\n\
\tcolor.xyz = color.xyz * diffuseColor.xyz;\n\treturn color;\n}\n\n";

/// Parameter words of a material program in declaration order: the
/// predefined uniforms, the lit light (direction, colour, ambient) and the
/// node's uniform values.
pub fn material_params(m: &crate::material::MaterialFile, uniforms: &[[f32; 4]], f: &Frame) -> Vec<u32> {
    let p = f.camera_position;
    let mut v: Vec<[f32; 4]> = vec![[0., 1., 0., 1.], [f.time, 0.5, 0.5, 0.5], [p.x, p.y, p.z, 1.]];
    if m.lit {
        v.extend([LIGHT_DIRECTION, LIGHT_COLOR, LIGHT_AMBIENT]);
    }
    v.extend_from_slice(uniforms);
    v.iter().flatten().map(|x| x.to_bits()).collect()
}

/// Applies a material batch's `worldPositionOffset` (its generic code run
/// as the vertex stage, `material_eval`) to the vertex positions; `sample`
/// reads material texture `k` (straight RGBA). Batches whose code does not
/// offset positions are left unchanged. On an error nothing is changed.
pub fn apply_world_position_offset(b: &mut Batch, f: &Frame, sample: &crate::material_eval::Sampler) -> anyhow::Result<()> {
    let Some(m) = &b.material else { return Ok(()) };
    if !m.file.offsets_positions() {
        return Ok(());
    }
    let program = crate::material_eval::VertexProgram::new(&m.file, &m.uniforms, f.time, f.camera_position)?;
    let offsets = b
        .vertices
        .iter()
        .map(|v| {
            let inputs = crate::material_eval::VertexInputs {
                uv1: v.uv.into(),
                uv2: if m.model { v.uv.into() } else { v.uv2.into() },
                world_pos: v.position,
                normal: v.normal,
                tangent: v.tangent,
                binormal: v.binormal,
                color: v.color.map(|c| f32::from(c) / 255.),
                object_scale: if m.model { v.object_scale } else { glam::Vec3::ONE },
                custom: v.custom,
                model: m.model,
            };
            program.offset(&inputs, sample)
        })
        .collect::<anyhow::Result<Vec<_>>>()?;
    for (v, o) in b.vertices.iter_mut().zip(offsets) {
        v.position += o;
    }
    Ok(())
}
