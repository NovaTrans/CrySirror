// SPDX-License-Identifier: MPL-2.0
//! Isolated post job, not a claim about active jobs on a full console frame.
//! Numeric oracle: tools/replay_nd_brightpass.py --emit-fixtures on retail.
use wgpu::util::DeviceExt;
#[derive(serde::Deserialize)]
struct Fixture {
    area: String,
    inputs: [[f32; 4]; 4],
    banks: [f32; 8],
    bright: [f32; 4],
    scene: [f32; 4],
    glow: [f32; 4],
}
#[test]
#[ignore = "requires a real compute device"]
fn retail_brightpass_spatial_and_chromatic_controls() {
    let cases: Vec<Fixture> =
        serde_json::from_str(include_str!("data/nd_brightpass.json")).unwrap();
    let gpu = pollster::block_on(crysirror_wgpu::Gpu::request(
        &wgpu::Instance::default(),
        None,
    ))
    .unwrap();
    let d = &gpu.device;
    let src = format!(
        "{}\n{}",
        crysirror_shaders::wgsl::ND_BRIGHTPASS,
        r#"
      struct Input { p: array<vec4<u32>,4>, b0:vec4<f32>, b1:vec4<f32> }
      @group(0) @binding(0) var<storage,read> rows:array<Input>;
      struct Combined {bright:vec4<f32>,scene:vec4<u32>,glow:vec4<u32>}
      @group(0) @binding(1) var<storage,read_write> outputs:array<Combined>;
      @compute @workgroup_size(1) fn test_main(@builtin(global_invocation_id) i:vec3<u32>){
          let r=rows[i.x]; let v=nd_brightpass(r.p[0],r.p[1],r.p[2],r.p[3],r.b0,r.b1);
          var tile:array<vec4<f32>,16>; for(var q=0u;q<16u;q+=1u){tile[q]=v.bright;}
          outputs[i.x]=Combined(v.bright,v.scene_half,nd_glow_reduce(tile));
      }"#
    );
    let shader = d.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("ND BrightPass fixture"),
        source: wgpu::ShaderSource::Wgsl(src.into()),
    });
    let cp = d.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: None,
        layout: None,
        module: &shader,
        entry_point: Some("test_main"),
        compilation_options: Default::default(),
        cache: None,
    });
    let words: Vec<u32> = cases
        .iter()
        .flat_map(|c| {
            c.inputs
                .iter()
                .flatten()
                .map(|&v| u32::from(half::f16::from_f32(v).to_bits()))
                .chain(c.banks.iter().map(|x| x.to_bits()))
        })
        .collect();
    let input = d.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: None,
        contents: bytemuck::cast_slice(&words),
        usage: wgpu::BufferUsages::STORAGE,
    });
    let len = (48 * cases.len()) as u64;
    let buffer = |usage| {
        d.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: len,
            usage,
            mapped_at_creation: false,
        })
    };
    let result = buffer(wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC);
    let read = buffer(wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ);
    let bg = d.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &cp.get_bind_group_layout(0),
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: input.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: result.as_entire_binding(),
            },
        ],
    });
    let mut e = d.create_command_encoder(&Default::default());
    {
        let mut p = e.begin_compute_pass(&Default::default());
        p.set_pipeline(&cp);
        p.set_bind_group(0, &bg, &[]);
        p.dispatch_workgroups(cases.len() as u32, 1, 1);
    }
    e.copy_buffer_to_buffer(&result, 0, &read, 0, len);
    let (tx, rx) = std::sync::mpsc::channel();
    e.map_buffer_on_submit(&read, wgpu::MapMode::Read, .., move |r| tx.send(r).unwrap());
    gpu.queue.submit([e.finish()]);
    d.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    rx.recv().unwrap().unwrap();
    let data = read.slice(..).get_mapped_range().unwrap();
    let output: &[u32] = bytemuck::cast_slice(&data);
    let mut mx = 0f32;
    for (i, (row, c)) in output.chunks_exact(12).zip(&cases).enumerate() {
        for j in 0..4 {
            assert_eq!(
                row[8 + j],
                u32::from(half::f16::from_f32(c.glow[j]).to_bits()),
                "glow pack {} {i}:{j}",
                c.area
            );
            let v = f32::from_bits(row[j]);
            let err = (v - c.bright[j]).abs();
            mx = mx.max(err);
            assert!(err < 1e-5, "{} {i}:{j} GPU {v} SPU {}", c.area, c.bright[j]);
            assert_eq!(
                row[4 + j],
                u32::from(half::f16::from_f32(c.scene[j]).to_bits()),
                "{} {i}:{j}",
                c.area
            );
        }
    }
    println!(
        "{} real SPU control tiles, both outputs: max bright error {mx}; scene half words exact",
        cases.len()
    );
}

