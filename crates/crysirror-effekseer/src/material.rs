// SPDX-License-Identifier: MPL-2.0
//! Material files (`Effekseer::Material::Load`, 1.52): `EFKM` code files and
//! the original code inside `eMCB` compiled files. Only what the shader
//! generator and renderer read is kept.
use anyhow::{Context, Result, bail, ensure};

#[derive(Clone, Debug, PartialEq)]
pub struct MaterialTexture {
    /// Sampler uniform name.
    pub name: String,
    /// Texture unit (`$TEX_P<index>$` in the code).
    pub index: i32,
    /// `TextureWrapType::Repeat`; otherwise clamp.
    pub repeat: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MaterialFile {
    /// `ShadingModelType::Lit`.
    pub lit: bool,
    pub refraction: bool,
    /// Custom data component counts as stored (0 to 4).
    pub custom_data: [i32; 2],
    pub textures: Vec<MaterialTexture>,
    /// Vec4 uniform names in order.
    pub uniforms: Vec<String>,
    /// Generic code (`GENE`).
    pub code: String,
}

struct Cursor<'a> {
    data: &'a [u8],
    at: usize,
}
impl Cursor<'_> {
    fn bytes(&mut self, n: usize) -> Result<&[u8]> {
        let end = self.at.checked_add(n).filter(|&e| e <= self.data.len()).context("material file truncated")?;
        let s = &self.data[self.at..end];
        self.at = end;
        Ok(s)
    }
    fn i32(&mut self) -> Result<i32> {
        Ok(i32::from_le_bytes(self.bytes(4)?.try_into().unwrap()))
    }
    /// A length-prefixed string read up to its first NUL.
    fn string(&mut self) -> Result<String> {
        let n = usize::try_from(self.i32()?).context("material string length")?;
        let s = self.bytes(n)?;
        let s = s.split(|&b| b == 0).next().unwrap_or_default();
        Ok(String::from_utf8_lossy(s).into_owned())
    }
}

impl MaterialFile {
    pub fn load(data: &[u8]) -> Result<Self> {
        match data.get(..4) {
            Some(b"EFKM") => Self::load_code(data),
            Some(b"eMCB") => Self::load_code(&compiled_original(data)?),
            _ => bail!("not an Effekseer material file"),
        }
    }
    fn load_code(data: &[u8]) -> Result<Self> {
        let mut r = Cursor { data, at: 4 };
        let version = r.i32()?;
        r.bytes(8)?;
        let mut m = MaterialFile { lit: true, refraction: false, custom_data: [0; 2], textures: Vec::new(), uniforms: Vec::new(), code: String::new() };
        while r.at < data.len() {
            let chunk: [u8; 4] = r.bytes(4)?.try_into().unwrap();
            let size = usize::try_from(r.i32()?).context("material chunk size")?;
            match &chunk {
                b"PRM_" => {
                    m.lit = r.i32()? == 0;
                    let _has_normal = r.i32()?;
                    m.refraction = r.i32()? > 0;
                    m.custom_data = [r.i32()?, r.i32()?];
                    ensure!(m.custom_data.iter().all(|c| (0..=4).contains(c)), "material custom data count");
                    let textures = r.i32()?;
                    ensure!((0..=1024).contains(&textures), "material texture count");
                    for _ in 0..textures {
                        let mut name = r.string()?;
                        // The variable name follows the display name from version 3.
                        if version >= 3 {
                            name = r.string()?;
                        }
                        let _default_path = r.string()?;
                        let index = r.i32()?;
                        r.bytes(12)?; // priority, param, value texture
                        let sampler = r.i32()?;
                        m.textures.push(MaterialTexture { name, index, repeat: sampler == 0 });
                    }
                    let uniforms = r.i32()?;
                    ensure!((0..=1024).contains(&uniforms), "material uniform count");
                    for _ in 0..uniforms {
                        let mut name = r.string()?;
                        if version >= 3 {
                            name = r.string()?;
                        }
                        r.bytes(12 + 16)?; // offset, priority, type, defaults
                        m.uniforms.push(name);
                    }
                }
                b"GENE" => {
                    m.code = r.string()?;
                }
                _ => {
                    r.bytes(size)?;
                }
            }
        }
        Ok(m)
    }
    /// `GetCustomData1Count`/`GetCustomData2Count`: at least two components
    /// when used.
    pub fn custom_count(&self, k: usize) -> usize {
        match self.custom_data[k] {
            0 => 0,
            c => c.max(2) as usize,
        }
    }
    /// The code offsets vertex positions (`worldPositionOffset` is not the
    /// generator's zero constant).
    pub fn offsets_positions(&self) -> bool {
        !self.code.contains("worldPositionOffset = $F3$(0.0,0.0,0.0);")
    }
}

