// SPDX-License-Identifier: MPL-2.0
//! Program draws ([`crysirror_scene::program`]): client shader programs
//! over package vertex data, drawn in the PBR opaque pass (queue ≤ 2500)
//! or after it in queue order. Shader modules, pipelines and package
//! buffers are cached by content; per-instance bind groups are rebuilt
//! only when the instance's resources change (constants alone are written
//! in place). Opaque draws also write the prepass depth, so later stages
//! test against them; draws after the opaque stage may sample its color
//! and (reversed) depth, and every draw may sample the screen-space sun
//! shadow mask drawn from the prepass depth before the opaque stage.
//! Packages with a `ProgramSkin` are deformed by compute before any program
//! draw: each instance copies its position/normal/tangent streams into one
//! buffer, adds active blend shapes, then applies its joint palette.
use crate::Gpu;
use anyhow::{Context, Result, ensure};
use crysirror_core::state::ClientId;
use crysirror_runtime::assets::Assets;
use crysirror_scene::program::{self, BindingLayout, Compare, Cull, Factor, ProgramSpec, SceneTexture, TextureKind, TextureSample};
use std::collections::HashMap;
use std::sync::Arc;

struct Package {
    surface_sun:bool,
    vertex: wgpu::ShaderModule,
    fragment: wgpu::ShaderModule,
    layouts: [wgpu::BindGroupLayout; 2],
    pipeline_layout: wgpu::PipelineLayout,
    streams: Vec<(wgpu::Buffer, u64, Vec<wgpu::VertexAttribute>)>,
    index: Option<(wgpu::Buffer, u32)>,
    vertex_count: u32,
    bindings: Vec<BindingLayout>,
    hash: u64,
    skin: Option<PackageSkin>,
}

/// A package's deformation inputs (`ProgramSkin`).
struct PackageSkin {
    spec: program::ProgramSkin,
    /// Per vertex: four joint indices, then the four weights' bits.
    influences: wgpu::Buffer,
    /// All blend shape records; `morphs` gives (first record, records).
    deltas: wgpu::Buffer,
    morphs: Vec<(u32, u32)>,
    skinned: bool,
}

/// An instance's deformed streams and their compute bindings.
struct Deform {
    /// Deformed positions, normals and tangents, one region each.
    out: wgpu::Buffer,
    /// (stream index, byte offset in `out`) drawn instead of the package stream.
    outputs: Vec<(usize, u64)>,
    palette: wgpu::Buffer,
    /// `DeformParams` entries at `DEFORM_STRIDE`: skin, then active morphs.
    params: wgpu::Buffer,
    bind: wgpu::BindGroup,
}

const DEFORM_STRIDE: u64 = 256;

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct DeformParams {
    count: u32,
    /// Bit 0: normals, bit 1: tangents, bit 2: joint palette.
    flags: u32,
    weight: f32,
    first: u32,
    /// First normal and tangent element in the output.
    normals: u32,
    tangents: u32,
    pad: [u32; 2],
}

const DEFORM: &str = "
struct Params { count: u32, flags: u32, weight: f32, first: u32, normals: u32, tangents: u32 };
@group(0) @binding(0) var<uniform> params: Params;
// Positions, then normals and tangents from their element offsets.
@group(0) @binding(1) var<storage, read_write> out: array<vec4<f32>>;
// Per vertex: joint indices, then weight bits.
@group(0) @binding(2) var<storage, read> influences: array<vec4<u32>>;
@group(0) @binding(3) var<storage, read> palette: array<mat4x4<f32>>;
@group(0) @binding(4) var<storage, read> deltas: array<f32>;
// One blend shape: each record adds its weighted deltas to one vertex.
@compute @workgroup_size(64) fn morph(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= params.count { return; }
    let b = (params.first + id.x) * 10u;
    let v = bitcast<u32>(deltas[b]);
    if v >= params.normals { return; }
    let w = params.weight;
    out[v] = out[v] + vec4<f32>(deltas[b + 1u], deltas[b + 2u], deltas[b + 3u], 0.0) * w;
    if (params.flags & 1u) != 0u {
        let n = params.normals + v;
        out[n] = out[n] + vec4<f32>(deltas[b + 4u], deltas[b + 5u], deltas[b + 6u], 0.0) * w;
    }
    if (params.flags & 2u) != 0u {
        let t = params.tangents + v;
        out[t] = out[t] + vec4<f32>(deltas[b + 7u], deltas[b + 8u], deltas[b + 9u], 0.0) * w;
    }
}
// Linear blend skinning in place; without a palette only the directions
// are renormalized.
@compute @workgroup_size(64) fn skin(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = id.x;
    if i >= params.count { return; }
    var k = mat4x4<f32>(vec4<f32>(1.0, 0.0, 0.0, 0.0), vec4<f32>(0.0, 1.0, 0.0, 0.0), vec4<f32>(0.0, 0.0, 1.0, 0.0), vec4<f32>(0.0, 0.0, 0.0, 1.0));
    if (params.flags & 4u) != 0u {
        let j = influences[2u * i];
        let w = bitcast<vec4<f32>>(influences[2u * i + 1u]);
        let n = arrayLength(&palette);
        k = mat4x4<f32>(vec4<f32>(0.0), vec4<f32>(0.0), vec4<f32>(0.0), vec4<f32>(0.0));
        for (var c = 0u; c < 4u; c = c + 1u) {
            if w[c] != 0.0 && j[c] < n {
                k = k + palette[j[c]] * w[c];
            }
        }
    }
    out[i] = vec4<f32>((k * vec4<f32>(out[i].xyz, 1.0)).xyz, 1.0);
    if (params.flags & 1u) != 0u {
        let n = out[params.normals + i];
        out[params.normals + i] = vec4<f32>(normalize((k * vec4<f32>(n.xyz, 0.0)).xyz), n.w);
    }
    if (params.flags & 2u) != 0u {
        let t = out[params.tangents + i];
        out[params.tangents + i] = vec4<f32>(normalize((k * vec4<f32>(t.xyz, 0.0)).xyz), t.w);
    }
}
";

struct Instance {
    spec: ProgramSpec,
    package: Arc<Package>,
    groups: [wgpu::BindGroup; 2],
    deform: Option<Deform>,
    buffers: Vec<((u32, u32), wgpu::Buffer)>,
    views: HashMap<(u32, u32), wgpu::TextureView>,
    samplers: HashMap<(u32, u32), wgpu::Sampler>,
    /// Bindings that take this frame's scene textures.
    scene: Vec<((u32, u32), SceneTexture)>,
    pipeline: u64,
    depth_pipeline: Option<u64>,
}