#[derive(serde::Deserialize)]
struct Bank {
    weights: [f32; 9],
    post: [f32; 3],
}
#[derive(serde::Deserialize)]
struct SpatialCases {
    banks: std::collections::BTreeMap<String, Bank>,
    cases: std::collections::BTreeMap<String, SpatialReference>,
}
#[derive(serde::Deserialize)]
struct SpatialReference {
    center: [f32; 4],
    x: Vec<[f32; 4]>,
    y: Vec<[f32; 4]>,
    boundary: [[f32; 4]; 4],
}
#[test]
#[ignore = "requires a real compute device"]
fn retail_spatial_bloom_uses_disc_kernel_and_edges() {
    let data: SpatialCases =
        serde_json::from_str(include_str!("data/nd_spatial_bloom.json")).unwrap();
    let gpu = pollster::block_on(crysirror_wgpu::Gpu::request(
        &wgpu::Instance::default(),
        None,
    ))
    .unwrap();
    let d = &gpu.device;
    let src = format!(
        "{}\n{}",
        crysirror_shaders::wgsl::ND_BRIGHTPASS,
        crysirror_shaders::wgsl::ND_SPATIAL_BLOOM
    );
    let shader = d.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("ND separable Bloom fixture"),
        source: wgpu::ShaderSource::Wgsl(src.into()),
    });
    let pipe = |entry| {
        d.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some(entry),
            layout: None,
            module: &shader,
            entry_point: Some(entry),
            compilation_options: Default::default(),
            cache: None,
        })
    };
    let ph = pipe("cs_nd_bloom_horizontal");
    let pv = pipe("cs_nd_bloom_vertical");
    let wh = [160usize, 90usize];
    let size = (8 * wh[0] * wh[1]) as u64;
    let alloc = |u| {
        d.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size,
            usage: u,
            mapped_at_creation: false,
        })
    };
    let mut count = 0;
    let mut max_diff = 0u32;
    for (name, reference) in &data.cases {
        let (area, shape) = name.split_once('-').unwrap();
        let b = &data.banks[area];
        let mut cb = [0u32; 20];
        cb[0] = 160;
        cb[1] = 90;
        for (k, v) in b.weights.iter().enumerate() {
            cb[k + 4] = v.to_bits();
        }
        for (k, v) in b.post.iter().enumerate() {
            cb[k + 16] = v.to_bits();
        }
        let uniform = d.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: None,
            contents: bytemuck::cast_slice(&cb),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let mut input = Vec::<u16>::with_capacity(160 * 90 * 4);
        for y in 0..90 {
            for x in 0..160 {
                let lit = shape == "constant"
                    || (shape == "edge" && x >= 80)
                    || (shape == "impulse" && x == 80 && y == 45);
                for v in [10., 3., 1., 1.] {
                    input.push(if lit {
                        half::f16::from_f32(v).to_bits()
                    } else {
                        0x068d
                    });
                }
            }
        }
        let input = d.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: None,
            contents: bytemuck::cast_slice(&input),
            usage: wgpu::BufferUsages::STORAGE,
        });
        let a = alloc(wgpu::BufferUsages::STORAGE);
        let o = alloc(wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC);
        let read = alloc(wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST);
        let bind = |p: &wgpu::ComputePipeline, i: &wgpu::Buffer, o: &wgpu::Buffer| {
            d.create_bind_group(&wgpu::BindGroupDescriptor {
                label: None,
                layout: &p.get_bind_group_layout(0),
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: uniform.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: i.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: o.as_entire_binding(),
                    },
                ],
            })
        };
        let h = bind(&ph, &input, &a);
        let v = bind(&pv, &a, &o);
        let mut e = d.create_command_encoder(&Default::default());
        for (p, bg) in [(&ph, &h), (&pv, &v)] {
            {
                let mut s = e.begin_compute_pass(&Default::default());
                s.set_pipeline(p);
                s.set_bind_group(0, bg, &[]);
                s.dispatch_workgroups(20, 12, 1);
            }
        }
        e.copy_buffer_to_buffer(&o, 0, &read, 0, size);
        let (tx, rx) = std::sync::mpsc::channel();
        e.map_buffer_on_submit(&read, wgpu::MapMode::Read, .., move |r| tx.send(r).unwrap());
        gpu.queue.submit([e.finish()]);
        d.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        rx.recv().unwrap().unwrap();
        let m = read.slice(..).get_mapped_range().unwrap();
        let v: &[u16] = bytemuck::cast_slice(&m);
        let mut verify = |x: usize, y: usize, c: &[f32; 4]| {
            for (k, &target) in c.iter().enumerate() {
                let got = v[(y * 160 + x) * 4 + k];
                let want = half::f16::from_f32(target).to_bits();
                let diff = u32::from(got.abs_diff(want));
                assert!(
                    diff <= 1,
                    "{name} {x},{y}.{k}: got {}, expected {target}, {diff} payload steps",
                    half::f16::from_bits(got)
                );
                max_diff = max_diff.max(diff);
                count += 1;
            }
        };
        verify(80, 45, &reference.center);
        for (k, c) in reference.x.iter().enumerate() {
            verify(69 + k, 45, c);
        }
        for (k, c) in reference.y.iter().enumerate() {
            verify(80, 34 + k, c);
        }
        for ((x, y), c) in [(0, 0), (159, 89), (0, 45), (159, 45)]
            .into_iter()
            .zip(&reference.boundary)
        {
            verify(x, y, c);
        }
    }
    println!(
        "Eight original 160x90 footprint controls (impulse/edge/constant/floor on two areas): {count} channel comparisons; max {max_diff} binary16 payload steps."
    );
}

