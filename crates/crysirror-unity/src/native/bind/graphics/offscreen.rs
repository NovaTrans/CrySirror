// SPDX-License-Identifier: MPL-2.0
//! Offscreen mesh passes whose cooked vertex and fragment programs are known.
use crate::native::{
    Engine, R, anyhow_err,
    bind::{camera, material, mesh, props, renderer, rendertexture},
    gfx::{MaterialData, MeshData, Pixels},
    host,
    world::Kind,
};
use crysirror_dotnet::clr::Runtime;
use crysirror_image::{
    ImageSurface,
    block_compressed::{self, Block},
    clip_triangle::{self, Cull, Vertex},
    mip_sampler::{Filter, Sampler, Wrap},
};
use glam::{Mat4, Vec2, Vec3, Vec4};
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Program {
    SunDirection,
    Phase,
}

fn program(e: &Engine, m: &MaterialData) -> R<Option<Program>> {
    let Some(s) = m.shader else { return Ok(None) };
    if let Some(&known) = e.gfx()?.moon_programs.get(&s) {
        return Ok(known);
    }
    let w = e.world()?;
    let obj = w.obj(s)?;
    let signature = match obj.name.as_str() {
        "Enviro/MoonShader" => Some((Program::SunDirection, (648, 0x62d68927), (632, 0x0c2aa8d8))),
        "Enviro/MoonShaderPhased" => Some((Program::Phase, (1048, 0x9954364f), (1180, 0x3c24b1de))),
        _ => None,
    };
    let matched=signature.and_then(|(p,vs,ps)| {
        matches!(&obj.kind,Kind::Asset(a) if a.fields.as_ref().is_some_and(|f| crate::native::shader_program::matches_pair(f,vs,ps))).then_some(p)
    });
    drop(w);
    e.gfx()?.moon_programs.insert(s, matched);
    Ok(matched)
}

fn wrap(n: i64) -> R<Wrap> {
    match n {
        0 => Ok(Wrap::Repeat),
        1 => Ok(Wrap::Clamp),
        2 => Ok(Wrap::Mirror),
        3 => Ok(Wrap::MirrorOnce),
        _ => Err(host("unknown offscreen texture wrap mode")),
    }
}

struct Texture {
    levels: Arc<Vec<ImageSurface>>,
    wrap: [Wrap; 2],
    filter: Filter,
    bias: f32,
    srgb: bool,
    bottom_up: bool,
}