/// The original material data inside an `eMCB` compiled material
/// (`CompiledMaterial::Load`).
fn compiled_original(data: &[u8]) -> Result<Vec<u8>> {
    let mut r = Cursor { data, at: 4 };
    let version = r.i32()?;
    ensure!(version != 0, "compiled material version 0");
    r.bytes(8)?;
    let platforms = usize::try_from(r.i32()?).context("compiled material platforms")?;
    r.bytes(platforms.checked_mul(4).context("compiled material platforms")?)?;
    let size = usize::try_from(r.i32()?).context("compiled material size")?;
    Ok(r.bytes(size)?.to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn string(out: &mut Vec<u8>, s: &str) {
        out.extend_from_slice(&(s.len() as i32 + 1).to_le_bytes());
        out.extend_from_slice(s.as_bytes());
        out.push(0);
    }

    #[test]
    fn code_material_and_its_fragment_program() {
        let mut prm = Vec::new();
        for v in [1, 0, 0, 1, 3] {
            prm.extend_from_slice(&i32::to_le_bytes(v)); // unlit, normal, refraction, custom 1, custom 2
        }
        prm.extend_from_slice(&1i32.to_le_bytes());
        string(&mut prm, "Texture");
        string(&mut prm, "efk_texture_10");
        string(&mut prm, "a.png");
        for v in [0, 0, 0, 0, 1] {
            prm.extend_from_slice(&i32::to_le_bytes(v)); // index, priority, param, value, clamp
        }
        prm.extend_from_slice(&1i32.to_le_bytes());
        string(&mut prm, "Speed");
        string(&mut prm, "efk_uniform_11");
        prm.extend_from_slice(&[0; 28]);
        let mut gene = Vec::new();
        string(&mut gene, "$F4$ val0 = $TEX_P0$$UV$1$TEX_S0$;\n$F3$ worldPositionOffset = $F3$(0.0,0.0,0.0);\n$F3$ emissive = val0.xyz * efk_uniform_11.x;\n$F1$ opacity = $F1$(1.0);\n$F1$ opacityMask = $F1$(1.0);\n");
        let mut data = b"EFKM".to_vec();
        data.extend_from_slice(&3i32.to_le_bytes());
        data.extend_from_slice(&[0; 8]);
        for (name, body) in [(b"PRM_", &prm), (b"GENE", &gene)] {
            data.extend_from_slice(name);
            data.extend_from_slice(&(body.len() as i32).to_le_bytes());
            data.extend_from_slice(body);
        }
        let m = MaterialFile::load(&data).unwrap();
        assert!(!m.lit && !m.refraction && !m.offsets_positions());
        assert_eq!((m.custom_count(0), m.custom_count(1)), (2, 3));
        assert_eq!(m.textures, [MaterialTexture { name: "efk_texture_10".into(), index: 0, repeat: false }]);
        assert_eq!(m.uniforms, ["efk_uniform_11"]);
        let glsl = crate::shaders::material_fragment(&m);
        for line in ["varying vec2 v_CustomData1;", "varying vec3 v_CustomData2;", "uniform sampler2D efk_texture_10;\nuniform sampler2D background;", "texture2D(efk_texture_10,GetUV(uv1))", "gl_FragColor = vec4(emissive, opacity);"] {
            assert!(glsl.contains(line), "{line}\n{glsl}");
        }
        assert!(MaterialFile::load(b"EFKM\x03\0\0\0").is_err());
    }
}