#[derive(serde::Deserialize)]
struct UpsampleFixture {
    gain: f32,
    low: [f32; 4],
    high: [f32; 4],
    grid: Vec<[f32; 4]>,
}
#[test]
#[ignore = "requires a real compute device"]
fn retail_bloom_upsample_preserves_scene_alpha() {
    let cases: std::collections::BTreeMap<String, UpsampleFixture> =
        serde_json::from_str(include_str!("data/nd_bloom_upsample.json")).unwrap();
    let mut words = vec![];
    let mut wants = vec![];
    for (name, c) in &cases {
        let impulse = name.ends_with("impulse");
        let side = if impulse { 12 } else { 4 };
        for (i, &expected) in c.grid.iter().enumerate() {
            let x = 76 + (i % side) as u32;
            let y = 12 + (i / side) as u32;
            words.extend([x, y, c.gain.to_bits(), 0]);
            let origin = [
                ((x as f32 + 0.5) * 0.25 - 0.5).floor() as i32,
                ((y as f32 + 0.5) * 0.25 - 0.5).floor() as i32,
            ];
            for (dy, dx) in [(0, 0), (0, 1), (1, 0), (1, 1)] {
                if !impulse || origin == [20 - dx, 4 - dy] {
                    for val in c.low {
                        words.push(u32::from(half::f16::from_f32(val).to_bits()));
                    }
                } else {
                    words.extend([0x068du32; 4]);
                }
            }
            words.extend(c.high.map(|v| u32::from(half::f16::from_f32(v).to_bits())));
            wants.push((name, x, y, expected));
        }
    }
    let src = format!(
        "{}\n{}\n{}",
        crysirror_shaders::wgsl::ND_BRIGHTPASS,
        crysirror_shaders::wgsl::ND_BLOOM_UPSAMPLE,
        r#"
        struct Input { p:vec4<u32>, near:array<vec4<u32>,4>, scene:vec4<u32> }
        @group(0) @binding(0) var<storage,read> rows:array<Input>;
        @group(0) @binding(1) var<storage,read_write> out:array<vec4<u32>>;
        @compute @workgroup_size(1) fn main(@builtin(global_invocation_id)i:vec3<u32>){
            let r=rows[i.x];out[i.x]=nd_bloom_upsample(r.p.xy,r.near,r.scene,bitcast<f32>(r.p.z));
        }"#
    );
    let v = run_reference_rows(src, &words, wants.len());
    let mut max = 0;
    for (row, (name, x, y, want)) in v.chunks_exact(4).zip(&wants) {
        for ch in 0..4 {
            let diff = row[ch].abs_diff(half::f16::from_f32(want[ch]).to_bits() as u32);
            assert!(
                diff <= u32::from(ch != 3),
                "{name} {x},{y}/{ch}: gpu {}, retail {}",
                half::f16::from_bits(row[ch] as u16),
                want[ch]
            );
            max = max.max(diff);
        }
    }
    println!(
        "{} native Upsample output comparisons, max {max} half-payload steps, scene alpha exact",
        wants.len() * 4
    );
}

