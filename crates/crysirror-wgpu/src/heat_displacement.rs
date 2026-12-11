// SPDX-License-Identifier: MPL-2.0
//! Consume an independently rendered two-component heat field. Producing the
//! field, selecting its original material, and post-chain scheduling are separate.
pub struct HeatDisplacement(wgpu::RenderPipeline);
impl HeatDisplacement {
    pub fn new(d: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let shader = d.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("heat displacement"),
            source: wgpu::ShaderSource::Wgsl(crysirror_shaders::wgsl::VFX_HEAT_DISPLACEMENT.into()),
        });
        Self(d.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("sample scene at heat-displaced coordinates"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs"),
                buffers: &[],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs"),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: Default::default(),
            }),
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        }))
    }
    pub fn bindings(
        &self,
        d: &wgpu::Device,
        scene: &wgpu::TextureView,
        field: &wgpu::TextureView,
        scene_sampler: &wgpu::Sampler,
        field_sampler: &wgpu::Sampler,
    ) -> wgpu::BindGroup {
        d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("scene and texel-unit displacement field"),
            layout: &self.0.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(scene),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(field),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(scene_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Sampler(field_sampler),
                },
            ],
        })
    }
    pub fn draw<'a>(&'a self, p: &mut wgpu::RenderPass<'a>, b: &'a wgpu::BindGroup) {
        p.set_pipeline(&self.0);
        p.set_bind_group(0, b, &[]);
        p.draw(0..3, 0..1);
    }
}

/// Rasterize the proven billow variant to its independent float field. A
/// caller must supply native scene/draw constants and a cleared quarter view;
/// this module neither invents group membership nor edits ordinary smoke.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct HeatBillowParams {
    pub view_projection: [[f32;4];4],
    pub particle_tint: [f32;4],
    pub particle_ambient: [f32;4],
    pub fog_range: [f32;4],
    pub fog_height: [f32;4],
    pub fog_color: [f32;4],
    pub fog_density: [f32;4],
    pub depth_inverse_projection: [f32;4],
    pub depth_uv: [f32;4],
    pub draw: [f32;4],
}
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct HeatBillowVertex {
    pub world: [f32;3],
    pub uv: [f32;2],
    pub color: [f32;4],
}
pub struct HeatBillow(wgpu::RenderPipeline);
impl HeatBillow {
    pub fn new(d:&wgpu::Device)->Self {
        let shader=d.create_shader_module(wgpu::ShaderModuleDescriptor{
            label:Some("native heat billow field writer"),
            source:wgpu::ShaderSource::Wgsl(crysirror_shaders::wgsl::VFX_HEAT_SOURCE.into()),
        });
        let attrs=wgpu::vertex_attr_array![0=>Float32x3,1=>Float32x2,2=>Float32x4];
        Self(d.create_render_pipeline(&wgpu::RenderPipelineDescriptor{
            label:Some("FP16 billow displacement with particle depth test"),
            layout:None, vertex:wgpu::VertexState{module:&shader,entry_point:Some("vs"),compilation_options:Default::default(),
                buffers:&[Some(wgpu::VertexBufferLayout{array_stride:std::mem::size_of::<HeatBillowVertex>()as u64,step_mode:wgpu::VertexStepMode::Vertex,attributes:&attrs})]},
            fragment:Some(wgpu::FragmentState{module:&shader,entry_point:Some("fs"),compilation_options:Default::default(),
                targets:&[Some(wgpu::ColorTargetState{format:wgpu::TextureFormat::Rgba16Float,blend:Some(wgpu::BlendState::ALPHA_BLENDING),write_mask:wgpu::ColorWrites::ALL})]}),
            primitive:Default::default(), depth_stencil:Some(wgpu::DepthStencilState{
                format:wgpu::TextureFormat::Depth32Float, depth_write_enabled:Some(false),depth_compare:Some(wgpu::CompareFunction::LessEqual),
                stencil:Default::default(),bias:Default::default()}),
            multisample:Default::default(), multiview_mask:None,cache:None,
        }))
    }
    pub fn bindings(&self,d:&wgpu::Device,params:&wgpu::Buffer,t1_color:&wgpu::TextureView,t0_mask:&wgpu::TextureView,t11_depth:&wgpu::TextureView,
                    s1:&wgpu::Sampler,s0:&wgpu::Sampler)->wgpu::BindGroup {
        use wgpu::BindingResource::{Sampler,TextureView};
        let entries=[params.as_entire_binding(),TextureView(t1_color),TextureView(t0_mask),TextureView(t11_depth),Sampler(s1),Sampler(s0)];
        d.create_bind_group(&wgpu::BindGroupDescriptor{label:Some("native heat inputs"),layout:&self.0.get_bind_group_layout(0),
            entries:&std::array::from_fn::<_,6,_>(|i|wgpu::BindGroupEntry{binding:i as u32,resource:entries[i].clone()})})
    }
    pub fn draw<'a>(&'a self,p:&mut wgpu::RenderPass<'a>,g:&'a wgpu::BindGroup,vertices:wgpu::BufferSlice<'a>,count:u32){
        p.set_pipeline(&self.0);p.set_bind_group(0,g,&[]);p.set_vertex_buffer(0,vertices);p.draw(0..count,0..1);
    }
}