fn texture(e: &Engine, id: Option<i32>) -> R<Texture> {
    let Some(id) = id else {
        return Ok(Texture {
            levels: Arc::new(vec![ImageSurface {
                width: 1,
                height: 1,
                rgba: vec![255; 4],
            }]),
            wrap: [Wrap::Repeat; 2],
            filter: Filter::Point,
            bias: 0.,
            srgb: false,
            bottom_up: false,
        });
    };
    let (f, file) = props::component_fields(e, id)?;
    let settings = f.fields("m_TextureSettings");
    let wrap_axis = |k| {
        wrap(
            settings
                .and_then(|s| s.int(k).or_else(|| s.int("m_WrapMode")))
                .unwrap_or(0),
        )
    };
    let wrap = [wrap_axis("m_WrapU")?, wrap_axis("m_WrapV")?];
    let filter = match settings.and_then(|s| s.int("m_FilterMode")).unwrap_or(1) {
        0 => Filter::Point,
        1 => Filter::Bilinear,
        2 => Filter::Trilinear,
        _ => return Err(host("unknown offscreen texture filter")),
    };
    let bias = settings.and_then(|s| s.float("m_MipBias")).unwrap_or(0.) as f32;
    // The published single-level texture stores its rows top down. The BC
    // decoder works in authoring order, where the first row is at V=0.
    let count = f.int("m_MipCount").unwrap_or(1);
    let bc = match f.int("m_TextureFormat") {
        Some(10) => Some(Block::Bc1),
        Some(12) => Some(Block::Bc3),
        _ => None,
    };
    let bottom_up = bc.is_some() && count > 1 && file.is_some();
    let changed = e.gfx()?.mip_chains.contains_key(&id);
    let bottom_up = bottom_up && !changed;
    let levels = if count > 1 && !bottom_up {
        let mut levels = Vec::new();
        let mut used = 0usize;
        for level in 0..i32::try_from(count).map_err(|_|host("offscreen mip count"))? {
            let (w,h) = material::mips::size(e,id,level)?;
            used = used.checked_add(crysirror_image::rgba_len(w as u32,h as u32).map_err(anyhow_err)?)
                .ok_or_else(||host("offscreen mip chain size"))?;
            if used > crysirror_image::MAX_DECODED_BYTES {return Err(host("offscreen mip chain exceeds image budget"));}
            let p = material::mips::published(e,id,level)?;
            levels.push(ImageSurface { width:p.width, height:p.height, rgba:Arc::unwrap_or_clone(p.rgba) });
        }
        Arc::new(levels)
    } else if let (Some(block), Some(file), true) = (bc, file, bottom_up) {
        let cached = e
            .gfx()?
            .offscreen_mips
            .as_ref()
            .filter(|(k, _)| *k == id)
            .map(|(_, v)| v.clone());
        if let Some(levels) = cached {
            levels
        } else {
            let mut width = u32::try_from(f.int("m_Width").unwrap_or(0)).unwrap_or(0);
            let mut height = u32::try_from(f.int("m_Height").unwrap_or(0)).unwrap_or(0);
            if width == 0
                || height == 0
                || count > i64::from(32 - width.max(height).leading_zeros())
            {
                return Err(host("invalid offscreen mip dimensions"));
            }
            let mut total = 0usize;
            let mut sizes = Vec::new();
            for _ in 0..count {
                let len = block.level_bytes(width, height);
                total = total
                    .checked_add(
                        (width as usize)
                            .checked_mul(height as usize)
                            .and_then(|v| v.checked_mul(4))
                            .ok_or_else(|| host("offscreen mip size"))?,
                    )
                    .ok_or_else(|| host("offscreen mip size"))?;
                sizes.push((width, height, len));
                width = (width / 2).max(1);
                height = (height / 2).max(1);
            }
            if total > crysirror_image::MAX_DECODED_BYTES as usize {
                return Err(host("offscreen mip chain exceeds image budget"));
            }
            let bytes = if let Some(s) = f
                .fields("m_StreamData")
                .filter(|s| s.int("size").unwrap_or(0) > 0)
            {
                let size = sizes.iter().map(|t| t.2).sum::<usize>();
                if u64::try_from(s.int("size").unwrap_or(0)).unwrap_or(0) < size as u64 {
                    return Err(host("truncated offscreen mip chain"));
                }
                e.files()?
                    .stream(
                        file,
                        s.string("path").unwrap_or(""),
                        u64::try_from(s.int("offset").unwrap_or(0))
                            .map_err(|_| host("offscreen texture offset"))?,
                        size as u64,
                    )
                    .map_err(anyhow_err)?
            } else if let Some(crate::managed::Value::Bytes(b)) = f.get("image data") {
                b.clone()
            } else {
                return Err(host("offscreen texture bytes missing"));
            };
            let mut source = bytes.as_slice();
            let mut levels = Vec::with_capacity(sizes.len());
            for (w, h, len) in sizes {
                let (prefix, rest) = source
                    .split_at_checked(len)
                    .ok_or_else(|| host("truncated BC mip level"))?;
                levels.push(block_compressed::decode(block, w, h, prefix).map_err(anyhow_err)?);
                source = rest;
            }
            let levels = Arc::new(levels);
            e.gfx()?.offscreen_mips = Some((id, levels.clone()));
            levels
        }
    } else {
        let p =
            material::pixels(e, id)?.ok_or_else(|| host("offscreen mesh has no texture pixels"))?;
        Arc::new(vec![ImageSurface {
            width: p.width,
            height: p.height,
            rgba: std::sync::Arc::unwrap_or_clone(p.rgba),
        }])
    };
    let linear = e.settings()?.quality.color_space == 1;
    let srgb = linear && f.int("m_ColorSpace") == Some(1);
    Ok(Texture {
        levels,
        wrap,
        filter,
        bias,
        srgb,
        bottom_up,
    })
}

enum Shading {
    SunDirection { light: Vec3, tint: Vec3 },
    Phase(f32),
}

fn phase_mask(uv: Vec2, phase: f32) -> f32 {
    let x = uv.x - 0.5;
    let y = uv.y - 0.5;
    let r = (0.25 - y * y).sqrt();
    let width = r * phase.abs();
    let start = width - r;
    let end = width + start;
    if x < start {
        0.0
    } else if x < end && start != end {
        (x - start) / (end - start)
    } else {
        1.0
    }
}

struct Moon {
    mesh: std::sync::Arc<MeshData>,
    group: usize,
    model: Mat4,
    shading: Shading,
    brightness: f32,
    scale: Vec2,
    offset: Vec2,
    texture: Texture,
}

