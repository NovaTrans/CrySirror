// SPDX-License-Identifier: MPL-2.0
//! Authored images/particle frames only. No UE implementation or game assets.
use crysirror_core::state::ClientId;
use crysirror_runtime::assets::Assets;
use crysirror_vfx::{
    BlendMode, EmitterFrame, FacingMode, FrameSnapshot, MeshShape, Particle, RenderSpec,
    SimulationSpace,
};
use crysirror_wgpu::{
    vfx_gpu::GpuParticle,
    vfx_render::{GpuEmitterDraw, VfxRenderer, VfxView},
    Gpu,
};
use glam::{Mat4, Vec3};
use std::{
    path::PathBuf,
    sync::{mpsc, Arc},
    time::Duration,
};
use wgpu::util::DeviceExt;

#[test]
fn vfx_render_and_gpu_sort_sources_are_valid_wgsl() {
    for (name, text) in [
        ("render", crysirror_shaders::wgsl::VFX_RENDER),
        ("composite", crysirror_shaders::wgsl::VFX_COMPOSITE),
        ("sort", crysirror_shaders::wgsl::VFX_SORT),
        ("cull", crysirror_shaders::wgsl::VFX_CULL),
    ] {
        let module = naga::front::wgsl::parse_str(text)
            .unwrap_or_else(|e| panic!("{name}: {}", e.emit_to_string(text)));
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        )
        .validate(&module)
        .unwrap_or_else(|e| panic!("{name}: {e:?}"));
    }
}
fn gpu() -> Arc<Gpu> {
    Arc::new(
        pollster::block_on(Gpu::request(&wgpu::Instance::default(), None))
            .expect("explicit VFX GPU test needs an adapter"),
    )
}
fn frame_view() -> VfxView {
    let camera = Vec3::new(0., 0., 3.);
    let view = Mat4::look_at_rh(camera, Vec3::ZERO, Vec3::Y);
    VfxView {
        view_projection: Mat4::orthographic_rh(-1., 1., -1., 1., 0.1, 10.) * view,
        view,
        camera,
        viewport: [128, 128],
        ..Default::default()
    }
}
fn particle(id: u64, position: [f32; 3], color: [f32; 4]) -> Particle {
    Particle {
        id,
        position,
        previous_position: position,
        velocity: [0.; 3],
        age: 0.75,
        lifetime: 1.,
        color,
        size: [0.5; 2],
        rotation: 0.,
        ribbon_id: 0,
    }
}
fn sprite(
    texture: Option<String>,
    columns: u32,
    frames: u32,
    soft_distance: f32,
    blend: BlendMode,
) -> RenderSpec {
    RenderSpec::Sprite {
        texture,
        columns,
        rows: 1,
        frames,
        fps: 0.,
        soft_distance,
        triplanar_coverage: None,
        blend,
        facing: FacingMode::Camera,
    }
}
fn emitter(id: u64, render: RenderSpec, particles: Vec<Particle>) -> EmitterFrame {
    EmitterFrame {
        draw_stage: Default::default(), root_priority:None,
        screen:None,screen_uvs:None,
        system_key: 1,
        key: id,
        client: 1,
        emitter_id: id.to_string(),
        transform: Mat4::IDENTITY.to_cols_array_2d(),
        space: SimulationSpace::World,
        render,
        particles: Arc::from(particles),
    }
}
fn texture(
    g: &Gpu,
    label: &str,
    format: wgpu::TextureFormat,
    usage: wgpu::TextureUsages,
) -> wgpu::Texture {
    g.device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: 128,
            height: 128,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage,
        view_formats: &[],
    })
}
fn depth_clear(encoder: &mut wgpu::CommandEncoder, view: &wgpu::TextureView, value: f32) {
    let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("VFX test opaque depth"),
        color_attachments: &[],
        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
            view,
            depth_ops: Some(wgpu::Operations {
                load: wgpu::LoadOp::Clear(value),
                store: wgpu::StoreOp::Store,
            }),
            stencil_ops: None,
        }),
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    });
}
fn read(g: &Gpu, mut encoder: wgpu::CommandEncoder, target: &wgpu::Texture) -> image::RgbaImage {
    let buffer = g.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("VFX explicit test readback"),
        size: 128 * 128 * 4,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture: target,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(128 * 4),
                rows_per_image: Some(128),
            },
        },
        wgpu::Extent3d {
            width: 128,
            height: 128,
            depth_or_array_layers: 1,
        },
    );
    let submission = g.queue.submit(Some(encoder.finish()));
    let (tx, rx) = mpsc::channel();
    buffer.slice(..).map_async(wgpu::MapMode::Read, move |r| {
        let _ = tx.send(r);
    });
    g.device
        .poll(wgpu::PollType::Wait {
            submission_index: Some(submission),
            timeout: Some(Duration::from_secs(20)),
        })
        .expect("bounded GPU test completion");
    rx.recv_timeout(Duration::from_secs(5)).unwrap().unwrap();
    let pixels = buffer.slice(..).get_mapped_range().unwrap().to_vec();
    buffer.unmap();
    image::RgbaImage::from_raw(128, 128, pixels).unwrap()
}
fn draw(
    encoder: &mut wgpu::CommandEncoder,
    renderer: &VfxRenderer,
    target: &wgpu::TextureView,
    depth: &wgpu::TextureView,
) {
    draw_over(encoder, renderer, target, depth, wgpu::Color::BLACK);
}
fn draw_over(
    encoder: &mut wgpu::CommandEncoder,
    renderer: &VfxRenderer,
    target: &wgpu::TextureView,
    depth: &wgpu::TextureView,
    background: wgpu::Color,
) {
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("VFX test draw"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: target,
            resolve_target: None,
            depth_slice: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(background),
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
            view: depth,
            depth_ops: Some(wgpu::Operations {
                load: wgpu::LoadOp::Clear(1.),
                store: wgpu::StoreOp::Store,
            }),
            stencil_ops: None,
        }),
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    });
    renderer.draw(&mut pass);
}
fn artifacts() -> PathBuf {
    let root =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/verification/vfx-render");
    std::fs::create_dir_all(&root).unwrap();
    root
}

#[test]
#[ignore = "requires a real GPU; verifies masked additive radiance without background cover"]
fn triplanar_mask_modulates_emission_instead_of_extinguishing_background() {
    let g = gpu();
    let temp = tempfile::tempdir().unwrap();
    for (name, alpha) in [("white.png", 255), ("coverage.png", 128)] {
        image::RgbaImage::from_pixel(2, 2, image::Rgba([255, 255, 255, alpha])).save(temp.path().join(name)).unwrap();
    }
    let mut assets = Assets::new(temp.path()).unwrap();
    assets.register(ClientId(1), "").unwrap();
    let mut render = sprite(Some("white.png".into()), 1, 1, 0., BlendMode::Additive);
    if let RenderSpec::Sprite { triplanar_coverage, .. } = &mut render {
        *triplanar_coverage = Some(crysirror_vfx::SpriteCoverage::Triplanar(crysirror_vfx::TriplanarCoverage { texture: "coverage.png".into(), scale: 0.35, scroll: [0., 0.075, 0.] }));
    }
    let frame = FrameSnapshot { emitters: vec![emitter(1, render, vec![
        particle(1, [0.; 3], [0.25, 0., 0., 0.5]),
        particle(2, [0.; 3], [0., 0.25, 0., 0.5]),
    ])], ..Default::default() };
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let target = texture(&g, "masked emission", format, wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC);
    let depth = texture(&g, "masked emission depth", wgpu::TextureFormat::Depth32Float, wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING).create_view(&Default::default());
    let attachment = texture(&g, "masked emission z attachment", wgpu::TextureFormat::Depth32Float, wgpu::TextureUsages::RENDER_ATTACHMENT).create_view(&Default::default());
    let mut renderer = VfxRenderer::new(&g.device, format, 1).unwrap();
    renderer.begin_frame(&frame_view(), 1).unwrap();
    renderer.prepare_cpu(&g, &frame, &mut assets, &depth).unwrap();
    renderer.finish_frame();
    let mut encoder = g.device.create_command_encoder(&Default::default());
    depth_clear(&mut encoder, &depth, 1.);
    draw_over(&mut encoder, &renderer, &target.create_view(&Default::default()), &attachment, wgpu::Color::BLUE);
    let out = read(&g, encoder, &target);
    let center = out.get_pixel(64, 64).0;
    // Each emitter adds .25 * .5 vertex opacity * (128/255) world mask.
    assert!(center[0].abs_diff(16) <= 1 && center[1].abs_diff(16) <= 1, "masked radiance: {center:?}");
    assert_eq!(&center[2..], &[255, 255], "neither background blue nor coverage may be lost");
}

