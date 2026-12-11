// SPDX-License-Identifier: MPL-2.0
//! Native graphics state behind managed wrappers: meshes, materials, shader
//! property ids, textures (decoded RGBA and runtime pixels) and the state of
//! each CanvasRenderer. Keys are instance ids.
use crate::managed::{self, Fields};
use glam::{Vec2, Vec3, Vec4};
use std::collections::HashMap;

#[derive(Clone, Debug, Default)]
pub(crate) struct SubMesh {
    pub topology: i32,
    pub indices: Vec<u32>,
    pub base_vertex: u32,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct MeshData {
    pub revision: u64,
    pub skin: Option<std::sync::Arc<MeshSkin>>,
    pub index_format: i32,
    pub index_starts: Vec<u32>,
    pub positions: Vec<Vec3>,
    pub normals: Vec<Vec3>,
    pub tangents: Vec<Vec4>,
    /// Linear 0..1 RGBA.
    pub colors: Vec<[f32; 4]>,
    pub uv: [Vec<Vec4>; 8],
    pub submeshes: Vec<SubMesh>,
    pub bounds: (Vec3, Vec3),
}

#[derive(Clone, Debug, Default)]
pub(crate) struct MeshSkin {
    pub joints: Vec<[u16; 4]>,
    pub weights: Vec<[f32; 4]>,
    pub bind_poses: Vec<[f32; 16]>,
    pub shapes: Vec<crate::unity6::BlendShape>,
}

impl MeshData {
    pub(crate) fn index_start(&self, i: usize) -> u32 {
        self.index_starts.get(i).copied().unwrap_or_else(|| self.submeshes[..i].iter().map(|s|s.indices.len() as u32).sum())
    }