/// The colour-as-depth alias of RT73 receives a point copy from the half
/// scene Z. It is not the separate max-of-four image bound at RT74.
pub(crate) struct HeatScene {
    source:HeatBillow, receiver:HeatDisplacement,
    half_depth:crate::vfx_reduced::HalfParticleDepth,
    copy_depth:wgpu::RenderPipeline,
    linear:wgpu::Sampler,
    sizes:[u32;2],
    pub half:wgpu::TextureView, pub quarter:wgpu::TextureView,
    pub field:wgpu::TextureView, pub output:wgpu::TextureView,
}
pub(crate) struct HeatBatch {
    pub vertices:Vec<HeatBillowVertex>,pub textures:[String;2],pub depth_blend:f32,
}
impl HeatScene {
    pub(crate) fn new(d:&wgpu::Device,format:wgpu::TextureFormat,sizes:[u32;2])->Self{
        let half=sizes.map(|n|n.div_ceil(2));let quarter=sizes.map(|n|n.div_ceil(4));
        let texture=|name,s:[u32;2],fmt|d.create_texture(&wgpu::TextureDescriptor{label:Some(name),
            size:wgpu::Extent3d{width:s[0],height:s[1],depth_or_array_layers:1},dimension:wgpu::TextureDimension::D2,
            mip_level_count:1,sample_count:1,format:fmt,view_formats:&[],usage:wgpu::TextureUsages::TEXTURE_BINDING|wgpu::TextureUsages::RENDER_ATTACHMENT|wgpu::TextureUsages::COPY_SRC}).create_view(&Default::default());
        let module=d.create_shader_module(wgpu::ShaderModuleDescriptor{label:Some("point copy of half depth"),source:wgpu::ShaderSource::Wgsl(
            r#"@group(0) @binding(0) var z:texture_depth_2d;
            struct V{@builtin(position) pos:vec4<f32>,@location(0) uv:vec2<f32>}
            @vertex fn vs(@builtin(vertex_index)i:u32)->V{let uv=vec2<f32>(f32((i<<1u)&2u),f32(i&2u));var o:V;o.pos=vec4<f32>(uv*vec2<f32>(2.,-2.)+vec2<f32>(-1.,1.),0.,1.);o.uv=uv;return o;}
            @fragment fn fs(i:V)->@builtin(frag_depth) f32{let s=vec2<i32>(textureDimensions(z));
            return textureLoad(z,clamp(vec2<i32>(floor(i.uv*vec2<f32>(s))),vec2<i32>(0),s-1),0);}"#.into())});
        let copy_depth=d.create_render_pipeline(&wgpu::RenderPipelineDescriptor{label:Some("RT47 depth to RT73"),layout:None,
            vertex:wgpu::VertexState{module:&module,entry_point:Some("vs"),buffers:&[],compilation_options:Default::default()},
            fragment:Some(wgpu::FragmentState{module:&module,entry_point:Some("fs"),targets:&[],compilation_options:Default::default()}),
            primitive:Default::default(),depth_stencil:Some(wgpu::DepthStencilState{format:wgpu::TextureFormat::Depth32Float,depth_write_enabled:Some(true),
            depth_compare:Some(wgpu::CompareFunction::Always),stencil:Default::default(),bias:Default::default()}),
            multisample:Default::default(),multiview_mask:None,cache:None});
        Self{source:HeatBillow::new(d),receiver:HeatDisplacement::new(d,format),half_depth:crate::vfx_reduced::HalfParticleDepth::new(d),copy_depth,
            linear:d.create_sampler(&wgpu::SamplerDescriptor{mag_filter:wgpu::FilterMode::Linear,min_filter:wgpu::FilterMode::Linear,..Default::default()}),
            half:texture("half scene depth for heat",half,wgpu::TextureFormat::Depth32Float),quarter:texture("quarter depth for heat Z-test",quarter,wgpu::TextureFormat::Depth32Float),
            field:texture("quarter float heat offsets",quarter,wgpu::TextureFormat::Rgba16Float),output:texture("HDR scene sampled through heat",sizes,format),sizes}
    }
    pub(crate) fn size(&self)->[u32;2]{self.sizes}
    pub(crate) fn encode<'a>(&self,d:&wgpu::Device,enc:&mut wgpu::CommandEncoder,source:&wgpu::TextureView,depth:&wgpu::TextureView,
                     mut params:HeatBillowParams,items:impl Iterator<Item=(&'a HeatBatch,&'a wgpu::TextureView,&'a wgpu::TextureView)>)->anyhow::Result<wgpu::TextureView>{
        use wgpu::util::DeviceExt;
        self.half_depth.encode(d,enc,depth,&self.half)?;
        let sb=d.create_bind_group(&wgpu::BindGroupDescriptor{label:Some("packed half-depth view"),layout:&self.copy_depth.get_bind_group_layout(0),
            entries:&[wgpu::BindGroupEntry{binding:0,resource:wgpu::BindingResource::TextureView(&self.half)}]});
        let zattach=|view|wgpu::RenderPassDepthStencilAttachment{view,depth_ops:Some(wgpu::Operations{load:wgpu::LoadOp::Clear(1.),store:wgpu::StoreOp::Store}),stencil_ops:None};
        {let mut p=enc.begin_render_pass(&wgpu::RenderPassDescriptor{label:Some("quarter depth point copy"),color_attachments:&[],depth_stencil_attachment:Some(zattach(&self.quarter)),..Default::default()});
            p.set_pipeline(&self.copy_depth);p.set_bind_group(0,&sb,&[]);p.draw(0..3,0..1);}
        let col=|v|Some(wgpu::RenderPassColorAttachment{view:v,depth_slice:None,resolve_target:None,ops:wgpu::Operations{load:wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),store:wgpu::StoreOp::Store}});
        let shade:Vec<_>=items.map(|(item,c,m)|{
            params.draw[1]=item.depth_blend;
            let ub=d.create_buffer_init(&wgpu::util::BufferInitDescriptor{label:Some("forward billow constants"),contents:bytemuck::bytes_of(&params),usage:wgpu::BufferUsages::UNIFORM});
            let bg=self.source.bindings(d,&ub,c,m,depth,&self.linear,&self.linear);
            let vb=d.create_buffer_init(&wgpu::util::BufferInitDescriptor{label:Some("billow quad input"),contents:bytemuck::cast_slice(&item.vertices),usage:wgpu::BufferUsages::VERTEX});
            (bg,vb,item.vertices.len()as u32)
        }).collect();
        {let mut p=enc.begin_render_pass(&wgpu::RenderPassDescriptor{label:Some("write group six to a displacement field"),color_attachments:&[col(&self.field)],
            depth_stencil_attachment:Some(wgpu::RenderPassDepthStencilAttachment{view:&self.quarter,depth_ops:Some(wgpu::Operations{load:wgpu::LoadOp::Load,store:wgpu::StoreOp::Store}),stencil_ops:None}),..Default::default()});
         for(bg,vb,n)in &shade {self.source.draw(&mut p,bg,vb.slice(..),*n);}}
        let bg=self.receiver.bindings(d,source,&self.field,&self.linear,&self.linear);
        {let mut p=enc.begin_render_pass(&wgpu::RenderPassDescriptor{label:Some("warp composed HDR, do not light with heat RGB"),color_attachments:&[col(&self.output)],..Default::default()});
         self.receiver.draw(&mut p,&bg);}
        Ok(self.output.clone())
    }
}