#[test]
#[ignore = "requires a real GPU; verifies the particle accumulation and composite passes"]
fn overlapping_particles_composite_one_coverage_layer() {
    let g = gpu();
    let temp = tempfile::tempdir().unwrap();
    for (name, alpha) in [("white.png", 255), ("coverage.png", 128)] {
        image::RgbaImage::from_pixel(2, 2, image::Rgba([255, 255, 255, alpha])).save(temp.path().join(name)).unwrap();
    }
    let mut assets = Assets::new(temp.path()).unwrap();
    assets.register(ClientId(1), "").unwrap();
    let mut render = sprite(Some("white.png".into()), 1, 1, 0., BlendMode::AdditiveCoverageLayer);
    if let RenderSpec::Sprite { triplanar_coverage, .. } = &mut render {
        *triplanar_coverage = Some(crysirror_vfx::SpriteCoverage::Triplanar(crysirror_vfx::TriplanarCoverage { texture: "coverage.png".into(), scale: 0.35, scroll: [0., 0.075, 0.] }));
    }
    let frame = FrameSnapshot { emitters: vec![emitter(1, render, vec![
        particle(1, [0.; 3], [0.25, 0., 0., 0.5]),
        particle(2, [0.; 3], [0., 0.25, 0., 0.5]),
    ])], ..Default::default() };
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let target = texture(&g, "layer output", format, wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC);
    let depth = texture(&g, "layer depth", wgpu::TextureFormat::Depth32Float, wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING);
    let depth = depth.create_view(&Default::default());
    let mut renderer = VfxRenderer::new(&g.device, format, 1).unwrap();
    renderer.begin_frame(&frame_view(), 1).unwrap();
    renderer.prepare_cpu(&g, &frame, &mut assets, &depth).unwrap();
    renderer.finish_frame();
    let mut encoder = g.device.create_command_encoder(&Default::default());
    depth_clear(&mut encoder, &depth, 1.);
    renderer.render_coverage_layer(&g.device, &mut encoder, &depth);
    draw_over(&mut encoder, &renderer, &target.create_view(&Default::default()), &depth, wgpu::Color::BLUE);
    let out = read(&g, encoder, &target);
    let center = out.get_pixel(64, 64).0;
    assert!(center[0].abs_diff(64) <= 1 && center[1].abs_diff(64) <= 1 && center[2].abs_diff(127) <= 1, "two emitting colours, half remaining scene colour: {center:?}");
    assert_eq!(out.get_pixel(4, 4).0, [0, 0, 255, 255]);
}

#[test]
#[ignore = "requires a real GPU; actual texture/mesh/ribbon pixels"]
fn texture_flipbook_mesh_and_ribbon_are_distinct_renderers() {
    let g = gpu();
    let temp = tempfile::tempdir().unwrap();
    let mut image = image::RgbaImage::new(8, 4);
    for (x, _, p) in image.enumerate_pixels_mut() {
        *p = image::Rgba(if x < 4 {
            [255, 0, 0, 255]
        } else {
            [0, 255, 0, 255]
        });
    }
    image.save(temp.path().join("sheet.png")).unwrap();
    let mut assets = Assets::new(temp.path()).unwrap();
    assets.register(ClientId(1), "").unwrap();
    let mut sheet = sprite(Some("sheet.png".into()), 2, 2, 0., BlendMode::AdditiveColor);
    if let RenderSpec::Sprite { facing, .. } = &mut sheet {
        *facing = FacingMode::Local;
    }
    let mut card = emitter(1, sheet, vec![Particle {
        size: [0.8, 0.2],
        rotation: 3. * std::f32::consts::FRAC_PI_4,
        ..particle(1, [-0.5, 0.3, 0.], [1., 1., 1., 0.])
    }]);
    card.transform = Mat4::from_rotation_z(-std::f32::consts::FRAC_PI_4).to_cols_array_2d();
    let frame = FrameSnapshot {
        emitters: vec![
            card,
            emitter(
                2,
                RenderSpec::Mesh {
                    mesh: MeshShape::Cube,
                    texture: None,
                    blend: BlendMode::Alpha,
                },
                vec![particle(2, [0.5, 0.3, 0.], [1., 0.2, 0., 1.])],
            ),
            emitter(
                3,
                RenderSpec::Ribbon {
                    width: 0.14,
                    texture: None,
                    uv_scale: 1.,
                    max_segments: 16,
                    blend: BlendMode::Alpha,
                },
                vec![
                    particle(3, [-0.65, -0.5, 0.], [0., 0., 1., 1.]),
                    particle(4, [0.65, -0.5, 0.], [0., 0., 1., 1.]),
                ],
            ),
        ],
        ..Default::default()
    };
    let target = texture(
        &g,
        "VFX color",
        wgpu::TextureFormat::Rgba8Unorm,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
    );
    let depth = texture(
        &g,
        "VFX output depth",
        wgpu::TextureFormat::Depth32Float,
        wgpu::TextureUsages::RENDER_ATTACHMENT,
    );
    let opaque = texture(
        &g,
        "VFX scene depth",
        wgpu::TextureFormat::Depth32Float,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
    );
    let mut renderer = VfxRenderer::new(&g.device, wgpu::TextureFormat::Rgba8Unorm, 1).unwrap();
    renderer.begin_frame(&frame_view(), 1).unwrap();
    renderer
        .prepare_cpu(
            &g,
            &frame,
            &mut assets,
            &opaque.create_view(&Default::default()),
        )
        .unwrap();
    renderer.finish_frame();
    assert_eq!(renderer.stats().sprite_batches, 1);
    assert_eq!(renderer.stats().mesh_batches, 1);
    assert_eq!(renderer.stats().ribbon_segments, 1);
    let mut encoder = g.device.create_command_encoder(&Default::default());
    depth_clear(&mut encoder, &opaque.create_view(&Default::default()), 1.);
    draw(
        &mut encoder,
        &renderer,
        &target.create_view(&Default::default()),
        &depth.create_view(&Default::default()),
    );
    let image = read(&g, encoder, &target);
    image
        .save(artifacts().join("sprite-mesh-ribbon.png"))
        .unwrap();
    let green = image
        .pixels()
        .filter(|p| p[1] > 180 && p[0] < 60 && p[2] < 60)
        .count();
    let orange = image
        .pixels()
        .filter(|p| p[0] > 180 && p[1] > 20 && p[1] < 100 && p[2] < 30)
        .count();
    let blue = image
        .pixels()
        .filter(|p| p[2] > 180 && p[0] < 30 && p[1] < 30)
        .count();
    assert!(green>300&&orange>300&&blue>400,"real flipbook, mesh and continuous ribbon pixels: green={green} orange={orange} blue={blue}");
    // Independent RGB addition emits the green frame even with zero
    // coverage. Its long axis turns upright around (32, 45).
    assert!(image.get_pixel(32, 62)[1] > 180);
    assert!(image.get_pixel(50, 45)[1] < 60);
}