/// Pipeline variants of one program state.
#[derive(Clone, Copy, Hash, PartialEq, Eq)]
enum Stage {
    Opaque,
    Transparent,
    /// Depth-only, into the prepass depth.
    Depth,
}

/// The reversed-depth copy programs sample as a camera depth texture.
struct DepthCopy {
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    format: wgpu::TextureFormat,
    target: Option<(wgpu::Extent3d, wgpu::TextureView)>,
}

#[derive(Default)]
pub(crate) struct ProgramRenderer {
    pub(crate) surface_frame:Option<wgpu::BindGroupLayout>,
    packages: HashMap<String, Arc<Package>>,
    pipelines: HashMap<u64, wgpu::RenderPipeline>,
    instances: HashMap<u64, Instance>,
    images: HashMap<String, wgpu::TextureView>,
    fallbacks: HashMap<String, wgpu::TextureView>,
    /// This frame's draws: (queue, instance key).
    frame: Vec<(u16, u64)>,
    depth_copy: Option<DepthCopy>,
    shadow_mask: Option<ShadowMask>,
    deform: Option<DeformPipelines>,
}

struct DeformPipelines {
    layout: wgpu::BindGroupLayout,
    morph: wgpu::ComputePipeline,
    skin: wgpu::ComputePipeline,
}

/// The screen-space sun shadow mask (`SceneTexture::ShadowMask`), drawn by
/// `crysirror_shaders::sun_shadow_mask` over the PBR frame bindings.
struct ShadowMask {
    pipeline: wgpu::RenderPipeline,
    target: Option<(wgpu::Extent3d, wgpu::TextureView)>,
}

const DEPTH_COPY: &str = "
@group(0) @binding(0) var depth: texture_depth_2d;
@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let p = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4<f32>(p * 2.0 - 1.0, 0.0, 1.0);
}
@fragment fn fs(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {
    // Bottom row first.
    let h = i32(textureDimensions(depth).y);
    let d = textureLoad(depth, vec2<i32>(i32(p.x), h - 1 - i32(p.y)), 0);
    return vec4<f32>(1.0 - d, 0.0, 0.0, 1.0);
}
";

fn hash<T: std::hash::Hash>(v: T) -> u64 {
    use std::hash::{BuildHasher, BuildHasherDefault};
    BuildHasherDefault::<std::collections::hash_map::DefaultHasher>::default().hash_one(v)
}

fn compare(c: Compare) -> wgpu::CompareFunction {
    use wgpu::CompareFunction as C;
    match c {
        Compare::Never => C::Never,
        Compare::Less => C::Less,
        Compare::Equal => C::Equal,
        Compare::LessEqual => C::LessEqual,
        Compare::Greater => C::Greater,
        Compare::NotEqual => C::NotEqual,
        Compare::GreaterEqual => C::GreaterEqual,
        Compare::Always => C::Always,
    }
}

fn factor(f: Factor) -> wgpu::BlendFactor {
    use wgpu::BlendFactor as F;
    match f {
        Factor::Zero => F::Zero,
        Factor::One => F::One,
        Factor::Src => F::Src,
        Factor::OneMinusSrc => F::OneMinusSrc,
        Factor::SrcAlpha => F::SrcAlpha,
        Factor::OneMinusSrcAlpha => F::OneMinusSrcAlpha,
        Factor::Dst => F::Dst,
        Factor::OneMinusDst => F::OneMinusDst,
        Factor::DstAlpha => F::DstAlpha,
        Factor::OneMinusDstAlpha => F::OneMinusDstAlpha,
        Factor::SrcAlphaSaturated => F::SrcAlphaSaturated,
    }
}

fn component(c: program::BlendComponent) -> wgpu::BlendComponent {
    use program::BlendOp as O;
    wgpu::BlendComponent {
        src_factor: factor(c.src),
        dst_factor: factor(c.dst),
        operation: match c.op {
            O::Add => wgpu::BlendOperation::Add,
            O::Subtract => wgpu::BlendOperation::Subtract,
            O::ReverseSubtract => wgpu::BlendOperation::ReverseSubtract,
            O::Min => wgpu::BlendOperation::Min,
            O::Max => wgpu::BlendOperation::Max,
        },
    }
}

fn dimension(k: TextureKind) -> wgpu::TextureViewDimension {
    match k {
        TextureKind::D1 => wgpu::TextureViewDimension::D1,
        TextureKind::D2 | TextureKind::D2Multisampled => wgpu::TextureViewDimension::D2,
        TextureKind::D2Array => wgpu::TextureViewDimension::D2Array,
        TextureKind::D3 => wgpu::TextureViewDimension::D3,
        TextureKind::Cube => wgpu::TextureViewDimension::Cube,
        TextureKind::CubeArray => wgpu::TextureViewDimension::CubeArray,
    }
}

fn layout_entry(b: &BindingLayout) -> wgpu::BindGroupLayoutEntry {
    let vis = wgpu::ShaderStages::VERTEX_FRAGMENT;
    let (binding, ty) = match *b {
        BindingLayout::Uniform { binding, size, .. } => (binding, wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: wgpu::BufferSize::new(u64::from(size) * 16) }),
        BindingLayout::Storage { binding, .. } => (binding, wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Storage { read_only: true }, has_dynamic_offset: false, min_binding_size: None }),
        BindingLayout::Texture { binding, dim, sample, .. } => (
            binding,
            wgpu::BindingType::Texture {
                sample_type: match sample {
                    TextureSample::Float => wgpu::TextureSampleType::Float { filterable: true },
                    TextureSample::Sint => wgpu::TextureSampleType::Sint,
                    TextureSample::Uint => wgpu::TextureSampleType::Uint,
                    TextureSample::Depth => wgpu::TextureSampleType::Depth,
                },
                view_dimension: dimension(dim),
                multisampled: dim == TextureKind::D2Multisampled,
            },
        ),
        BindingLayout::Sampler { binding, comparison, .. } => (binding, wgpu::BindingType::Sampler(if comparison { wgpu::SamplerBindingType::Comparison } else { wgpu::SamplerBindingType::Filtering })),
    };
    wgpu::BindGroupLayoutEntry { binding, visibility: vis, ty, count: None }
}

fn attribute_format(f: program::AttributeFormat) -> wgpu::VertexFormat {
    use program::AttributeFormat as A;
    match f {
        A::Float32x1 => wgpu::VertexFormat::Float32,
        A::Float32x2 => wgpu::VertexFormat::Float32x2,
        A::Float32x3 => wgpu::VertexFormat::Float32x3,
        A::Float32x4 => wgpu::VertexFormat::Float32x4,
        A::Uint32x4 => wgpu::VertexFormat::Uint32x4,
        A::Sint32x4 => wgpu::VertexFormat::Sint32x4,
        A::Unorm8x4 => wgpu::VertexFormat::Unorm8x4,
    }
}