fn run_reference_rows(src: String, words: &[u32], n: usize) -> Vec<u32> {
    let gpu = pollster::block_on(crysirror_wgpu::Gpu::request(
        &wgpu::Instance::default(),
        None,
    ))
    .unwrap();
    let d = &gpu.device;
    let shader = d.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: None,
        source: wgpu::ShaderSource::Wgsl(src.into()),
    });
    let cp = d.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: None,
        layout: None,
        module: &shader,
        entry_point: Some("main"),
        compilation_options: Default::default(),
        cache: None,
    });
    let b = d.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: None,
        contents: bytemuck::cast_slice(&words),
        usage: wgpu::BufferUsages::STORAGE,
    });
    let len = 16 * n as u64;
    let alloc = |u| {
        d.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: len,
            usage: u,
            mapped_at_creation: false,
        })
    };
    let o = alloc(wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC);
    let read = alloc(wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST);
    let bg = d.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &cp.get_bind_group_layout(0),
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: b.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: o.as_entire_binding(),
            },
        ],
    });
    let mut e = d.create_command_encoder(&Default::default());
    {
        let mut p = e.begin_compute_pass(&Default::default());
        p.set_pipeline(&cp);
        p.set_bind_group(0, &bg, &[]);
        p.dispatch_workgroups(n as u32, 1, 1);
    }
    e.copy_buffer_to_buffer(&o, 0, &read, 0, len);
    let (tx, rx) = std::sync::mpsc::channel();
    e.map_buffer_on_submit(&read, wgpu::MapMode::Read, .., move |r| tx.send(r).unwrap());
    gpu.queue.submit([e.finish()]);
    d.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    rx.recv().unwrap().unwrap();
    let m = read.slice(..).get_mapped_range().unwrap();
    let v: &[u32] = bytemuck::cast_slice(&m);
    v.to_vec()
}