impl Moon {
    fn draw(&self, vp: Mat4, camera_world: Vec3, dst: &mut Pixels, depth: &mut [f32]) -> R<()> {
        let tex = &self.texture;
        let mut sampler = Sampler::new(&tex.levels).map_err(anyhow_err)?;
        sampler.wrap = tex.wrap;
        sampler.filter = tex.filter;
        sampler.bias = tex.bias;
        sampler.srgb = tex.srgb;
        sampler.bottom_up = tex.bottom_up;
        let mesh = &self.mesh;
        let group = &mesh.submeshes[self.group];
        if group.topology != 0 || group.indices.len() % 3 != 0 {
            return Err(host("moon pass requires triangle topology"));
        }
        let mvp = vp * self.model;
        let camera_object = self.model.inverse().transform_point3(camera_world);
        let vertices: Vec<_> = mesh
            .positions
            .iter()
            .enumerate()
            .map(|(i, &pos)| {
                let normal = mesh.normals.get(i).copied().unwrap_or_default();
                let (normal, light) = match self.shading {
                    Shading::SunDirection { light, .. } => {
                        (self.model.transform_vector3(normal), light)
                    }
                    Shading::Phase(phase) => {
                        let eye = (camera_object - pos).normalize_or_zero();
                        (
                            normal,
                            (eye + 10.0 * Vec3::new(phase, -phase.abs(), -phase.abs()))
                                .normalize_or_zero(),
                        )
                    }
                };
                let uv = mesh.uv[0].get(i).copied().unwrap_or_default();
                let uv = Vec2::new(uv.x, uv.y) * self.scale + self.offset;
                Vertex {
                    clip: (mvp * pos.extend(1.)).to_array(),
                    attributes: [
                        normal.x, normal.y, normal.z, uv.x, uv.y, light.x, light.y, light.z,
                    ],
                }
            })
            .collect();
        let cull = if self.model.determinant() < 0. {
            Cull::Clockwise
        } else {
            Cull::CounterClockwise
        };
        for t in group.indices.chunks_exact(3) {
            let vertex = |i: u32| {
                i.checked_add(group.base_vertex)
                    .and_then(|j| vertices.get(j as usize))
                    .copied()
                    .ok_or_else(|| host("moon mesh index out of range"))
            };
            clip_triangle::rasterize(
                [vertex(t[0])?, vertex(t[1])?, vertex(t[2])?],
                dst.width as usize,
                dst.height as usize,
                cull,
                |i, z, a, dx, dy| {
                    if let Some(d) = depth.get_mut(i) {
                        if z > *d {
                            return;
                        }
                        *d = z;
                    }
                    let normal = Vec3::new(a[0], a[1], a[2]);
                    let light = Vec3::new(a[5], a[6], a[7]);
                    let uv = Vec2::new(a[3], a[4]);
                    let texel = sampler.sample(uv.to_array(), [dx[3], dx[4]], [dy[3], dy[4]]);
                    let rgb = Vec3::from_slice(&texel);
                    let pixel = &mut std::sync::Arc::make_mut(&mut dst.rgba)[i * 4..i * 4 + 4];
                    let before = Vec4::new(
                        pixel[0] as f32,
                        pixel[1] as f32,
                        pixel[2] as f32,
                        pixel[3] as f32,
                    ) / 255.;
                    let blended = match self.shading {
                        Shading::SunDirection { tint, .. } => {
                            let intensity =
                                (2. * normal.normalize_or_zero().dot(light)).clamp(0., 1.);
                            before
                                + ((rgb * tint).powf(0.3) * intensity * self.brightness).extend(1.)
                        }
                        Shading::Phase(p) => {
                            let diffuse =
                                normal.dot(light).max(0.).sqrt() * (1. - p.abs()) * 2.5 * rgb;
                            let alpha = (phase_mask(uv, p) * diffuse.dot(Vec3::splat(0.8))).min(1.);
                            let color =
                                (Vec3::ONE - (-diffuse * self.brightness).exp()).max(Vec3::ZERO);
                            color.extend(alpha) * alpha + before * (1. - alpha)
                        }
                    };
                    pixel.copy_from_slice(
                        &blended
                            .to_array()
                            .map(|v| (255. * v.clamp(0., 1.)).round() as u8),
                    );
                },
            );
        }
        Ok(())
    }
}