#[test]
#[ignore = "requires a real GPU; verifies depth-intersection fade"]
fn soft_particle_uses_prepass_depth_in_world_units() {
    let g = gpu();
    let temp = tempfile::tempdir().unwrap();
    let mut assets = Assets::new(temp.path()).unwrap();
    assets.register(ClientId(1), "").unwrap();
    let view = frame_view();
    let world_depth = view.view_projection * Vec3::ZERO.extend(1.);
    let depth_value = world_depth.z / world_depth.w;
    let mut values = vec![];
    for soft in [0., 0.5] {
        let frame = FrameSnapshot {
            emitters: vec![emitter(
                1,
                sprite(None, 1, 1, soft, BlendMode::Alpha),
                vec![particle(1, [0., 0., 0.02], [1., 0., 0., 1.])],
            )],
            ..Default::default()
        };
        let target = texture(
            &g,
            "soft particle color",
            wgpu::TextureFormat::Rgba8Unorm,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        );
        let output_depth = texture(
            &g,
            "soft particle render depth",
            wgpu::TextureFormat::Depth32Float,
            wgpu::TextureUsages::RENDER_ATTACHMENT,
        );
        let pre = texture(
            &g,
            "soft particle predepth",
            wgpu::TextureFormat::Depth32Float,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        );
        let mut renderer = VfxRenderer::new(&g.device, wgpu::TextureFormat::Rgba8Unorm, 1).unwrap();
        renderer.begin_frame(&view, 1).unwrap();
        renderer
            .prepare_cpu(
                &g,
                &frame,
                &mut assets,
                &pre.create_view(&Default::default()),
            )
            .unwrap();
        renderer.finish_frame();
        let mut encoder = g.device.create_command_encoder(&Default::default());
        depth_clear(
            &mut encoder,
            &pre.create_view(&Default::default()),
            depth_value,
        );
        draw(
            &mut encoder,
            &renderer,
            &target.create_view(&Default::default()),
            &output_depth.create_view(&Default::default()),
        );
        let image = read(&g, encoder, &target);
        image
            .save(artifacts().join(format!("soft-{soft}.png")))
            .unwrap();
        values.push(image.get_pixel(64, 64)[0]);
    }
    assert!(
        values[0] > 220 && values[1] < values[0] / 4,
        "intersection fade must affect real coverage: {values:?}"
    );
}

#[test]
#[ignore = "requires real GPU compute/indirect rendering; no CPU live-count readback"]
fn gpu_resident_alpha_particles_sort_per_view_before_indirect_draw() {
    let g = gpu();
    let temp = tempfile::tempdir().unwrap();
    let mut assets = Assets::new(temp.path()).unwrap();
    assets.register(ClientId(1), "").unwrap();
    let p = |z: f32, color: [f32; 4], id: u32| GpuParticle {
        position_age: [0., 0., z, 0.25],
        velocity_lifetime: [0., 0., 0., 1.],
        previous_position_rotation: [0., 0., z, 0.],
        color,
        size: [0.8, 0.8, 0., 0.],
        metadata: [id, 0, 0, 1],
    };
    // Near blue intentionally precedes far red in source order.
    let particles = g
        .device
        .create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("resident test particle state"),
            contents: bytemuck::cast_slice(&[
                p(0.2, [0., 0., 1., 0.5], 1),
                p(0., [1., 0., 0., 0.5], 2),
            ]),
            usage: wgpu::BufferUsages::STORAGE,
        });
    let indices = g
        .device
        .create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("resident test alive list"),
            contents: bytemuck::cast_slice(&[0u32, 1]),
            usage: wgpu::BufferUsages::STORAGE,
        });
    let indirect = g
        .device
        .create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("resident test draw args"),
            contents: bytemuck::cast_slice(&[6u32, 2, 0, 0]),
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::INDIRECT,
        });
    let metadata = emitter(1, sprite(None, 1, 1, 0., BlendMode::Alpha), vec![]);
    let input = GpuEmitterDraw {
        emitter: &metadata,
        particles: &particles,
        indices: &indices,
        indirect: &indirect,
        capacity: 2,
    };
    let target = texture(
        &g,
        "GPU alpha color",
        wgpu::TextureFormat::Rgba8Unorm,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
    );
    let depth = texture(
        &g,
        "GPU alpha output depth",
        wgpu::TextureFormat::Depth32Float,
        wgpu::TextureUsages::RENDER_ATTACHMENT,
    );
    let pre = texture(
        &g,
        "GPU alpha predepth",
        wgpu::TextureFormat::Depth32Float,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
    );
    let mut renderer = VfxRenderer::new(&g.device, wgpu::TextureFormat::Rgba8Unorm, 1).unwrap();
    renderer.begin_frame(&frame_view(), 1).unwrap();
    let mut encoder = g.device.create_command_encoder(&Default::default());
    depth_clear(&mut encoder, &pre.create_view(&Default::default()), 1.);
    renderer
        .prepare_gpu(
            &g,
            &mut encoder,
            &[input],
            &mut assets,
            &pre.create_view(&Default::default()),
        )
        .unwrap();
    renderer.finish_frame();
    assert_eq!(renderer.stats().gpu_live_particles, None);
    assert_eq!(renderer.stats().gpu_sorted_emitters, 1);
    draw(
        &mut encoder,
        &renderer,
        &target.create_view(&Default::default()),
        &depth.create_view(&Default::default()),
    );
    let image = read(&g, encoder, &target);
    image
        .save(artifacts().join("gpu-alpha-sorted.png"))
        .unwrap();
    let center = image.get_pixel(64, 64).0;
    assert!(
        center[2] > 110 && u32::from(center[2]) > u32::from(center[0]) * 17 / 10,
        "near blue must composite over far red after GPU sorting: {center:?}"
    );
}