#[derive(serde::Deserialize)]
struct FinalMergeFixture {
    half: [f32; 4],
    full: [f32; 4],
    center: [f32; 6],
    #[serde(default)]
    grid: Vec<[f32; 4]>,
}
#[test]
#[ignore = "requires a real compute device"]
fn retail_final_merge_treats_full_alpha_as_depth() {
    let cases: std::collections::BTreeMap<String, FinalMergeFixture> =
        serde_json::from_str(include_str!("data/nd_post_merge.json")).unwrap();
    let mut words = vec![];
    let mut wants = vec![];
    for (name, case) in &cases {
        let impulse = !case.grid.is_empty();
        let n = if impulse { case.grid.len() } else { 1 };
        for i in 0..n {
            let (x, y, rgbz) = if impulse {
                (27 + i % 12, 6 + i / 12, case.grid[i])
            } else {
                (
                    25,
                    7,
                    [
                        case.center[0],
                        case.center[1],
                        case.center[2],
                        case.center[3],
                    ],
                )
            };
            words.extend([x as u32, y as u32, 0, 0]);
            let root = [
                ((x as f32 + 0.5) * 0.5 - 0.5).floor() as i32,
                ((y as f32 + 0.5) * 0.5 - 0.5).floor() as i32,
            ];
            for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                let c = if !impulse || root == [16 - dx, 5 - dy] {
                    case.half
                } else {
                    [0.; 4]
                };
                words.extend(c.map(|v| half::f16::from_f32(v).to_bits() as u32));
            }
            words.extend(case.full.map(|v| half::f16::from_f32(v).to_bits() as u32));
            wants.push((name, x, y, rgbz));
        }
    }
    let src = format!(
        "{}\n{}\n{}",
        crysirror_shaders::wgsl::ND_BRIGHTPASS,
        crysirror_shaders::wgsl::ND_POST_MERGE,
        r#"
        struct Row {pixel:vec4<u32>, taps:array<vec4<u32>,4>, full:vec4<u32> }
        @group(0) @binding(0) var<storage,read> rows:array<Row>;
        @group(0) @binding(1) var<storage,read_write> output:array<vec4<f32>>;
        @compute @workgroup_size(1) fn main(@builtin(global_invocation_id)i:vec3<u32>){
            let r=rows[i.x]; output[i.x]=nd_post_merge(r.pixel.xy,r.taps,r.full);
        }"#
    );
    let result = run_reference_rows(src, &words, wants.len());
    let mut max = 0f32;
    for (vals, (name, x, y, c)) in result.chunks_exact(4).zip(&wants) {
        for k in 0..4 {
            let got = f32::from_bits(vals[k]);
            let delta = (got - c[k]).abs();
            max = max.max(delta);
            assert!(
                delta <= 0.000001,
                "{name} ({x},{y}) component {k}: {got}, original {}",
                c[k]
            );
        }
    }
    println!(
        "{} RGB/depth controls vs both native final-preparation kernels; max f32 error {max}",
        wants.len() * 4
    );
}