impl ProgramRenderer {
    fn package(&mut self, gpu: &Gpu, assets: &mut Assets, client: u32, asset: &str) -> Result<Arc<Package>> {
        let key = format!("{client}@{}:{asset}", assets.revision(ClientId(client)));
        if let Some(p) = self.packages.get(&key) {
            return Ok(p.clone());
        }
        ensure!(self.packages.len() < 4096, "program package limit");
        let bytes = assets.read_for(ClientId(client), asset)?;
        let (pkg, bin) = program::decode_package(&bytes)?;
        let d = &gpu.device;
        let module = |label: &str, src: &str| -> Result<wgpu::ShaderModule> {
            let scope = d.push_error_scope(wgpu::ErrorFilter::Validation);
            let m = d.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some(label), source: wgpu::ShaderSource::Wgsl(src.into()) });
            crate::pipeline::Validation::new(scope.pop()).with_context(|| format!("{label} {asset}"))?;
            Ok(m)
        };
        let vertex = module("program vertex", &pkg.vertex)?;
        let fragment = module("program fragment", &pkg.fragment)?;
        let layouts = [0u32, 1].map(|g| {
            let entries: Vec<_> = pkg.bindings.iter().filter(|b| b.slot().0 == g).map(layout_entry).collect();
            d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("program group"), entries: &entries })
        });
        let surface_sun=pkg.fragment.contains(crysirror_shaders::PROGRAM_SURFACE_SUN);
        let mut groups=vec![Some(&layouts[0]),Some(&layouts[1])];
        if surface_sun {groups.push(Some(self.surface_frame.as_ref().context("transparent sun requires a scene frame")?));}
        let pipeline_layout = d.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("program"), bind_group_layouts: &groups, immediate_size: 0 });
        use wgpu::util::DeviceExt;
        let stream_usage = if pkg.skin.is_some() { wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_SRC } else { wgpu::BufferUsages::VERTEX };
        let streams = pkg
            .streams
            .iter()
            .map(|s| {
                let data = &bin[s.bytes[0] as usize..s.bytes[1] as usize];
                let buffer = d.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("program vertices"), contents: data, usage: stream_usage });
                let attrs = s.attributes.iter().map(|a| wgpu::VertexAttribute { format: attribute_format(a.format), offset: u64::from(a.offset), shader_location: a.location }).collect();
                (buffer, u64::from(s.stride), attrs)
            })
            .collect();
        let index = pkg.indices.map(|r| {
            let data = &bin[r[0] as usize..r[1] as usize];
            (d.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("program indices"), contents: data, usage: wgpu::BufferUsages::INDEX }), (data.len() / 4) as u32)
        });
        let skin = pkg.skin.as_ref().map(|k| {
            // Storage bindings need at least one element.
            let storage = |label: &str, data: &[u8]| d.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some(label), contents: if data.is_empty() { &[0; 16] } else { data }, usage: wgpu::BufferUsages::STORAGE });
            let range = |r: [u32; 2]| &bin[r[0] as usize..r[1] as usize];
            let mut deltas = Vec::new();
            let mut morphs = Vec::new();
            for &r in &k.morphs {
                let first = (deltas.len() / program::MORPH_DELTA_BYTES as usize) as u32;
                deltas.extend_from_slice(range(r));
                morphs.push((first, (r[1] - r[0]) / program::MORPH_DELTA_BYTES));
            }
            let skinned = k.joints[1] > k.joints[0];
            let mut influences = Vec::new();
            if skinned {
                for (j, w) in range(k.joints).chunks_exact(16).zip(range(k.weights).chunks_exact(16)) {
                    influences.extend_from_slice(j);
                    influences.extend_from_slice(w);
                }
            }
            PackageSkin { spec: k.clone(), influences: storage("program influences", &influences), deltas: storage("program blend shapes", &deltas), morphs, skinned }
        });
        let p = Arc::new(Package { surface_sun, vertex, fragment, layouts, pipeline_layout, streams, index, vertex_count: pkg.vertex_count, bindings: pkg.bindings, hash: hash((&pkg.vertex, &pkg.fragment, key.as_str())), skin });
        self.packages.insert(key, p.clone());
        Ok(p)
    }

    fn image(&mut self, gpu: &Gpu, assets: &mut Assets, client: u32, path: &str, srgb: bool, bottom_up: bool) -> Result<wgpu::TextureView> {
        let key = format!("{client}@{}:{srgb}:{bottom_up}:{path}", assets.revision(ClientId(client)));
        if let Some(v) = self.images.get(&key) {
            return Ok(v.clone());
        }
        let bytes = assets.read_for(ClientId(client), path)?;
        let mut surface = if path.ends_with(".glb") { crysirror_image::decode_standard(program::decode_texture(&bytes)?)? } else { crysirror_image::decode_standard(&bytes)? };
        if bottom_up {
            let row = surface.width as usize * 4;
            let rows: Vec<&[u8]> = surface.rgba.chunks_exact(row).rev().collect();
            surface.rgba = rows.concat();
        }
        let levels = crysirror_asset::pbr::mip_chain(surface.width, surface.height, surface.rgba, srgb);
        let (_, v) = crate::pbr::PbrRenderer::upload_rgba(gpu, surface.width, surface.height, &levels, srgb);
        if self.images.len() > 4096 {
            self.images.clear();
        }
        self.images.insert(key, v.clone());
        Ok(v)
    }

    fn fallback(&mut self, gpu: &Gpu, dim: TextureKind, sample: TextureSample, value: [f32; 4]) -> wgpu::TextureView {
        let key = format!("{dim:?}{sample:?}{value:?}");
        if let Some(v) = self.fallbacks.get(&key) {
            return v.clone();
        }
        let layers = match dim {
            TextureKind::Cube | TextureKind::CubeArray => 6,
            _ => 1,
        };
        let (format, texel): (wgpu::TextureFormat, Vec<u8>) = match sample {
            TextureSample::Depth => (wgpu::TextureFormat::Depth32Float, 1f32.to_le_bytes().to_vec()),
            TextureSample::Sint => (wgpu::TextureFormat::Rgba32Sint, value.iter().flat_map(|v| (*v as i32).to_le_bytes()).collect()),
            TextureSample::Uint => (wgpu::TextureFormat::Rgba32Uint, value.iter().flat_map(|v| (*v as u32).to_le_bytes()).collect()),
            // Filterable, as the programs' samplers expect.
            TextureSample::Float => (wgpu::TextureFormat::Rgba16Float, value.iter().flat_map(|v| half_bits(*v).to_le_bytes()).collect()),
        };
        let size = wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: layers };
        let t = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("program fallback"),
            size,
            mip_level_count: 1,
            sample_count: if dim == TextureKind::D2Multisampled { 4 } else { 1 },
            dimension: match dim {
                TextureKind::D1 => wgpu::TextureDimension::D1,
                TextureKind::D3 => wgpu::TextureDimension::D3,
                _ => wgpu::TextureDimension::D2,
            },
            format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST | if dim == TextureKind::D2Multisampled || sample == TextureSample::Depth { wgpu::TextureUsages::RENDER_ATTACHMENT } else { wgpu::TextureUsages::empty() },
            view_formats: &[],
        });
        if dim != TextureKind::D2Multisampled && sample != TextureSample::Depth {
            for layer in 0..layers {
                gpu.queue.write_texture(
                    wgpu::TexelCopyTextureInfo { texture: &t, mip_level: 0, origin: wgpu::Origin3d { x: 0, y: 0, z: layer }, aspect: wgpu::TextureAspect::All },
                    &texel,
                    wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(texel.len() as u32), rows_per_image: Some(1) },
                    wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
                );
            }
        }
        let v = t.create_view(&wgpu::TextureViewDescriptor { dimension: Some(dimension(dim)), ..Default::default() });
        self.fallbacks.insert(key, v.clone());
        v
    }

    fn pipeline(&mut self, gpu: &Gpu, p: &Package, spec: &ProgramSpec, samples: u32, stage: Stage) -> Result<u64> {
        let s = &spec.state;
        let key = hash((p.hash, format!("{s:?}"), samples, stage));
        if self.pipelines.contains_key(&key) {
            return Ok(key);
        }
        let scope = gpu.device.push_error_scope(wgpu::ErrorFilter::Validation);
        let buffers: Vec<wgpu::VertexBufferLayout<'_>> = p.streams.iter().map(|(_, stride, attrs)| wgpu::VertexBufferLayout { array_stride: *stride, step_mode: wgpu::VertexStepMode::Vertex, attributes: attrs }).collect();
        let buffers: Vec<Option<wgpu::VertexBufferLayout<'_>>> = buffers.into_iter().map(Some).collect();
        let color = [Some(wgpu::ColorTargetState {
            format: crate::pbr::HDR,
            blend: s.blend.map(|[c, a]| wgpu::BlendState { color: component(c), alpha: component(a) }),
            write_mask: wgpu::ColorWrites::from_bits_truncate(u32::from(s.write_mask & 0xf)),
        })];
        let pipeline = gpu.device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            cache: None,
            label: Some("program"),
            layout: Some(&p.pipeline_layout),
            vertex: wgpu::VertexState { module: &p.vertex, entry_point: Some("vs_main"), buffers: &buffers, compilation_options: Default::default() },
            // The depth variant keeps the fragment stage for its discards;
            // its color output has no target.
            fragment: Some(wgpu::FragmentState {
                module: &p.fragment,
                entry_point: Some("fs_main"),
                targets: if stage == Stage::Depth { &[] } else { &color },
                compilation_options: Default::default(),
            }),
            // Clip positions come from the original programs, whose front
            // faces wind clockwise (Direct3D).
            primitive: wgpu::PrimitiveState {
                front_face: wgpu::FrontFace::Cw,
                cull_mode: match s.cull {
                    Cull::None => None,
                    Cull::Back => Some(wgpu::Face::Back),
                    Cull::Front => Some(wgpu::Face::Front),
                },
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: crate::pbr::DEPTH,
                // The transparent stage tests the prepass depth read-only.
                depth_write_enabled: Some(s.depth_write && stage != Stage::Transparent),
                depth_compare: Some(compare(s.depth_compare)),
                stencil: Default::default(),
                bias: wgpu::DepthBiasState { constant: s.depth_bias, slope_scale: s.depth_bias_slope, clamp: 0. },
            }),
            multisample: wgpu::MultisampleState { count: if stage == Stage::Opaque { samples } else { 1 }, ..Default::default() },
            multiview_mask: None,
        });
        crate::pipeline::Validation::new(scope.pop()).context("program pipeline")?;
        self.pipelines.insert(key, pipeline);
        Ok(key)
    }

    /// Prepare this frame's program draws.
    pub(crate) fn prepare(&mut self, gpu: &Gpu, assets: &mut Assets, scene: &crysirror_scene::view::PbrScene, samples: u32) -> Result<Vec<String>> {
        let mut errors = Vec::new();
        self.frame.clear();
        let mut live = std::collections::HashSet::new();
        for inst in &scene.instances {
            let crysirror_scene::view::PbrDrawable::Program { client, spec } = &inst.drawable else { continue };
            live.insert(inst.key);
            match self.instance(gpu, assets, *client, inst.key, spec, samples) {
                Ok(()) => self.frame.push((spec.queue, inst.key)),
                Err(e) => errors.push(format!("program draw {}: {e:#}", inst.key)),
            }
        }
        self.instances.retain(|k, _| live.contains(k));
        self.frame.sort_by_key(|&(q, k)| (q, k));
        Ok(errors)
    }

    fn instance(&mut self, gpu: &Gpu, assets: &mut Assets, client: u32, key: u64, spec: &ProgramSpec, samples: u32) -> Result<()> {
        if let Some(i) = self.instances.get_mut(&key) {
            if i.spec == *spec {
                return Ok(());
            }
            // Same resources: write the constants in place.
            let same = i.spec.package == spec.package && i.spec.textures == spec.textures && i.spec.samplers == spec.samplers && i.spec.state == spec.state && i.spec.queue == spec.queue;
            if same && spec.uniforms.iter().all(|u| i.buffers.iter().any(|(s, b)| *s == (u.group, u.binding) && b.size() >= (u.words.len() * 4) as u64)) {
                for u in &spec.uniforms {
                    let (_, buffer) = i.buffers.iter().find(|(s, _)| *s == (u.group, u.binding)).expect("checked above");
                    gpu.queue.write_buffer(buffer, 0, bytemuck::cast_slice(&u.words));
                }
                i.spec = spec.clone();
                return Ok(());
            }
        }
        let package = self.package(gpu, assets, client, &spec.package)?;
        ensure!(!package.surface_sun||spec.queue>2500,"surface-sun shader requires the transparent pass");
        let d = &gpu.device;
        use wgpu::util::DeviceExt;
        let mut buffers = Vec::new();
        let mut views: HashMap<(u32, u32), wgpu::TextureView> = HashMap::new();
        let mut samplers: HashMap<(u32, u32), wgpu::Sampler> = HashMap::new();
        let mut scene = Vec::new();
        for b in package.bindings.clone() {
            match b {
                BindingLayout::Uniform { group, binding, size } => {
                    let mut words = spec.uniforms.iter().find(|u| u.group == group && u.binding == binding).map_or_else(Vec::new, |u| u.words.clone());
                    words.resize(size as usize * 4, 0);
                    buffers.push(((group, binding), d.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("program constants"), contents: bytemuck::cast_slice(&words), usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST })));
                }
                BindingLayout::Storage { group, binding } => {
                    let words = spec.uniforms.iter().find(|u| u.group == group && u.binding == binding).map_or_else(|| vec![0u32; 4], |u| u.words.clone());
                    buffers.push(((group, binding), d.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("program storage"), contents: bytemuck::cast_slice(&words), usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST })));
                }
                BindingLayout::Texture { group, binding, dim, sample } => {
                    let t = spec.textures.iter().find(|t| t.group == group && t.binding == binding);
                    if let Some(kind) = t.and_then(|t| t.scene).filter(|k| dim == TextureKind::D2 && sample == TextureSample::Float && (spec.queue > 2500 || *k == SceneTexture::ShadowMask)) {
                        scene.push(((group, binding), kind));
                    }
                    let view = match t.and_then(|t| t.image.as_ref().map(|i| (i, t.srgb, t.bottom_up))) {
                        Some((image, srgb, bottom_up)) if dim == TextureKind::D2 && sample == TextureSample::Float => self.image(gpu, assets, client, image, srgb, bottom_up)?,
                        _ => self.fallback(gpu, dim, sample, t.map_or([0., 0., 0., 1.], |t| t.fallback)),
                    };
                    views.insert((group, binding), view);
                }
                BindingLayout::Sampler { group, binding, comparison } => {
                    let s = spec.samplers.iter().find(|s| s.group == group && s.binding == binding);
                    let filter = |f: program::Filter| if f == program::Filter::Linear { wgpu::FilterMode::Linear } else { wgpu::FilterMode::Nearest };
                    let mip = |f: program::Filter| if f == program::Filter::Linear { wgpu::MipmapFilterMode::Linear } else { wgpu::MipmapFilterMode::Nearest };
                    let address = |a: program::Address| match a {
                        program::Address::Repeat => wgpu::AddressMode::Repeat,
                        program::Address::Clamp => wgpu::AddressMode::ClampToEdge,
                        program::Address::Mirror => wgpu::AddressMode::MirrorRepeat,
                    };
                    let (mag, min, mipf) = (s.map_or(wgpu::FilterMode::Linear, |s| filter(s.mag)), s.map_or(wgpu::FilterMode::Linear, |s| filter(s.min)), s.map_or(wgpu::MipmapFilterMode::Linear, |s| mip(s.mip)));
                    // Anisotropy requires linear filtering throughout.
                    let all_linear = mag == wgpu::FilterMode::Linear && min == wgpu::FilterMode::Linear && mipf == wgpu::MipmapFilterMode::Linear;
                    let desc = wgpu::SamplerDescriptor {
                        label: Some("program sampler"),
                        address_mode_u: s.map_or(wgpu::AddressMode::Repeat, |s| address(s.address[0])),
                        address_mode_v: s.map_or(wgpu::AddressMode::Repeat, |s| address(s.address[1])),
                        address_mode_w: s.map_or(wgpu::AddressMode::Repeat, |s| address(s.address[2])),
                        mag_filter: mag,
                        min_filter: min,
                        mipmap_filter: mipf,
                        compare: if comparison { Some(s.and_then(|s| s.compare).map_or(wgpu::CompareFunction::LessEqual, compare)) } else { None },
                        anisotropy_clamp: if all_linear { s.map_or(1, |s| s.anisotropy.clamp(1, 16)) } else { 1 },
                        ..Default::default()
                    };
                    samplers.insert((group, binding), d.create_sampler(&desc));
                }
            }
        }
        let groups = groups(gpu, &package, &buffers, &views, &samplers);
        let opaque = spec.queue <= 2500;
        let pipeline = self.pipeline(gpu, &package, spec, samples, if opaque { Stage::Opaque } else { Stage::Transparent })?;
        let depth_pipeline = if opaque && spec.state.depth_write { Some(self.pipeline(gpu, &package, spec, samples, Stage::Depth)?) } else { None };
        let deform = match &package.skin {
            Some(k) => Some(self.deform_instance(gpu, &package, k, spec.skin.as_ref().map_or(1, |p| p.palette.len().clamp(1, 4096)))?),
            None => None,
        };
        self.instances.insert(key, Instance { spec: spec.clone(), package, groups, deform, buffers, views, samplers, scene, pipeline, depth_pipeline });
        Ok(())
    }

    /// Bind this frame's scene textures to the draws after the opaque
    /// stage that sample them: `color` (the opaque HDR copy) and `depth`
    /// (the prepass depth, converted here to reversed depth).
    pub(crate) fn bind_scene(&mut self, gpu: &Gpu, encoder: &mut wgpu::CommandEncoder, color: &wgpu::TextureView, depth: &wgpu::TextureView, size: wgpu::Extent3d) {
        let live: Vec<u64> = self.frame.iter().map(|&(_, k)| k).filter(|k| self.instances.get(k).is_some_and(|i| i.scene.iter().any(|(_, s)| *s != SceneTexture::ShadowMask))).collect();
        if live.is_empty() {
            return;
        }
        let needs_depth = live.iter().any(|k| self.instances[k].scene.iter().any(|(_, s)| *s == SceneTexture::ReversedDepth));
        let reversed = needs_depth.then(|| self.reversed_depth(gpu, encoder, depth, size));
        for k in live {
            let i = self.instances.get_mut(&k).expect("live instance");
            for &(slot, kind) in &i.scene {
                let view = match kind {
                    SceneTexture::Color => color.clone(),
                    SceneTexture::ReversedDepth => reversed.clone().expect("reversed depth"),
                    // Bound before the opaque stage.
                    SceneTexture::ShadowMask => continue,
                };
                i.views.insert(slot, view);
            }
            i.groups = groups(gpu, &i.package, &i.buffers, &i.views, &i.samplers);
        }
    }

    fn deform_pipelines(&mut self, gpu: &Gpu) -> Result<&DeformPipelines> {
        if self.deform.is_none() {
            let d = &gpu.device;
            let scope = d.push_error_scope(wgpu::ErrorFilter::Validation);
            let storage = |binding: u32, read_only: bool| wgpu::BindGroupLayoutEntry { binding, visibility: wgpu::ShaderStages::COMPUTE, ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Storage { read_only }, has_dynamic_offset: false, min_binding_size: None }, count: None };
            let layout = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("program deform"),
                entries: &[
                    wgpu::BindGroupLayoutEntry { binding: 0, visibility: wgpu::ShaderStages::COMPUTE, ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: true, min_binding_size: wgpu::BufferSize::new(32) }, count: None },
                    storage(1, false),
                    storage(2, true),
                    storage(3, true),
                    storage(4, true),
                ],
            });
            let module = d.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("program deform"), source: wgpu::ShaderSource::Wgsl(DEFORM.into()) });
            let pl = d.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("program deform"), bind_group_layouts: &[Some(&layout)], immediate_size: 0 });
            let pipeline = |entry: &str| d.create_compute_pipeline(&wgpu::ComputePipelineDescriptor { label: Some("program deform"), layout: Some(&pl), module: &module, entry_point: Some(entry), compilation_options: Default::default(), cache: None });
            let (morph, skin) = (pipeline("morph"), pipeline("skin"));
            crate::pipeline::Validation::new(scope.pop()).context("program deform pipelines")?;
            self.deform = Some(DeformPipelines { layout, morph, skin });
        }
        Ok(self.deform.as_ref().expect("created above"))
    }

    fn deform_instance(&mut self, gpu: &Gpu, package: &Package, k: &PackageSkin, joints: usize) -> Result<Deform> {
        let d = &gpu.device;
        let region = u64::from(package.vertex_count) * 16;
        let outputs: Vec<(usize, u64)> = [Some(k.spec.positions), k.spec.normals, k.spec.tangents].into_iter().flatten().enumerate().map(|(n, i)| (i as usize, n as u64 * region)).collect();
        let out = d.create_buffer(&wgpu::BufferDescriptor { label: Some("program deformed vertices"), size: region.max(16) * outputs.len() as u64, usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::COPY_SRC, mapped_at_creation: false });
        let palette = d.create_buffer(&wgpu::BufferDescriptor { label: Some("program palette"), size: 64 * joints as u64, usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        let params = d.create_buffer(&wgpu::BufferDescriptor { label: Some("program deform params"), size: DEFORM_STRIDE * (1 + k.morphs.len() as u64), usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        let pipes = self.deform_pipelines(gpu)?;
        let bind = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("program deform"),
            layout: &pipes.layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: &params, offset: 0, size: wgpu::BufferSize::new(32) }) },
                wgpu::BindGroupEntry { binding: 1, resource: out.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 2, resource: k.influences.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 3, resource: palette.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 4, resource: k.deltas.as_entire_binding() },
            ],
        });
        Ok(Deform { out, outputs, palette, params, bind })
    }

    /// Deform this frame's skinned and blend-shape draws (before any
    /// program draw is recorded).
    pub(crate) fn deform(&mut self, gpu: &Gpu, encoder: &mut wgpu::CommandEncoder) {
        let Some(pipes) = self.deform.as_ref() else { return };
        let mut jobs = Vec::new();
        for &(_, key) in &self.frame {
            let Some(i) = self.instances.get(&key) else { continue };
            let (Some(df), Some(k)) = (&i.deform, &i.package.skin) else { continue };
            for &(s, offset) in &df.outputs {
                let base = &i.package.streams[s].0;
                encoder.copy_buffer_to_buffer(base, 0, &df.out, offset, base.size());
            }
            let pose = i.spec.skin.clone().unwrap_or_default();
            let flags = u32::from(k.spec.normals.is_some()) | (u32::from(k.spec.tangents.is_some()) << 1) | (u32::from(k.skinned && !pose.palette.is_empty()) << 2);
            if !pose.palette.is_empty() {
                let n = pose.palette.len().min((df.palette.size() / 64) as usize);
                gpu.queue.write_buffer(&df.palette, 0, bytemuck::cast_slice(&pose.palette[..n]));
            }
            // Element offsets of the normal and tangent regions (the morph
            // pass bounds vertex indices by the first).
            let at = |i: Option<u32>| i.and_then(|i| df.outputs.iter().find(|(s, _)| *s == i as usize)).map_or(0, |(_, o)| (o / 16) as u32);
            let base = DeformParams { count: i.package.vertex_count, flags, weight: 0., first: 0, normals: at(k.spec.normals).max(i.package.vertex_count), tangents: at(k.spec.tangents), pad: [0; 2] };
            let mut entries = vec![(base, false)];
            for &(m, weight) in &pose.morphs {
                if let Some(&(first, count)) = k.morphs.get(m as usize).filter(|_| weight != 0.) {
                    entries.push((DeformParams { count, weight, first, ..base }, true));
                }
            }
            for (n, (p, _)) in entries.iter().enumerate() {
                gpu.queue.write_buffer(&df.params, n as u64 * DEFORM_STRIDE, bytemuck::bytes_of(p));
            }
            jobs.push((key, entries));
        }
        if jobs.is_empty() {
            return;
        }
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("program deform"), timestamp_writes: None });
        for (key, entries) in &jobs {
            let df = self.instances[key].deform.as_ref().expect("deformed instance");
            // Blend shapes first, then skinning (entry 0).
            pass.set_pipeline(&pipes.morph);
            for (n, (p, _)) in entries.iter().enumerate().skip(1) {
                pass.set_bind_group(0, &df.bind, &[(n as u64 * DEFORM_STRIDE) as u32]);
                pass.dispatch_workgroups(p.count.div_ceil(64).min(65535), 1, 1);
            }
            pass.set_pipeline(&pipes.skin);
            pass.set_bind_group(0, &df.bind, &[0]);
            pass.dispatch_workgroups(entries[0].0.count.div_ceil(64).min(65535), 1, 1);
        }
    }

    /// Whether this frame's draws sample the sun shadow mask.
    pub(crate) fn needs_shadow_mask(&self) -> bool {
        self.frame.iter().any(|(_, k)| self.instances.get(k).is_some_and(|i| i.scene.iter().any(|(_, s)| *s == SceneTexture::ShadowMask)))
    }

    /// Draw the sun shadow mask of the prepass depth bound in `frame_bind`
    /// (the PBR frame group) and bind it to the draws that sample it.
    pub(crate) fn bind_shadow_mask(&mut self, gpu: &Gpu, encoder: &mut wgpu::CommandEncoder, frame_layout: &wgpu::BindGroupLayout, frame_bind: &wgpu::BindGroup, size: wgpu::Extent3d) -> Result<()> {
        let d = &gpu.device;
        if self.shadow_mask.is_none() {
            let scope = d.push_error_scope(wgpu::ErrorFilter::Validation);
            let module = d.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("sun shadow mask"), source: wgpu::ShaderSource::Wgsl(crysirror_shaders::sun_shadow_mask().into()) });
            let layout = d.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("sun shadow mask"), bind_group_layouts: &[Some(frame_layout)], immediate_size: 0 });
            let pipeline = d.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                cache: None,
                label: Some("sun shadow mask"),
                layout: Some(&layout),
                vertex: wgpu::VertexState { module: &module, entry_point: Some("vs_shadow_mask"), buffers: &[], compilation_options: Default::default() },
                fragment: Some(wgpu::FragmentState { module: &module, entry_point: Some("fs_shadow_mask"), targets: &[Some(wgpu::TextureFormat::R8Unorm.into())], compilation_options: Default::default() }),
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                multiview_mask: None,
            });
            crate::pipeline::Validation::new(scope.pop()).context("sun shadow mask pipeline")?;
            self.shadow_mask = Some(ShadowMask { pipeline, target: None });
        }
        let mask = self.shadow_mask.as_mut().expect("created above");
        if mask.target.as_ref().is_none_or(|(s, _)| *s != size) {
            let t = d.create_texture(&wgpu::TextureDescriptor {
                label: Some("sun shadow mask"),
                size,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::R8Unorm,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            });
            mask.target = Some((size, t.create_view(&Default::default())));
        }
        let target = mask.target.as_ref().expect("target").1.clone();
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("sun shadow mask"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment { view: &target, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::WHITE), store: wgpu::StoreOp::Store } })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&mask.pipeline);
            pass.set_bind_group(0, frame_bind, &[]);
            pass.draw(0..3, 0..1);
        }
        let live: Vec<u64> = self.frame.iter().map(|&(_, k)| k).collect();
        for k in live {
            let Some(i) = self.instances.get_mut(&k) else { continue };
            let slots: Vec<(u32, u32)> = i.scene.iter().filter(|(_, s)| *s == SceneTexture::ShadowMask).map(|(slot, _)| *slot).collect();
            if slots.is_empty() {
                continue;
            }
            for slot in slots {
                i.views.insert(slot, target.clone());
            }
            i.groups = groups(gpu, &i.package, &i.buffers, &i.views, &i.samplers);
        }
        Ok(())
    }

    fn reversed_depth(&mut self, gpu: &Gpu, encoder: &mut wgpu::CommandEncoder, depth: &wgpu::TextureView, size: wgpu::Extent3d) -> wgpu::TextureView {
        let d = &gpu.device;
        let copy = self.depth_copy.get_or_insert_with(|| {
            // Filterable 32-bit float when the device allows it.
            let format = if d.features().contains(wgpu::Features::FLOAT32_FILTERABLE) { wgpu::TextureFormat::R32Float } else { wgpu::TextureFormat::R16Float };
            let layout = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("program depth copy"),
                entries: &[wgpu::BindGroupLayoutEntry { binding: 0, visibility: wgpu::ShaderStages::FRAGMENT, ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Depth, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false }, count: None }],
            });
            let module = d.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("program depth copy"), source: wgpu::ShaderSource::Wgsl(DEPTH_COPY.into()) });
            let pl = d.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("program depth copy"), bind_group_layouts: &[Some(&layout)], immediate_size: 0 });
            let pipeline = d.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                cache: None,
                label: Some("program depth copy"),
                layout: Some(&pl),
                vertex: wgpu::VertexState { module: &module, entry_point: Some("vs"), buffers: &[], compilation_options: Default::default() },
                fragment: Some(wgpu::FragmentState { module: &module, entry_point: Some("fs"), targets: &[Some(format.into())], compilation_options: Default::default() }),
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                multiview_mask: None,
            });
            DepthCopy { pipeline, layout, format, target: None }
        });
        if copy.target.as_ref().is_none_or(|(s, _)| *s != size) {
            let t = d.create_texture(&wgpu::TextureDescriptor {
                label: Some("program reversed depth"),
                size,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: copy.format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            });
            copy.target = Some((size, t.create_view(&Default::default())));
        }
        let target = copy.target.as_ref().expect("target").1.clone();
        let bind = d.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("program depth copy"), layout: &copy.layout, entries: &[wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(depth) }] });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("program reversed depth"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment { view: &target, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store } })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&copy.pipeline);
        pass.set_bind_group(0, &bind, &[]);
        pass.draw(0..3, 0..1);
        drop(pass);
        target
    }

    pub(crate) fn draw_count(&self) -> usize {
        self.frame.len()
    }

    pub(crate) fn has_transparent(&self) -> bool {
        self.frame.iter().any(|(q, _)| *q > 2500)
    }

    /// Whether opaque draws write depth (for the prepass stage).
    pub(crate) fn has_depth(&self) -> bool {
        self.frame.iter().any(|(_, k)| self.instances.get(k).is_some_and(|i| i.depth_pipeline.is_some()))
    }

    /// Record the opaque draws' depth into the prepass depth.
    pub(crate) fn draw_depth<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>) {
        self.record(pass,None, |q, i| (q <= 2500).then_some(i.depth_pipeline).flatten());
    }

    /// Record the opaque (queue ≤ 2500) or transparent draws.
    pub(crate) fn draw<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>, transparent: bool, frame:&'a wgpu::BindGroup) {
        self.record(pass,Some(frame), |q, i| ((q > 2500) == transparent).then_some(i.pipeline));
    }

    fn record<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>, frame:Option<&'a wgpu::BindGroup>, pick: impl Fn(u16, &Instance) -> Option<u64>) {
        for &(queue, key) in &self.frame {
            let Some(i) = self.instances.get(&key) else { continue };
            let Some(pipeline) = pick(queue, i).and_then(|p| self.pipelines.get(&p)) else { continue };
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &i.groups[0], &[]);
            pass.set_bind_group(1, &i.groups[1], &[]);
            if i.package.surface_sun {pass.set_bind_group(2,frame.expect("transparent world shadows"),&[]);}
            for (slot, (buffer, _, _)) in i.package.streams.iter().enumerate() {
                match i.deform.as_ref().and_then(|d| d.outputs.iter().find(|(s, _)| *s == slot).map(|(_, o)| (&d.out, *o))) {
                    Some((out, offset)) => pass.set_vertex_buffer(slot as u32, out.slice(offset..offset + buffer.size())),
                    None => pass.set_vertex_buffer(slot as u32, buffer.slice(..)),
                }
            }
            match &i.package.index {
                Some((buffer, count)) => {
                    pass.set_index_buffer(buffer.slice(..), wgpu::IndexFormat::Uint32);
                    pass.draw_indexed(0..*count, 0, 0..1);
                }
                None => pass.draw(0..i.package.vertex_count, 0..1),
            }
        }
    }
}