#[test]
#[ignore = "requires a real GPU"]
fn authored_world_particle_layers_split_births_and_keep_foreground_last() {
    use crysirror_vfx::ParticleDrawStage::*;
    let g = gpu();
    let temp = tempfile::tempdir().unwrap();
    let mut assets=Assets::new(temp.path()).unwrap(); assets.register(ClientId(1),"").unwrap();
    let format=wgpu::TextureFormat::Rgba8Unorm;
    let target=texture(&g,"particle stages",format,wgpu::TextureUsages::RENDER_ATTACHMENT|wgpu::TextureUsages::COPY_SRC);
    let depth=texture(&g,"depth",wgpu::TextureFormat::Depth32Float,wgpu::TextureUsages::RENDER_ATTACHMENT|wgpu::TextureUsages::TEXTURE_BINDING);
    let depth=depth.create_view(&Default::default());
    let sampled=texture(&g,"sampled prepass",wgpu::TextureFormat::Depth32Float,wgpu::TextureUsages::RENDER_ATTACHMENT|wgpu::TextureUsages::TEXTURE_BINDING).create_view(&Default::default());
    let mut r=VfxRenderer::new(&g.device,format,1).unwrap();
    let nearest=particle(1,[0.,0.,1.],[0.,0.,1.,1.]);
    let middle=particle(2,[0.,0.,0.],[0.,1.,0.,1.]);
    let far=particle(3,[0.,0.,-2.],[1.,0.,0.,1.]);
    let mut depth_layers=emitter(1,sprite(None,1,1,0.,BlendMode::Alpha),vec![nearest,far,middle]);
    depth_layers.draw_stage=Distance;
    let mut additive=emitter(2,sprite(None,1,1,0.,BlendMode::Additive),vec![particle(4,[0.;3],[1.,0.,0.,1.])]);
    let mut view=frame_view();view.particle_layer_distances=Some([2.5,4.]);
    for (phase,background) in [(Background,true),(Foreground,false)] {
        additive.draw_stage=phase;
        let frame=FrameSnapshot{emitters:vec![depth_layers.clone(),additive.clone()],..Default::default()};
        r.begin_frame(&view,1).unwrap();r.prepare_cpu(&g,&frame,&mut assets,&sampled).unwrap();r.finish_frame();
        assert_eq!(r.stats().ordered_draw_batches,if background{[1,1,1,1,0]}else{[0,1,1,1,1]});
        let mut enc=g.device.create_command_encoder(&Default::default());depth_clear(&mut enc,&depth,1.);depth_clear(&mut enc,&sampled,1.);
        draw(&mut enc,&r,&target.create_view(&Default::default()),&depth);
        let out=read(&g,enc,&target);let pix=out.get_pixel(64,64).0;
        assert!(pix[2]>250 && pix[1]<2 && if background{pix[0]<2}else{pix[0]>250},"{phase:?}: {pix:?}");
        assert_eq!(out.get_pixel(4,4).0,[0,0,0,255]);
    }
}