#[derive(serde::Deserialize)]
struct DisplayBatch {
    exposure: f32,
    pre: f32,
    gain: [f32; 3],
    lift: [f32; 3],
    curve: [f32; 8],
    cases: Vec<([f32; 3], [u8; 3])>,
}
#[test]
#[ignore = "requires a real render device"]
fn normal_display_shader_matches_native_final_job_controls() {
    let batches: std::collections::BTreeMap<String, DisplayBatch> =
        serde_json::from_str(include_str!("data/nd_display.json")).unwrap();
    let gpu = pollster::block_on(crysirror_wgpu::Gpu::request(
        &wgpu::Instance::default(),
        None,
    ))
    .unwrap();
    let d = &gpu.device;
    let src = format!(
        "{}\n{}",
        crysirror_shaders::wgsl::FULLSCREEN,
        crysirror_shaders::wgsl::TONEMAP
    );
    let s = d.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("ordinary tone shader, not a duplicate"),
        source: wgpu::ShaderSource::Wgsl(src.into()),
    });
    let out_format = wgpu::TextureFormat::Rgba8UnormSrgb;
    let p = d.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: None,
        layout: None,
        vertex: wgpu::VertexState {
            module: &s,
            entry_point: Some("vs_main"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        primitive: Default::default(),
        depth_stencil: None,
        multisample: Default::default(),
        fragment: Some(wgpu::FragmentState {
            module: &s,
            entry_point: Some("fs_tonemap"),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: out_format,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    });
    let mut max = 0u8;
    let mut count = 0;
    for (name, v) in batches {
        let n = v.cases.len() as u32;
        let size = wgpu::Extent3d {
            width: n,
            height: 1,
            depth_or_array_layers: 1,
        };
        let make = |format, usage| {
            d.create_texture(&wgpu::TextureDescriptor {
                label: None,
                size,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage,
                view_formats: &[],
            })
        };
        let hdr = make(
            wgpu::TextureFormat::Rgba16Float,
            wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        );
        let hv = hdr.create_view(&Default::default());
        let mut pixels = vec![];
        for (rgb, _) in &v.cases {
            pixels.extend(rgb.map(|f| half::f16::from_f32(f).to_bits()));
            pixels.push(0x3c00);
        }
        gpu.queue.write_texture(
            hdr.as_image_copy(),
            bytemuck::cast_slice(&pixels),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(n * 8),
                rows_per_image: None,
            },
            size,
        );
        let target = make(
            out_format,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        );
        let tv = target.create_view(&Default::default());
        let mut param = [0f32; 28];
        param[..4].copy_from_slice(&[v.exposure, 3., 0., 0.]);
        param[8..11].copy_from_slice(&v.gain);
        param[12..15].copy_from_slice(&[1., 1., v.pre]);
        param[16..24].copy_from_slice(&v.curve);
        param[24..27].copy_from_slice(&v.lift);
        let ub = d.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: None,
            contents: bytemuck::cast_slice(&param),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let samp = d.create_sampler(&wgpu::SamplerDescriptor {
            ..Default::default()
        });
        let g = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &p.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: ub.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&hv),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&samp),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&hv),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(&hv),
                },
            ],
        });
        let read = d.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: 256,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut enc = d.create_command_encoder(&Default::default());
        {
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: None,
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &tv,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            pass.set_pipeline(&p);
            pass.set_bind_group(0, &g, &[]);
            pass.draw(0..3, 0..1);
        }
        enc.copy_texture_to_buffer(
            target.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &read,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(256),
                    rows_per_image: None,
                },
            },
            size,
        );
        let (tx, rx) = std::sync::mpsc::channel();
        enc.map_buffer_on_submit(&read, wgpu::MapMode::Read, .., move |r| tx.send(r).unwrap());
        gpu.queue.submit([enc.finish()]);
        d.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        rx.recv().unwrap().unwrap();
        let mapped = read.slice(..).get_mapped_range().unwrap();
        for (px, (rgb, want)) in mapped.chunks_exact(4).zip(v.cases) {
            for ch in 0..3 {
                let delta = want[ch].abs_diff(px[ch]);
                assert!(
                    delta <= 2,
                    "{name} {rgb:?} channel {ch}: GPU {px:?} original {want:?}"
                );
                max = max.max(delta);
                count += 1;
            }
        }
    }
    println!(
        "ordinary renderer: {count} display-code comparisons vs SPU C0 and original PPU LUT, max difference {max}"
    );
}