fn groups(gpu: &Gpu, package: &Package, buffers: &[((u32, u32), wgpu::Buffer)], views: &HashMap<(u32, u32), wgpu::TextureView>, samplers: &HashMap<(u32, u32), wgpu::Sampler>) -> [wgpu::BindGroup; 2] {
    [0u32, 1].map(|g| {
        let entries: Vec<wgpu::BindGroupEntry<'_>> = package
            .bindings
            .iter()
            .filter(|b| b.slot().0 == g)
            .map(|b| {
                let slot = b.slot();
                let resource = match b {
                    BindingLayout::Uniform { .. } | BindingLayout::Storage { .. } => buffers.iter().find(|(s, _)| *s == slot).expect("program buffer").1.as_entire_binding(),
                    BindingLayout::Texture { .. } => wgpu::BindingResource::TextureView(&views[&slot]),
                    BindingLayout::Sampler { .. } => wgpu::BindingResource::Sampler(&samplers[&slot]),
                };
                wgpu::BindGroupEntry { binding: slot.1, resource }
            })
            .collect();
        gpu.device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("program group"), layout: &package.layouts[g as usize], entries: &entries })
    })
}

/// IEEE binary16 bits of a finite f32 (round to nearest).
fn half_bits(v: f32) -> u16 {
    let b = v.to_bits();
    let sign = ((b >> 16) & 0x8000) as u16;
    let exp = ((b >> 23) & 0xff) as i32 - 127 + 15;
    let mant = b & 0x7f_ffff;
    if exp <= 0 {
        return sign;
    }
    if exp >= 31 {
        return sign | 0x7c00;
    }
    let half = sign | ((exp as u16) << 10) | ((mant >> 13) as u16);
    if mant & 0x1000 != 0 { half + 1 } else { half }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::{Mat4, Vec3, Vec4};

    #[test]
    #[ignore = "requires real GPU; deformed vertex readback"]
    fn blend_shapes_then_skinning_deform_the_drawn_positions() {
        let gpu = pollster::block_on(Gpu::request(&wgpu::Instance::default(), None)).unwrap();
        let temp = tempfile::tempdir().unwrap();
        let mut assets = Assets::new(temp.path()).unwrap();
        assets.register(ClientId(1), "").unwrap();
        // Three vertices; vertex 1 gains +y from blend shape 0, then joint 0
        // translates by +10 x and joint 1 scales by 2.
        let mut bin = Vec::new();
        for p in [[1f32, 0., 0., 1.], [0., 1., 0., 1.], [0., 0., 1., 1.]] {
            bin.extend_from_slice(bytemuck::cast_slice(&p));
        }
        let joints_at = bin.len() as u32;
        for j in [[0u32, 0, 0, 0], [0, 1, 0, 0], [1, 0, 0, 0]] {
            bin.extend_from_slice(bytemuck::cast_slice(&j));
        }
        let weights_at = bin.len() as u32;
        for w in [[1f32, 0., 0., 0.], [0.5, 0.5, 0., 0.], [1., 0., 0., 0.]] {
            bin.extend_from_slice(bytemuck::cast_slice(&w));
        }
        let morph_at = bin.len() as u32;
        bin.extend_from_slice(&1u32.to_le_bytes());
        bin.extend_from_slice(bytemuck::cast_slice(&[0f32, 1., 0., 0., 0., 0., 0., 0., 0.]));
        let package = program::ProgramPackage {
            vertex: "@vertex fn vs_main(@location(0) p: vec4<f32>) -> @builtin(position) vec4<f32> { return p; }".into(),
            fragment: "@fragment fn fs_main() -> @location(0) vec4<f32> { return vec4<f32>(1.0); }".into(),
            streams: vec![program::VertexStream { stride: 16, attributes: vec![program::Attribute { location: 0, format: program::AttributeFormat::Float32x4, offset: 0 }], bytes: [0, 48] }],
            indices: None,
            vertex_count: 3,
            bindings: Vec::new(),
            skin: Some(program::ProgramSkin { positions: 0, normals: None, tangents: None, joints: [joints_at, weights_at], weights: [weights_at, morph_at], morphs: vec![[morph_at, morph_at + 40]] }),
        };
        let path = "__crysirror/test/deform.glb";
        assets.register_generated(ClientId(1), path, program::encode_package(&package, &bin).unwrap()).unwrap();
        let spec = ProgramSpec {
            package: path.into(),
            uniforms: Vec::new(),
            textures: Vec::new(),
            samplers: Vec::new(),
            state: program::ProgramState { blend: None, write_mask: 15, depth_compare: Compare::LessEqual, depth_write: true, cull: Cull::None, depth_bias: 0, depth_bias_slope: 0. },
            queue: 2000,
            skin: Some(program::SkinPose {
                palette: vec![Mat4::from_translation(Vec3::new(10., 0., 0.)).to_cols_array(), Mat4::from_scale(Vec3::splat(2.)).to_cols_array()],
                morphs: vec![(0, 0.5)],
            }),
        };
        let mut r = ProgramRenderer::default();
        r.instance(&gpu, &mut assets, 1, 7, &spec, 1).unwrap();
        r.frame = vec![(2000, 7)];
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        r.deform(&gpu, &mut encoder);
        let out = &r.instances[&7].deform.as_ref().unwrap().out;
        let read = gpu.device.create_buffer(&wgpu::BufferDescriptor { label: None, size: 48, usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ, mapped_at_creation: false });
        encoder.copy_buffer_to_buffer(out, 0, &read, 0, 48);
        gpu.queue.submit([encoder.finish()]);
        read.slice(..).map_async(wgpu::MapMode::Read, |_| {});
        gpu.device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        let data = read.slice(..).get_mapped_range().unwrap();
        let v: &[[f32; 4]] = bytemuck::cast_slice(&data);
        let expected = [Vec4::new(11., 0., 0., 1.), Vec4::new(5., 2.25, 0., 1.), Vec4::new(0., 0., 2., 1.)];
        for (got, want) in v.iter().map(|g| Vec4::from_array(*g)).zip(expected) {
            assert!(got.abs_diff_eq(want, 1e-5), "{got} != {want}");
        }
    }

    #[test]
    fn helper_programs_validate() {
        crate::effect::validate(&crysirror_shaders::sun_shadow_mask(), "sun shadow mask").unwrap();
        crate::effect::validate(super::DEPTH_COPY, "program depth copy").unwrap();
        crate::effect::validate(super::DEFORM, "program deform").unwrap();
    }
}