pub(crate) fn render_meshes_to_target(
    e: &Engine,
    vm: &mut Runtime,
    cam: i32,
    target: i32,
    flags: i32,
) -> R<()> {
    let (cam_fields, _) = props::component_fields(e, cam)?;
    let mask = cam_fields
        .fields("m_CullingMask")
        .and_then(|s| s.int("m_Bits"))
        .or_else(|| cam_fields.int("m_CullingMask"))
        .unwrap_or(-1) as u32;
    let renderers = {
        let w = e.world()?;
        let mut out = Vec::new();
        for &id in &w.order {
            let Ok(o) = w.obj(id) else { continue };
            let Kind::Component(c) = &o.kind else {
                continue;
            };
            if o.class != 23 || !c.enabled || c.fields.bool("m_Enabled") == Some(false) {
                continue;
            }
            let go = w.go(c.go)?;
            if go.scene == crate::native::loader::ASSET_SCENE
                || !(0..32).contains(&go.layer)
                || mask & (1 << go.layer) == 0
                || !w.active_in_hierarchy(c.go)
            {
                continue;
            }
            out.push((id, w.world_matrix(w.transform_of(c.go)?)?));
        }
        out
    };
    let mut draws = Vec::new();
    for (id, model) in renderers {
        let instances = e.gfx()?.renderer_instances.get(&id).cloned();
        let mats = match instances {
            Some(v) => v,
            None => renderer::shared_materials(e, vm, id)?,
        };
        for (group, mat) in mats.into_iter().enumerate() {
            let Some(mat) = mat else { continue };
            let m = material::material(e, vm, mat)?;
            let Some(program) = program(e, &m)? else {
                continue;
            };
            let Some(mid) = renderer::renderer_mesh(e, vm, id)? else {
                continue;
            };
            let mesh = mesh::mesh(e, mid)?;
            if mesh.submeshes.get(group).is_none() {
                continue;
            }
            let g = e.gfx()?;
            let v = |k: &str, d: Vec4| {
                m.colors
                    .get(k)
                    .or_else(|| g.global_vectors.get(k))
                    .copied()
                    .unwrap_or(d)
            };
            let light = (v("_SunPosition", Vec4::ZERO) - v("_MoonPosition", Vec4::ZERO))
                .truncate()
                .normalize_or_zero();
            let tint = v("_Color", Vec4::splat(0.8)).truncate();
            let brightness = m
                .floats
                .get("_Brightness")
                .or_else(|| g.global_floats.get("_Brightness"))
                .copied()
                .unwrap_or(if program == Program::Phase { 0.5 } else { 5. });
            let shading = match program {
                Program::SunDirection => Shading::SunDirection { light, tint },
                Program::Phase => Shading::Phase(
                    m.floats
                        .get("_Phase")
                        .or_else(|| g.global_floats.get("_Phase"))
                        .copied()
                        .unwrap_or(0.),
                ),
            };
            let tex = m.textures.get("_MainTex");
            let tid = tex
                .and_then(|t| t.texture)
                .or_else(|| g.global_textures.get("_MainTex").copied());
            drop(g);
            draws.push(Moon {
                mesh,
                group,
                model,
                shading,
                brightness,
                texture: texture(e, tid)?,
                scale: tex.map_or(Vec2::ONE, |t| t.scale),
                offset: tex.map_or(Vec2::ZERO, |t| t.offset),
            });
        }
    }
    if draws.is_empty() {
        if flags != 4 {
            e.gfx()?.offscreen_depth.remove(&target);
        }
        return Ok(());
    }
    rendertexture::ensure_pixels(e, target)?;
    let (w, h) = {
        let g = e.gfx()?;
        let p = &g.textures[&target];
        (p.width, p.height)
    };
    let view = camera::view_in(e, cam, [0., 0., w as f32, h as f32])?;
    let has_depth = props::get_num(e, target, "m_Depth", 0.)? > 0.;
    let mut g = e.gfx()?;
    let mut depth = g.offscreen_depth.remove(&target).unwrap_or_default();
    if has_depth {
        let len = w as usize * h as usize;
        if depth.len() != len {
            depth
                .try_reserve(len.saturating_sub(depth.len()))
                .map_err(|_| host("offscreen depth allocation failed"))?;
            depth.resize(len, 1.);
        }
        if flags != 4 {
            depth.fill(1.);
        }
    } else {
        depth.clear();
    }
    let revision = g.revision();
    let dst = g
        .textures
        .get_mut(&target)
        .ok_or_else(|| host("missing render target"))?;
    for draw in draws {
        draw.draw(
            view.projection * view.world_to_camera,
            view.world_to_camera.inverse().transform_point3(Vec3::ZERO),
            dst,
            &mut depth,
        )?;
    }
    dst.revision = revision;
    if has_depth {
        g.offscreen_depth.insert(target, depth);
    }
    Ok(())
}