#[derive(serde::Deserialize)]
struct MotionSourceBatch {
    uv: [f32; 2],
    params: std::collections::BTreeMap<String, [f32; 4]>,
    controls: Vec<MotionSourceControl>,
}
#[derive(serde::Deserialize)]
struct MotionSourceControl {
    fp: u32,
    mode: String,
    mask: u32,
    rgba: [f32; 4],
}
#[test]
#[ignore = "requires a real compute device"]
fn motion_source_channels_match_disc_fragment_controls() {
    let fixture: MotionSourceBatch =
        serde_json::from_str(include_str!("data/nd_motion_vectors.json")).unwrap();
    let mut input = vec![];
    for case in &fixture.controls {
        let mut params = fixture.params.clone();
        match case.mode.as_str() {
            "prev_camera" => {
                params.insert(
                    "g_lastFrameWorldToScreenParameters[0]".into(),
                    [1., 0., 0., -0.125],
                );
            }
            "no_train" => {
                params.insert("g_motionBlurVelocity".into(), [0.; 4]);
            }
            "no_radial" => {
                params.insert("g_explosionFactor".into(), [0.7, 0.35, 0., 0.]);
            }
            "base" => (),
            m => panic!("unrecognized source perturbation {m}"),
        }
        for k in [
            "g_viewWorldParameters[0]",
            "g_viewWorldParameters[1]",
            "g_viewWorldParameters[2]",
            "g_worldToScreenParameters[0]",
            "g_worldToScreenParameters[1]",
            "g_worldToScreenParameters[3]",
            "g_lastFrameWorldToScreenParameters[0]",
            "g_lastFrameWorldToScreenParameters[1]",
            "g_lastFrameWorldToScreenParameters[3]",
            "g_screenViewParameter",
            "g_texelSize",
            "g_motionBlurInfo",
            "g_motionBlurRangeInfo",
            "g_motionBlurVelocity",
            "g_explosionCenter",
            "g_explosionFactor",
            "g_multiPassParameter[0]",
            "g_multiPassParameter[1]",
        ] {
            input.extend(params[k].map(f32::to_bits));
        }
        input.extend(
            [78. / 255., 61. / 255., case.mask as f32 / 255., 156. / 255.].map(f32::to_bits),
        );
        input.extend([fixture.uv[0].to_bits(), fixture.uv[1].to_bits(), case.fp, 0]);
    }
    let src = format!(
        "{}\n{}",
        crysirror_shaders::wgsl::ND_MOTION_VECTORS,
        r#"
        struct R {bank:NdPostMotionBank, code:vec4<f32>, uv:vec2<f32>, fp:u32, pad:u32};
        @group(0) @binding(0) var<storage,read> rows:array<R>;
        @group(0) @binding(1) var<storage,read_write> outbuf:array<vec4<u32>>;
        @compute @workgroup_size(1) fn main(@builtin(global_invocation_id)i:vec3<u32>){
            let r=rows[i.x];var out=vec4<f32>(0.);
            switch r.fp {
                case 148u:{out=vec4<f32>(nd_motion_explosion_rg(r.code,r.uv,r.bank),0.,0.);}
                case 154u:{out=nd_motion_camera(r.code,r.uv,r.bank);}
                case 155u:{out=nd_motion_train(r.code,r.uv,r.bank);}
                case 156u:{out=nd_motion_exclusion_depth(r.code);}
                default:{}
            }
            outbuf[i.x]=vec4<u32>(pack2x16float(out.xy),pack2x16float(out.zw),0u,0u);
        }"#
    );
    let raw = run_reference_rows(src, &input, fixture.controls.len());
    let mut max = 0.;
    let mut n = 0;
    for (v, c) in raw.chunks_exact(4).zip(&fixture.controls) {
        let written = if c.fp == 148 { 2 } else { 4 };
        for i in 0..written {
            let word = (v[i / 2] >> (16 * (i % 2))) as u16;
            let x = half::f16::from_bits(word).to_f32();
            let diff = (x - c.rgba[i]).abs();
            assert!(
                diff <= 0.00002,
                "FP{} {}/{} channel {i}: {x} vs {}",
                c.fp,
                c.mode,
                c.mask,
                c.rgba[i]
            );
            max = f32::max(max, diff);
            n += 1;
        }
    }
    println!(
        "{n} native write-channel comparisons, max absolute component delta {max}; FP148 BA excluded by reproduced 00010100 write mask"
    );
}
