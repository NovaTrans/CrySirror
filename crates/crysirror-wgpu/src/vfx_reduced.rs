// SPDX-License-Identifier: MPL-2.0
//! Composite a completed, reduced premultiplied particle layer into HDR.
//! Distinct from generating that layer or selecting an adapter's native buckets:
/// Low colour and low depth must come from the same camera, surface and frame.
pub struct ReducedParticleComposite {
    pipeline: wgpu::RenderPipeline,
}
impl ReducedParticleComposite {
    pub fn new(d: &wgpu::Device, format: wgpu::TextureFormat, samples: u32) -> Self {
        let module = d.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("edge-aware particle resolve"),
            source: wgpu::ShaderSource::Wgsl(crysirror_shaders::wgsl::VFX_COMPOSITE.into()),
        });
        let pipeline = d.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("edge-aware particle resolve"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs"),
                buffers: &[],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs_reduced"),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                    // FP146 material state 0x7200: the original PPU writer sets
                    // RSX COLOR_MASK=0x00010101, preserving scene alpha. Source
                    // coverage still participates in the RGB blend equation.
                    write_mask: wgpu::ColorWrites::RED | wgpu::ColorWrites::GREEN | wgpu::ColorWrites::BLUE,
                })],
                compilation_options: Default::default(),
            }),
            primitive: Default::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState {
                count: samples,
                ..Default::default()
            },
            multiview_mask: None,
            cache: None,
        });
        Self { pipeline }
    }
    pub fn bind(
        &self,
        d: &wgpu::Device,
        rgba: &wgpu::TextureView,
        full_z: &wgpu::TextureView,
        low_z: &wgpu::TextureView,
        edge_fix: f32,
    ) -> anyhow::Result<wgpu::BindGroup> {
        use wgpu::util::DeviceExt;
        anyhow::ensure!(
            edge_fix.is_finite() && edge_fix >= 0.,
            "invalid particle edge constant"
        );
        anyhow::ensure!(
            rgba.texture().size() == low_z.texture().size(),
            "low particle colour/depth extents differ"
        );
        let control = d.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("particle edge fixing"),
            contents: bytemuck::cast_slice(&[edge_fix, 0., 0., 0.]),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        Ok(d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("reduced particle sources"),
            layout: &self.pipeline.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(rgba),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(full_z),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(low_z),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: control.as_entire_binding(),
                },
            ],
        }))
    }
    pub fn draw<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>, sources: &'a wgpu::BindGroup) {
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, sources, &[]);
        pass.draw(0..3, 0..1);
    }
}

/// Writes the nearest of a 2x2 block of single-sample device depths to
/// half-resolution depth. The same view is used for particle depth testing
/// and for looking up T2 in the edge-aware reconstruction.
pub struct HalfParticleDepth {
    pipeline: wgpu::RenderPipeline,
}
impl HalfParticleDepth {
    pub fn new(d: &wgpu::Device) -> Self {
        let module = d.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("nearest-occluder half depth"),
            source: wgpu::ShaderSource::Wgsl(crysirror_shaders::wgsl::VFX_COMPOSITE.into()),
        });
        let pipeline = d.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("nearest-occluder half depth"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs"),
                buffers: &[],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs_half_depth"),
                targets: &[],
                compilation_options: Default::default(),
            }),
            primitive: Default::default(),
            depth_stencil: Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth32Float,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Always),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        });
        Self { pipeline }
    }
    pub fn encode(
        &self,
        d: &wgpu::Device,
        enc: &mut wgpu::CommandEncoder,
        src: &wgpu::TextureView,
        dst: &wgpu::TextureView,
    ) -> anyhow::Result<()> {
        let size = src.texture().size();
        let out = dst.texture().size();
        anyhow::ensure!(
            src.texture().sample_count() == 1
                && dst.texture().sample_count() == 1
                && out.width == size.width.div_ceil(2)
                && out.height == size.height.div_ceil(2),
            "particle half-depth requires single-sample full and ceil-half extents"
        );
        let bind = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("full device depth for particles"),
            layout: &self.pipeline.get_bind_group_layout(0),
            entries: &[wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(src),
            }],
        });
        let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("particle half-depth producer"),
            color_attachments: &[],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: dst,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &bind, &[]);
        pass.draw(0..3, 0..1);
        Ok(())
    }
}