    pub fn recalculate_bounds(&mut self) {
        if self.positions.is_empty() {
            self.bounds = (Vec3::ZERO, Vec3::ZERO);
            return;
        }
        let (mut lo, mut hi) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
        for p in &self.positions {
            lo = lo.min(*p);
            hi = hi.max(*p);
        }
        self.bounds = ((lo + hi) * 0.5, (hi - lo) * 0.5);
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct TexEnv {
    pub texture: Option<i32>,
    pub scale: Vec2,
    pub offset: Vec2,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct MaterialData {
    pub shader: Option<i32>,
    pub floats: HashMap<String, f32>,
    pub colors: HashMap<String, Vec4>,
    pub textures: HashMap<String, TexEnv>,
    pub matrices: HashMap<String, glam::Mat4>,
    /// Float/vector/matrix array properties as flat components.
    pub arrays: HashMap<String, Vec<f32>>,
    pub keywords: Vec<String>,
    pub render_queue: i32,
}

/// Decoded pixels of a texture, top-down RGBA8, and its upload.
#[derive(Clone, Debug)]
pub(crate) struct Pixels {
    pub width: u32,
    pub height: u32,
    /// Shared between texture readers; writers copy on write (`Arc::make_mut`).
    pub rgba: std::sync::Arc<Vec<u8>>,
    /// Revision bumped on every change (uploads are cached per revision).
    pub revision: u64,
}

#[derive(Clone, Debug)]
pub(crate) struct CanvasRendererState {
    pub mesh: Option<std::sync::Arc<MeshData>>,
    pub materials: Vec<Option<i32>>,
    pub pop_materials: Vec<Option<i32>>,
    pub texture: Option<i32>,
    pub color: [f32; 4],
    pub alpha: f32,
    pub clip: Option<[f32; 4]>,
    pub cull: bool,
    pub is_mask: bool,
    pub has_pop: bool,
    pub cull_transparent: bool,
}

impl Default for CanvasRendererState {
    fn default() -> Self {
        Self {
            mesh: None,
            materials: Vec::new(),
            pop_materials: Vec::new(),
            texture: None,
            color: [1.0; 4],
            alpha: 1.0,
            clip: None,
            cull: false,
            is_mask: false,
            has_pop: false,
            cull_transparent: false,
        }
    }
}

#[derive(Default)]
pub(crate) struct Gfx {
    /// Native copies behind `Mesh.GetAllBoneWeights`/`GetBonesPerVertex`
    /// (Allocator.None arrays the mesh owns): skin identity, weights and
    /// per-vertex count addresses.
    pub skin_views: HashMap<i32, (usize, usize, usize)>,
    pub mesh_buffers: HashMap<i32, super::bind::mesh::Buffers>,
    pub meshes: HashMap<i32, std::sync::Arc<MeshData>>,
    pub materials: HashMap<i32, std::sync::Arc<MaterialData>>,
    pub textures: HashMap<i32, Pixels>,
    pub temporary_textures: HashMap<i32, crate::native::bind::rendertexture::Temporary>,
    pub retired_uploads: std::collections::BTreeSet<String>,
    /// CPU edits that have not yet been uploaded by Texture2D.Apply.
    pub texture_edits: HashMap<i32, Pixels>,
    pub texture_updates: HashMap<i32,u32>,
    pub texture_settings: crate::native::bind::material::textures::State,
    pub mip_chains: HashMap<i32, crate::native::bind::material::mips::Chain>,
    pub volumes: HashMap<i32, crate::native::bind::material::volume::Volume>,
    pub renderers: HashMap<i32, CanvasRendererState>,
    pub canvas_depths: HashMap<i32, (i32, i32)>,
    pub canvas_render_order: HashMap<i32, i32>,
    pub property_ids: HashMap<String, i32>,
    pub property_names: Vec<String>,
    pub shader_names: HashMap<i32, String>,
    pub parsed_shaders: HashMap<i32, std::sync::Arc<crate::shader::ShaderInfo>>,
    /// Signature checks for encountered Enviro weather shader variants.
    pub weather_programs: HashMap<i32, bool>,
    pub skybox_programs: HashMap<i32, bool>,
    pub moon_programs: HashMap<i32, Option<crate::native::bind::graphics::offscreen::Program>>,
    pub offscreen_mips: Option<(i32, std::sync::Arc<Vec<crysirror_image::ImageSurface>>)>,
    pub offscreen_depth: HashMap<i32, Vec<f32>>,
    pub global_floats: HashMap<String, f32>,
    pub global_vectors: HashMap<String, Vec4>,
    pub global_textures: HashMap<String, i32>,
    pub global_matrices: HashMap<String, glam::Mat4>,
    /// Global float/vector/matrix arrays as flat components.
    pub global_arrays: HashMap<String, Vec<f32>>,
    pub global_keywords: Vec<String>,
    pub next_revision: u64,
    /// Uploaded image paths by (texture id, revision).
    pub uploads: HashMap<i32, (u64, String)>,
    pub white: Option<i32>,
    pub black: Option<i32>,
    pub default_ui_material: Option<i32>,
    /// Material instances created by `Renderer.material(s)`.
    pub renderer_instances: HashMap<i32, Vec<Option<i32>>>,
    /// Property blocks by (renderer, material index or -1); each
    /// `SetPropertyBlock` stores a new instance.
    pub property_blocks: HashMap<(i32, i32), std::sync::Arc<MaterialData>>,
    /// Meshes created by `MeshFilter.mesh` (already instances).
    pub mesh_instances: std::collections::HashSet<i32>,
    pub active_render_texture: Option<i32>,
    /// Graphics.DrawMesh* submissions of the current frame.
    pub draw_queue: Vec<crate::native::bind::graphics::DrawCall>,
    pub gl: crate::native::bind::graphics::Gl,
}

impl Gfx {
    pub(crate) fn texture_updated(&mut self, id: i32) {
        let count = self.texture_updates.entry(id).or_default();
        *count = count.wrapping_add(1);
    }
    pub(crate) fn forget_texture(&mut self, id: i32) {
        self.offscreen_depth.remove(&id);
        if self.offscreen_mips.as_ref().is_some_and(|(tex, _)| *tex == id) {
            self.offscreen_mips = None;
        }
        self.volumes.remove(&id);
        self.texture_edits.remove(&id);
        self.mip_chains.remove(&id);
        self.texture_updates.remove(&id);
        self.texture_settings.remove(id);
        self.textures.remove(&id);
        self.temporary_textures.remove(&id);
        if self.active_render_texture == Some(id) {
            self.active_render_texture = None;
        }
        if let Some((_, path)) = self.uploads.remove(&id) {
            self.retired_uploads.insert(path);
        }
    }

    pub(crate) fn forget_mesh(&mut self, id: i32) {
        self.meshes.remove(&id);
        self.mesh_buffers.remove(&id);
    }
    pub(crate) fn store_mesh(&mut self, id: i32, mesh: impl Into<std::sync::Arc<MeshData>>) {
        let mut mesh = mesh.into();
        std::sync::Arc::make_mut(&mut mesh).revision = self.revision();
        self.meshes.insert(id, mesh);
    }

    pub fn property_id(&mut self, name: &str) -> i32 {
        if let Some(&id) = self.property_ids.get(name) {
            return id;
        }
        let id = self.property_names.len() as i32;
        self.property_names.push(name.to_owned());
        self.property_ids.insert(name.to_owned(), id);
        id
    }
    pub fn property_name(&self, id: i32) -> String {
        self.property_names.get(id as usize).cloned().unwrap_or_default()
    }
    pub fn revision(&mut self) -> u64 {
        self.next_revision += 1;
        self.next_revision
    }
}

/// Initial material state from a serialized Material (`m_SavedProperties`).
pub(crate) fn material_from_fields(f: &Fields, resolve: &mut dyn FnMut(crate::PPtr) -> Option<i32>) -> MaterialData {
    let mut m = MaterialData { render_queue: f.int("m_CustomRenderQueue").unwrap_or(-1) as i32, ..MaterialData::default() };
    if let Some(p) = f.pptr("m_Shader") {
        m.shader = resolve(p);
    }
    if let Some(k) = f.string("m_ShaderKeywords") {
        m.keywords = k.split_whitespace().map(str::to_owned).collect();
    }
    let Some(props) = f.fields("m_SavedProperties") else { return m };
    let pairs = |name: &str| -> Vec<(String, managed::Value)> {
        props
            .array(name)
            .unwrap_or(&[])
            .iter()
            .filter_map(|v| match v {
                managed::Value::Struct(p) => Some((p.string("first").unwrap_or("").to_owned(), p.get("second")?.clone())),
                _ => None,
            })
            .collect()
    };
    for (k, v) in pairs("m_Floats") {
        if let managed::Value::Float(x) = v {
            m.floats.insert(k, x as f32);
        }
    }
    for (k, v) in pairs("m_Colors") {
        if let Some(c) = crate::native::bind::props::floats(Some(&v), 4) {
            m.colors.insert(k, Vec4::new(c[0], c[1], c[2], c[3]));
        }
    }
    for (k, v) in pairs("m_TexEnvs") {
        if let managed::Value::Struct(t) = v {
            let fl = |n: &str, d: [f32; 2]| t.components(n).filter(|v| v.len() >= 2).map_or(Vec2::from(d), |v| Vec2::new(v[0], v[1]));
            m.textures.insert(
                k,
                TexEnv {
                    texture: t.pptr("m_Texture").and_then(|p| resolve(p)),
                    scale: fl("m_Scale", [1.0, 1.0]),
                    offset: fl("m_Offset", [0.0, 0.0]),
                },
            );
        }
    }
    m
}