#[test]
#[ignore = "requires a real GPU"]
fn reduced_particle_resolve_preserves_background_and_selects_depth_neighbour() {
    use crysirror_wgpu::vfx_reduced::ReducedParticleComposite;
    let g=gpu();let d=&g.device;let fmt=wgpu::TextureFormat::Rgba8Unorm;
    let rt=texture(&g,"main",fmt,wgpu::TextureUsages::RENDER_ATTACHMENT|wgpu::TextureUsages::COPY_SRC);
    let extent=wgpu::Extent3d{width:64,height:64,depth_or_array_layers:1};
    let make=|label,format,usage|d.create_texture(&wgpu::TextureDescriptor{label:Some(label),size:extent,mip_level_count:1,sample_count:1,dimension:wgpu::TextureDimension::D2,format,usage,view_formats:&[]});
    let low=make("premult sprite layer",fmt,wgpu::TextureUsages::TEXTURE_BINDING|wgpu::TextureUsages::COPY_DST);
    let bytes=(0..64*64).flat_map(|i|if i%64<32{[64,0,0,128]}else{[0,0,64,128]}).collect::<Vec<u8>>();
    g.queue.write_texture(low.as_image_copy(),&bytes,wgpu::TexelCopyBufferLayout{offset:0,bytes_per_row:Some(256),rows_per_image:None},extent);
    let z_usage=wgpu::TextureUsages::TEXTURE_BINDING|wgpu::TextureUsages::RENDER_ATTACHMENT;
    let full_z=texture(&g,"linearized device range",wgpu::TextureFormat::Depth32Float,z_usage).create_view(&Default::default());
    let low_z=make("reduced depth",wgpu::TextureFormat::Depth32Float,z_usage).create_view(&Default::default());
    let zshader=d.create_shader_module(wgpu::ShaderModuleDescriptor{label:None,source:wgpu::ShaderSource::Wgsl(
      "@vertex fn vs(@builtin(vertex_index) i:u32)->@builtin(position) vec4<f32>{let p=vec2<f32>(f32((i<<1u)&2u),f32(i&2u));return vec4<f32>(p*2.-1.,0.,1.);}@fragment fn fs(@builtin(position)p:vec4<f32>)->@builtin(frag_depth) f32{return select(0.2,0.8,p.x>=32.);}

// Two controls evaluated on the installed original FP146. Source z is D24
// 8388608. Across one near-tie or the edge threshold H4/H2 round before
// comparing: native selects red -X in both, but f32 selects blue or bilinear.
@fragment fn tie(@builtin(position)p:vec4<f32>)->@builtin(frag_depth) f32{
    let x=u32(p.x);let n=select(select(1342177u,486539u,x==33u),486540u,x==31u);
    return f32(8388608u+n)/16777215.;
}
@fragment fn boundary(@builtin(position)p:vec4<f32>)->@builtin(frag_depth) f32{
    let n=select(2u,838860u,u32(p.x)==33u);return f32(8388608u+n)/16777215.;
}".into())});
    let make_z=|entry:&str|d.create_render_pipeline(&wgpu::RenderPipelineDescriptor{label:None,layout:None,vertex:wgpu::VertexState{module:&zshader,entry_point:Some("vs"),buffers:&[],compilation_options:Default::default()},
      fragment:Some(wgpu::FragmentState{module:&zshader,entry_point:Some(entry),targets:&[],compilation_options:Default::default()}),primitive:Default::default(),
      depth_stencil:Some(wgpu::DepthStencilState{format:wgpu::TextureFormat::Depth32Float,depth_write_enabled:Some(true),depth_compare:Some(wgpu::CompareFunction::Always),stencil:Default::default(),bias:Default::default()}),
      multisample:Default::default(),multiview_mask:None,cache:None});
    let resolve=ReducedParticleComposite::new(d,fmt,1);
    let bind=resolve.bind(d,&low.create_view(&Default::default()),&full_z,&low_z,0.1).unwrap();
    let view=rt.create_view(&Default::default());
    for (entry,base,point_expected) in [(Some("fs"),0.2,true),(None,0.2,false),(Some("tie"),8388608./16777215.,true),(Some("boundary"),8388608./16777215.,true)]{
        let wp=entry.map(make_z);
        let mut enc=d.create_command_encoder(&Default::default());depth_clear(&mut enc,&full_z,base);depth_clear(&mut enc,&low_z,base);
        if let Some(wp)=&wp {let mut p=enc.begin_render_pass(&wgpu::RenderPassDescriptor{label:None,color_attachments:&[],depth_stencil_attachment:Some(wgpu::RenderPassDepthStencilAttachment{view:&low_z,depth_ops:Some(wgpu::Operations{load:wgpu::LoadOp::Load,store:wgpu::StoreOp::Store}),stencil_ops:None}),timestamp_writes:None,occlusion_query_set:None,multiview_mask:None});p.set_pipeline(wp);p.draw(0..3,0..1);}
        {let mut p=enc.begin_render_pass(&wgpu::RenderPassDescriptor{label:None,color_attachments:&[Some(wgpu::RenderPassColorAttachment{view:&view,resolve_target:None,depth_slice:None,ops:wgpu::Operations{load:wgpu::LoadOp::Clear(wgpu::Color { r:0.,g:1.,b:0.,a:0.25 }),store:wgpu::StoreOp::Store}})],depth_stencil_attachment:None,timestamp_writes:None,occlusion_query_set:None,multiview_mask:None});resolve.draw(&mut p,&bind);}
        let out=read(&g,enc,&rt);let x=out.get_pixel(64,64).0;
        assert_eq!(x[3],64,"FP146 writes RGB only; preserve the full-resolution destination alpha: {x:?}");
        assert!(x[1].abs_diff(127)<=1,"native remaining background coverage: {x:?}");
        if point_expected {assert!(x[0].abs_diff(64)<=1 && x[2]<=1,"closest-depth native -X in {entry:?}: {x:?}");}
        else{assert!(x[0].abs_diff(16)<=1&&x[2].abs_diff(48)<=1,"coplanar: bilinear rather than detached edge: {x:?}");}
    }
}

#[test]
fn half_particle_depth_keeps_nearest_silhouette_and_odd_viewport_edge() {
    let g=gpu();let d=&g.device;
    let make=|w,h| d.create_texture(&wgpu::TextureDescriptor {
        label:None,size:wgpu::Extent3d{width:w,height:h,depth_or_array_layers:1},
        mip_level_count:1,sample_count:1,dimension:wgpu::TextureDimension::D2,
        format:wgpu::TextureFormat::Depth32Float,usage:wgpu::TextureUsages::RENDER_ATTACHMENT|wgpu::TextureUsages::TEXTURE_BINDING|wgpu::TextureUsages::COPY_SRC,view_formats:&[],
    });
    let a=make(7,5);let b=make(4,3);let av=a.create_view(&Default::default());let bv=b.create_view(&Default::default());
    let s=d.create_shader_module(wgpu::ShaderModuleDescriptor{label:None,source:wgpu::ShaderSource::Wgsl(
        "@vertex fn vs(@builtin(vertex_index) i:u32)->@builtin(position) vec4<f32>{let p=vec2<f32>(f32((i<<1u)&2u),f32(i&2u));return vec4<f32>(p*2.-1.,0.,1.);}@fragment fn fs(@builtin(position)p:vec4<f32>)->@builtin(frag_depth) f32{let x=u32(p.x);let y=u32(p.y);return f32((13*x + 7*y) % 41u + 1u)/48.;}".into())});
    let w=d.create_render_pipeline(&wgpu::RenderPipelineDescriptor{label:None,layout:None,
        vertex:wgpu::VertexState{module:&s,entry_point:Some("vs"),buffers:&[],compilation_options:Default::default()},
        fragment:Some(wgpu::FragmentState{module:&s,entry_point:Some("fs"),targets:&[],compilation_options:Default::default()}),primitive:Default::default(),
        depth_stencil:Some(wgpu::DepthStencilState{format:wgpu::TextureFormat::Depth32Float,depth_write_enabled:Some(true),depth_compare:Some(wgpu::CompareFunction::Always),stencil:Default::default(),bias:Default::default()}),multisample:Default::default(),multiview_mask:None,cache:None});
    let mut enc=d.create_command_encoder(&Default::default());
    {let mut p=enc.begin_render_pass(&wgpu::RenderPassDescriptor{label:None,color_attachments:&[],depth_stencil_attachment:Some(wgpu::RenderPassDepthStencilAttachment{view:&av,depth_ops:Some(wgpu::Operations{load:wgpu::LoadOp::Clear(1.),store:wgpu::StoreOp::Store}),stencil_ops:None}),timestamp_writes:None,occlusion_query_set:None,multiview_mask:None});p.set_pipeline(&w);p.draw(0..3,0..1);}
    let h=crysirror_wgpu::vfx_reduced::HalfParticleDepth::new(d);
    h.encode(d,&mut enc,&av,&bv).unwrap();
    let out=d.create_buffer(&wgpu::BufferDescriptor{label:None,size:256*3,usage:wgpu::BufferUsages::MAP_READ|wgpu::BufferUsages::COPY_DST,mapped_at_creation:false});
    enc.copy_texture_to_buffer(wgpu::TexelCopyTextureInfo{texture:&b,mip_level:0,origin:wgpu::Origin3d::ZERO,aspect:wgpu::TextureAspect::DepthOnly},wgpu::TexelCopyBufferInfo{buffer:&out,layout:wgpu::TexelCopyBufferLayout{offset:0,bytes_per_row:Some(256),rows_per_image:None}},b.size());
    let ix=g.queue.submit([enc.finish()]);let (tx,rx)=mpsc::channel();out.slice(..).map_async(wgpu::MapMode::Read,move|v|tx.send(v).unwrap());d.poll(wgpu::PollType::Wait{submission_index:Some(ix),timeout:None}).unwrap();rx.recv().unwrap().unwrap();
    let bytes=out.slice(..).get_mapped_range().unwrap();for y in 0..3usize{for x in 0..4usize{let i=256*y+4*x;let z=f32::from_ne_bytes(bytes[i..i+4].try_into().unwrap());
        let exp=(0..4usize).map(|k|{let xx=(2*x+(k&1)).min(6);let yy=(2*y+(k>>1)).min(4);((13*xx+7*yy)%41+1) as f32/48.}).fold(1.,f32::min);
        assert!((z-exp).abs()<1e-6,"{x} {y}: {z} != {exp}");}}
}

#[test]
fn retail_heat_field_displaces_scene_by_full_resolution_texels_not_radiance() {
    use crysirror_wgpu::heat_displacement::HeatDisplacement;
    let g=gpu();let d=&g.device;let fmt=wgpu::TextureFormat::Rgba8Unorm;
    let usage=wgpu::TextureUsages::TEXTURE_BINDING|wgpu::TextureUsages::COPY_DST;
    let scene=texture(&g,"colored coordinate source",fmt,usage);
    let output=texture(&g,"displaced scene",fmt,wgpu::TextureUsages::RENDER_ATTACHMENT|wgpu::TextureUsages::COPY_SRC);
    let field=d.create_texture(&wgpu::TextureDescriptor{label:Some("quarter-scale RG pixel offset"),size:wgpu::Extent3d{width:32,height:32,depth_or_array_layers:1},mip_level_count:1,sample_count:1,dimension:wgpu::TextureDimension::D2,format:wgpu::TextureFormat::Rgba16Float,usage,view_formats:&[]});
    let color=|x:u8,y:u8|[x,y,x^y,255];
    let data=(0..128u8).flat_map(|y|(0..128u8).flat_map(move|x|color(x,y))).collect::<Vec<_>>();
    let write=|tex:&wgpu::Texture,bytes:&[u8],row|g.queue.write_texture(tex.as_image_copy(),bytes,wgpu::TexelCopyBufferLayout{offset:0,bytes_per_row:Some(row),rows_per_image:None},tex.size());
    write(&scene,&data,512);
    // IEEE half words: +2, -3 and +1. Blue and alpha alternate on purpose:
    // neither is an emissive color, a sign bit nor a strength multiplier.
    let values=(0..1024).flat_map(|i|if i%32<8{[0u16,0,0x3c00,0]}else if i%32<16{[0x4000,0xc200,0x3c00,0]}else if i%32<24{[0x4000,0xc200,0,0x3c00]}else{[0xc200,0x3c00,0,0]}).collect::<Vec<_>>();
    write(&field,bytemuck::cast_slice(&values),256);
    let pipe=HeatDisplacement::new(d,fmt);let sampler=d.create_sampler(&Default::default());let group=pipe.bindings(d,&scene.create_view(&Default::default()),&field.create_view(&Default::default()),&sampler,&sampler);
    let view=output.create_view(&Default::default());let mut enc=d.create_command_encoder(&Default::default());
    {let mut pass=enc.begin_render_pass(&wgpu::RenderPassDescriptor{label:Some("native heat consumer"),color_attachments:&[Some(wgpu::RenderPassColorAttachment{view:&view,depth_slice:None,resolve_target:None,ops:wgpu::Operations{load:wgpu::LoadOp::Clear(wgpu::Color::BLACK),store:wgpu::StoreOp::Store}})],depth_stencil_attachment:None,timestamp_writes:None,occlusion_query_set:None,multiview_mask:None});pipe.draw(&mut pass,&group);}
    let im=read(&g,enc,&output);
    for (x,dx,dy) in [(10,0,0),(45,2,-3),(75,2,-3),(103,-3,1)] {let y=40i32;assert_eq!(im.get_pixel(x as u32,y as u32).0,color((x+dx) as u8,(y+dy) as u8));}
}

#[test]
fn native_billows_write_a_float_field_with_separate_color_mask_and_soft_depth() {
    use crysirror_wgpu::heat_displacement::{HeatBillow, HeatBillowParams, HeatBillowVertex};
    use wgpu::util::DeviceExt;
    let g=gpu();let d=&g.device;
    let color_usage=wgpu::TextureUsages::TEXTURE_BINDING|wgpu::TextureUsages::COPY_DST;
    let color=texture(&g,"converted T1",wgpu::TextureFormat::Rgba8UnormSrgb,color_usage);
    let mask=texture(&g,"linear green T0",wgpu::TextureFormat::Rgba8Unorm,color_usage);
    for (tex,pixel) in [(&color,[128u8,64,255,0]),(&mask,[255,128,0,0])] {
        g.queue.write_texture(tex.as_image_copy(),&pixel.repeat(128*128),wgpu::TexelCopyBufferLayout{offset:0,bytes_per_row:Some(512),rows_per_image:None},tex.size());
    }
    let pipe=HeatBillow::new(d);
    let quad=[[-1.,-1.],[1.,-1.],[1.,1.],[-1.,-1.],[1.,1.],[-1.,1.]].map(|[x,y]|HeatBillowVertex{
        world:[x,y,0.25],uv:[0.5,0.5],
        // Authenticated type-5 SPU output, no /255 or 0..1 clamp.
        color:[139.5,139.5,139.5,0.470703125]});
    let vb=d.create_buffer_init(&wgpu::util::BufferInitDescriptor{label:None,contents:bytemuck::cast_slice(&quad),usage:wgpu::BufferUsages::VERTEX});
    let sampler=d.create_sampler(&Default::default());
    let field=texture(&g,"native field",wgpu::TextureFormat::Rgba16Float,wgpu::TextureUsages::RENDER_ATTACHMENT|wgpu::TextureUsages::COPY_SRC);
    let depth=|label|texture(&g,label,wgpu::TextureFormat::Depth32Float,wgpu::TextureUsages::RENDER_ATTACHMENT|wgpu::TextureUsages::TEXTURE_BINDING);
    let zd=depth("opaque scene Z"); let zt=depth("particle raster Z");
    let tv=|t:&wgpu::Texture|t.create_view(&Default::default());
    let mut enc=d.create_command_encoder(&Default::default());
    let rb=d.create_buffer(&wgpu::BufferDescriptor{label:None,size:1280,usage:wgpu::BufferUsages::MAP_READ|wgpu::BufferUsages::COPY_DST,mapped_at_creation:false});
    // Opaque depth discontinuity at x=64. Its two sides should never mix.
    let edge_v=d.create_shader_module(wgpu::ShaderModuleDescriptor{label:None,source:wgpu::ShaderSource::Wgsl(
        "@vertex fn vs(@builtin(vertex_index) i:u32)->@builtin(position) vec4<f32>{let x=f32((i<<1u)&2u);let y=f32(i&2u);return vec4<f32>(2.*x-1.,2.*y-1.,0.8,1.);}".into())});
    let edge=d.create_render_pipeline(&wgpu::RenderPipelineDescriptor{label:Some("opaque depth edge test fixture"),layout:None,vertex:wgpu::VertexState{
        module:&edge_v,entry_point:Some("vs"),buffers:&[],compilation_options:Default::default()},fragment:None,primitive:Default::default(),
        depth_stencil:Some(wgpu::DepthStencilState{format:wgpu::TextureFormat::Depth32Float,depth_write_enabled:Some(true),depth_compare:Some(wgpu::CompareFunction::Always),
            stencil:Default::default(),bias:Default::default()}),multisample:Default::default(),multiview_mask:None,cache:None});
    for (j,scene_w) in [2.0,1.25,2.0,2.0,2.0].into_iter().enumerate(){
        let zp=tv(&zd);
        let zattach=|view,clear|wgpu::RenderPassDepthStencilAttachment{view,depth_ops:Some(wgpu::Operations{load:wgpu::LoadOp::Clear(clear),store:wgpu::StoreOp::Store}),stencil_ops:None};
        {let mut p=enc.begin_render_pass(&wgpu::RenderPassDescriptor{label:Some("known opaque depth"),color_attachments:&[],depth_stencil_attachment:Some(zattach(&zp,0.5)),..Default::default()});
        if j>=3 { p.set_pipeline(&edge);p.set_scissor_rect(64,0,64,128);p.draw(0..3,0..1); }}
        // These are controls in register units, not claimed tanker settings.
        let mut params=HeatBillowParams{view_projection:glam::Mat4::IDENTITY.to_cols_array_2d(),particle_tint:[0.5,1.,0.25,0.],
            particle_ambient:[0.4,0.2,0.5,0.],fog_range:[0.;4],fog_height:[0.;4],fog_color:[0.;4],fog_density:[0.,1.,0.,0.],
            depth_inverse_projection:[0.,scene_w*0.5,0.,0.],depth_uv:[1./128.,1./128.,0.,0.], draw:[1.,0.5,0.,0.]};
        if j==2 {params.fog_range=[0.8,0.2,0.,1.];params.fog_height=[0.,0.,0.,0.25];params.fog_color=[0.2,0.4,0.65,0.];params.fog_density=[0.8,0.2,0.,0.];}
        if j>=3 {params.depth_uv[2]=(if j==3 {-0.51}else{-0.49})/128.;}
        let ub=d.create_buffer_init(&wgpu::util::BufferInitDescriptor{label:None,contents:bytemuck::bytes_of(&params),usage:wgpu::BufferUsages::UNIFORM});
        let bg=pipe.bindings(d,&ub,&tv(&color),&tv(&mask),&zp,&sampler,&sampler);
        let fc=tv(&field);let dz=tv(&zt);
        {let mut p=enc.begin_render_pass(&wgpu::RenderPassDescriptor{label:None,color_attachments:&[Some(wgpu::RenderPassColorAttachment{
            view:&fc,depth_slice:None,resolve_target:None,ops:wgpu::Operations{load:wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),store:wgpu::StoreOp::Store}})],
            depth_stencil_attachment:Some(zattach(&dz,1.)),..Default::default()});pipe.draw(&mut p,&bg,vb.slice(..),6);}
        enc.copy_texture_to_buffer(wgpu::TexelCopyTextureInfo{texture:&field,mip_level:0,origin:wgpu::Origin3d{x:64,y:64,z:0},aspect:wgpu::TextureAspect::All},
            wgpu::TexelCopyBufferInfo{buffer:&rb,layout:wgpu::TexelCopyBufferLayout{offset:j as u64*256,bytes_per_row:Some(256),rows_per_image:None}},
            wgpu::Extent3d{width:1,height:1,depth_or_array_layers:1});
    }
    let sub=g.queue.submit(Some(enc.finish())); let(tx,rx)=mpsc::channel();rb.slice(..).map_async(wgpu::MapMode::Read,move|r|{let _=tx.send(r);});
    d.poll(wgpu::PollType::Wait{submission_index:Some(sub),timeout:None}).unwrap();rx.recv().unwrap().unwrap();
    let bytes=rb.slice(..).get_mapped_range().unwrap();
    let decode=|i|{
        let u=u16::from_le_bytes([bytes[i],bytes[i+1]]);assert!(u<0x7c00&&(u&0x7c00)>0);
        (1.+f32::from(u&1023)/1024.)*2f32.powi(i32::from(u>>10)-15)
    };
    let rgba:[f32;4]=std::array::from_fn(|i|decode(i*2));let close:[f32;4]=std::array::from_fn(|i|decode(256+i*2));
    let expected_alpha=0.470703125*128./255.;
    let srgb=|b:f32|((b/255.+0.055)/1.055).powf(2.4);
    let expected=[139.5*0.5*0.4*srgb(128.)*expected_alpha,139.5*0.2*srgb(64.)*expected_alpha,139.5*0.25*0.5*expected_alpha,expected_alpha];
    let fogged:[f32;4]=std::array::from_fn(|i|decode(512+i*2));
    eprintln!("heat source RGBA open={rgba:?} soft quarter={close:?} fog={fogged:?}");
    // Independent, decoded installed FP73 fixture: tools/replay_nd_particle_heat_fragment.py.
    let native_open=[1.4228515625,0.337890625,4.12109375,0.236328125];
    let native_soft=[0.355712890625,0.08447265625,1.0302734375,0.05908203125];
    let native_fog=[0.873046875,0.24072265625,2.533203125,0.236328125];
    let left=std::array::from_fn(|i|decode(768+i*2));let right=std::array::from_fn(|i|decode(1024+i*2));
    for (actual,native) in [(rgba,native_open),(close,native_soft),(fogged,native_fog),(left,native_open),(right,native_soft)] {
        for (a,e) in actual.into_iter().zip(native) {
            assert!((a-e).abs() < e*0.003, "Metal {actual:?} native FP73 {native:?}");
        }
    }
    for i in 0..4{assert!((rgba[i]-expected[i]).abs()<0.02*expected[i],"field {rgba:?} vs {expected:?}");
        assert!((close[i]/rgba[i]-0.25).abs()<0.003,"soft field {close:?} vs {rgba:?}");}
}

#[test]
fn post_fog_chooses_separate_far_bank_and_keeps_floor_color_and_alpha() {
    // Exact installed FP142 + actual PPU bank in replay_nd_post_fog_{pixel,bank}.
    // Only view/projection, test rays and supplied noise texels are synthetic.
    let g=gpu();let d=&g.device;
    let src=include_str!("../../crysirror-shaders/wgsl/pbr.wgsl");
    let start=src.find("fn native_post_fog(").unwrap();let end=start+src[start..].find("@fragment").unwrap();
    let shader=d.create_shader_module(wgpu::ShaderModuleDescriptor{label:Some("post fog bank per pixel"),source:wgpu::ShaderSource::Wgsl(format!("{}\n{}",&src[start..end],r#"
        @group(0) @binding(0) var<storage,read_write> out:array<vec4<f32>>;
        @compute @workgroup_size(1) fn cs(@builtin(global_invocation_id) id:vec3<u32>){
            let n=id.x;
            var b=array<vec4<f32>,6>(vec4<f32>(.020018706,.100093529,-.00025,1.),vec4<f32>(.45,.55,.72,.28),vec4<f32>(.05,.11,.2,0.),
                vec4<f32>(-.02,-1.,0.,0.),vec4<f32>(.001501403,0.,-.000909091,1.23636365),vec4<f32>(.3,.56,1.,.3));
            let z=select(select(.998,.995,n==0u),1.,n>=2u);
            let eye=select(0.,-150.,n>=5u && n<=6u);
            let y=select(0.,300.,n==3u);
            let noise=select(1.,.5,n==6u);
            if n==7u {b[5].w=0.;}
            if n==8u {b[4]=vec4<f32>(.0080074826,0.,-.000546448,1.);b[5]=vec4<f32>(.32941,.3098,.24706,.9);}
            out[n]=native_post_fog(b,z,-.10001/(z-1.0001),0.,y,eye,noise);
        }
    "#).into())});
    let actual=read_shader_rgba(&g,shader,9);
    let expected=[[0.00349045,0.00767899,0.01396179,0.06982422],[0.01208496,0.02658081,0.04833984,0.24169922],
        [0.07110596,0.1328125,0.23706055,0.23706055],[0.07012939,0.13085938,0.23376465,0.23376465],
        [0.07110596,0.1328125,0.23706055,0.23706055],[0.10644531,0.21057129,0.37841797,0.94384766],
        [0.08880615,0.17163086,0.30786133,0.94384766],[0.;4],[0.29638672,0.27880859,0.22241211,0.89990234]];
    for (i,(a,e)) in actual.iter().zip(&expected).enumerate(){for j in 0..4{assert!((a[j]-e[j]).abs()<0.0008,"sample {i}: {a:?} versus {e:?}");}}
    eprintln!("9 post-fog sources x RGBA, actual {actual:?}");
}

fn read_shader_rgba(g:&Arc<Gpu>,shader:wgpu::ShaderModule,samples:u32)->Vec<[f32;4]>{
    let d=&g.device;
    let cp=d.create_compute_pipeline(&wgpu::ComputePipelineDescriptor{label:None,layout:None,module:&shader,entry_point:Some("cs"),compilation_options:Default::default(),cache:None});
    let size=samples as u64*16;let mk=|usage|d.create_buffer(&wgpu::BufferDescriptor{label:None,size,usage,mapped_at_creation:false});
    let out=mk(wgpu::BufferUsages::STORAGE|wgpu::BufferUsages::COPY_SRC);
    let rb=mk(wgpu::BufferUsages::MAP_READ|wgpu::BufferUsages::COPY_DST);
    let bind=d.create_bind_group(&wgpu::BindGroupDescriptor{label:None,layout:&cp.get_bind_group_layout(0),entries:&[wgpu::BindGroupEntry{binding:0,resource:out.as_entire_binding()}]});
    let mut enc=d.create_command_encoder(&Default::default());{let mut p=enc.begin_compute_pass(&Default::default());p.set_pipeline(&cp);p.set_bind_group(0,&bind,&[]);p.dispatch_workgroups(samples,1,1);}
    enc.copy_buffer_to_buffer(&out,0,&rb,0,size);let sub=g.queue.submit(Some(enc.finish()));let(tx,rx)=mpsc::channel();
    rb.slice(..).map_async(wgpu::MapMode::Read,move|v|tx.send(v).unwrap());d.poll(wgpu::PollType::Wait{submission_index:Some(sub),timeout:None}).unwrap();rx.recv().unwrap().unwrap();
    let bytes=rb.slice(..).get_mapped_range().unwrap();bytemuck::cast_slice(&bytes).to_vec()
}

#[test]
fn forward_density_source_uses_its_own_floor_and_zero_destination_coverage(){
    // The only synthetic inputs are the three sampler texels, world point, and
    // vertex values. Expected sources were obtained by replaying actual FP70
    // with PPU group 2, not the separate resolved layer's fog settings.
    let g=gpu();let d=&g.device;let s=include_str!("../../crysirror-shaders/wgsl/vfx_render.wgsl");
    let start=s.find("fn forward_density_source(").unwrap();let end=start+s[start..].find("@fragment").unwrap();
    let shader=d.create_shader_module(wgpu::ShaderModuleDescriptor{label:Some("forward density fog bank"),source:wgpu::ShaderSource::Wgsl(format!("{}\n{}",&s[start..end],r#"
        @group(0) @binding(0) var<storage,read_write> out:array<vec4<f32>>;
        @compute @workgroup_size(1) fn cs(@builtin(global_invocation_id) id:vec3<u32>){
            let n=id.x;let y=select(0.,-150.,n==1u);
            let threshold=select(.15,.95,n==2u);let mask=select(.8,.25,n==3u);
            let coverage=clamp((.9*(mask*1.+.4*.5)-threshold)*3.,0.,1.);
            out[n]=forward_density_source(vec3<f32>(10.,3.,1.),coverage,20.,y,
                vec4<f32>(.020018706,.100093529,-.00025,1.),vec4<f32>(-.02,-1.,.45,.55),vec3<f32>(.05,.11,.2));
        }"#).into())});
    let actual=read_shader_rgba(&g,shader,4);
    let expected=[[9.2890625,2.79296875,0.9423828125,0.],[5.6015625,1.72265625,0.646484375,0.],[0.;4],[7.1015625,2.134765625,0.720703125,0.]];
    for (a,e) in actual.iter().zip(expected){assert_eq!(a[3],0.);for j in 0..3{assert!((a[j]-e[j]).abs()<=0.002*a[j].max(1.),"GPU {a:?}, native {e:?}");}}
    eprintln!("forward density FP70, 4 GPU RGBA {actual:?}");
}

#[test]
#[ignore = "requires a real GPU"]
fn authenticated_sibling_priority_precedes_individual_distance_in_world_bucket(){
    use crysirror_vfx::{ParticleRootPriority as Root,ParticleDrawStage::Distance};
    let g=gpu();let tmp=tempfile::tempdir().unwrap();let mut assets=Assets::new(tmp.path()).unwrap();
    assets.register(ClientId(1),"").unwrap();
    let format=wgpu::TextureFormat::Rgba8Unorm;
    let target=texture(&g,"sibling order",format,wgpu::TextureUsages::RENDER_ATTACHMENT|wgpu::TextureUsages::COPY_SRC);
    let depth=texture(&g,"attachment",wgpu::TextureFormat::Depth32Float,wgpu::TextureUsages::RENDER_ATTACHMENT|wgpu::TextureUsages::TEXTURE_BINDING).create_view(&Default::default());
    let pre=texture(&g,"opaque prepass",wgpu::TextureFormat::Depth32Float,wgpu::TextureUsages::RENDER_ATTACHMENT|wgpu::TextureUsages::TEXTURE_BINDING).create_view(&Default::default());
    let mut r=VfxRenderer::new(&g.device,format,1).unwrap();let mut view=frame_view();view.particle_layer_distances=Some([10.,50.]);
    let mut green=emitter(1,sprite(None,1,1,0.,BlendMode::Alpha),vec![particle(0,[0.,0.,1.],[0.,1.,0.,1.])]);
    let mut red=emitter(2,sprite(None,1,1,0.,BlendMode::Additive),vec![particle(0,[0.,0.,-1.],[1.,0.,0.,1.])]);
    let root=Root{root:17,position:[0.;3],priority:3,bucket:Distance};
    green.root_priority=Some(root);
    for (name,g_priority,r_priority,r_pos,r_id,expected_r) in [
        ("smoke before additive",3,1,0.,17,255),("order reversed",1,3,0.,17,0),
        ("farther distinct root before closer",3,1,-2.,18,0),("equal priority falls back to per-birth range",1,1,0.,17,0)]{
        green.root_priority.as_mut().unwrap().priority=g_priority;
        red.root_priority=Some(Root{root:r_id,position:[0.,0.,r_pos],priority:r_priority,..root});
        let frame=FrameSnapshot{emitters:vec![green.clone(),red.clone()],..Default::default()};
        r.begin_frame(&view,1).unwrap();r.prepare_cpu(&g,&frame,&mut assets,&pre).unwrap();r.finish_frame();
        let mut enc=g.device.create_command_encoder(&Default::default());depth_clear(&mut enc,&pre,1.);
        draw_over(&mut enc,&r,&target.create_view(&Default::default()),&depth,wgpu::Color::BLACK);
        let image=read(&g,enc,&target);let px=image.get_pixel(64,64).0;
        eprintln!("{name}: {px:?}");assert!(px[0].abs_diff(expected_r)<=1 && px[1]>=254 && px[2]==0,"{name}: {px:?}");
    }
}

#[test]
fn retail_lit2_smoke_takes_ambient_and_returns_actual_coverage() {
    let g=gpu();let src=include_str!("../../crysirror-shaders/wgsl/vfx_render.wgsl");
    let begin=src.find("fn lit2_volume_material(").unwrap();let end=src.find("fn forward_density_source(").unwrap();
    let m=g.device.create_shader_module(wgpu::ShaderModuleDescriptor{label:Some("normal smoke plume material vs installed FP151"),source:wgpu::ShaderSource::Wgsl(format!("{}\n{}",&src[begin..end],r#"
        @group(0) @binding(0) var<storage,read_write> out:array<vec4<f32>>;
        @compute @workgroup_size(1) fn cs(@builtin(global_invocation_id) id:vec3<u32>){
            let n=id.x;let sphere=vec2<f32>(.53,.48)*2.-1.;let detail=vec2<f32>(.42,.61)*2.-1.;
            let normal=normalize(vec3<f32>(sphere+detail,sqrt(1.-dot(sphere,sphere))));
            let ndl=clamp(dot(normal,normalize(vec3<f32>(0.,-1.,.5))),0.,1.);
            let c=lit2_volume_material(vec4<f32>(5.,2.,1.,.8),select(.1,.03,n==2),.5,vec2<f32>(.19,.11),select(1.5,4.5,n==6),4.05,ndl,
                vec3<f32>(1.),select(vec3<f32>(.125,.13,.15),vec3<f32>(.9,.7,.5),n==1),vec3<f32>(.106295735),vec3<f32>(.8,.4,.2),
                20.,select(0.,-150.,n==4),vec4<f32>(.020018706,.10009353,-.00025,1.),vec4<f32>(-.02,-1.,.45,.55),vec4<f32>(.05,.11,.20,.625));
            let a=c.a*select(1.,.25,n==3);out[n]=vec4<f32>(c.rgb*a,a);
        }"#).into())});
    let got=read_shader_rgba(&g,m,7);
    let expected=[[0.56689453,0.12237549,0.03948975,0.28613281],[0.62011719,0.13830566,0.04440308,0.28613281],[0.21105957,0.05551147,0.02502441,0.28613281],
        [0.14172363,0.03059387,0.00987244,0.07153320],[0.34985352,0.09393311,0.06085205,0.28613281],[0.56689453,0.12237549,0.03948975,0.28613281],[0.28979492,0.06262207,0.02020264,0.14636230]];
    for (n,(a,e)) in got.iter().zip(expected).enumerate(){
        for k in 0..4 {assert!((a[k]-e[k]).abs()<0.001,"test {n}: Metal {a:?}, native {e:?}");}
    }
    eprintln!("original FP151 vs Metal, {} controls: {got:?}",got.len());
}
