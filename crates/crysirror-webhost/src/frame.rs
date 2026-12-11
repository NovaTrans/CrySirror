// SPDX-License-Identifier: MPL-2.0
//! Frame submission: the shims' draw records become presenter layers.
use crate::host::{Bridge, DrawRec, ProgramRec};
use anyhow::Result;
use crysirror_core::{image_processing::RgbaImage, state::ClientId};
use crysirror_runtime::layer_presenter::{Draw, Frame as PFrame};
use serde_json::json;
use std::collections::HashMap;
use std::sync::Arc;

/// A 1×1 white image (solid records).
pub const WHITE: u32 = 0x3fff_fff0;
/// A 1×1 transparent image (target clears).
pub const CLEAR: u32 = 0x3fff_fff1;
/// Ids from here on are reserved for engines' fixed images (`FrameCache::fixed`).
pub const ENGINE_FIXED: u32 = 0x3fff_fff2;

type Cache = HashMap<u32, (u64, Arc<RgbaImage>)>;

fn fixed(cache: &mut Cache, client: ClientId, id: u32, rgba: [u8; 4]) -> Result<Arc<RgbaImage>> {
    if let Some((_, p)) = cache.get(&id) {
        return Ok(p.clone());
    }
    let p = Arc::new(RgbaImage::new(client, [1, 1], rgba.to_vec().into())?);
    cache.insert(id, (0, p.clone()));
    Ok(p)
}

/// The published images of this frame's records, for engine records.
pub struct FrameCache<'a> {
    cache: &'a mut Cache,
    client: ClientId,
}
impl FrameCache<'_> {
    /// A 1×1 image under a fixed id (`ENGINE_FIXED` and up).
    pub fn fixed(&mut self, id: u32, rgba: [u8; 4]) -> Result<Arc<RgbaImage>> {
        fixed(self.cache, self.client, id, rgba)
    }
    /// The published pixels of a decoded image (`Bridge::images`).
    pub fn image(&mut self, b: &Bridge, id: u32) -> Result<Option<Arc<RgbaImage>>> {
        let Some(img) = b.images.get(&id) else { return Ok(None) };
        if let Some((_, p)) = self.cache.get(&id) {
            return Ok(Some(p.clone()));
        }
        let p = Arc::new(RgbaImage::new(self.client, [img.surface.width, img.surface.height], img.surface.rgba.clone().into())?);
        self.cache.insert(id, (0, p.clone()));
        Ok(Some(p))
    }
}

/// Converts the frame's draw records into presenter layers. Records keep
/// their stable keys as layer ids; target presenters (kind 3) own a render
/// target and routed records draw into their owner's target, after a
/// clearing record (kind 4) each frame. A backdrop record (kind 5) shows
/// its source rectangle of what the frame has drawn beneath it, through
/// its program (a screen effect); id 1 reads it mipmapped, as a WebGL copy
/// into a power-of-two texture after `generateMipmap` (UV over that canvas); a video record (kind 6) the current
/// picture of a video element (`$media:<id>`, resolved by the adapter to
/// the element's media surface); records of kind 8 and up are the engine's.
pub fn build_frame(b: &mut Bridge, draws: Vec<DrawRec>, programs: Vec<ProgramRec>, size: [u32; 2]) -> Result<PFrame> {
    thread_local! {
        static CACHE: std::cell::RefCell<HashMap<u32, (u64, Arc<RgbaImage>)>> = Default::default();
    }
    let client = b.client;
    let mut out = Vec::with_capacity(draws.len());
    CACHE.with(|cache| -> Result<()> {
        let mut cache = cache.borrow_mut();
        cache.retain(|id, _| *id >= WHITE || b.canvases.contains_key(id) || b.images.contains_key(id));
        let white = fixed(&mut cache, client, WHITE, [255; 4])?;
        let clear = fixed(&mut cache, client, CLEAR, [0; 4])?;
        let dump = std::env::var_os("CRYSIRROR_RMMV_DUMP").is_some();
        for (n, d) in draws.into_iter().enumerate() {
            if dump {
                log::info!("rec {n}: kind {} id {} src {:?} m {:?} alpha {} blend {} key {} out {:?} prog {:?} clip {:?}", d.kind, d.id, d.src, d.m, d.alpha, d.blend, d.key, d.output, d.program, d.clip);
            }
            if d.kind >= 8 {
                // Engine records (`Engine::frame_record`), e.g. projected meshes.
                let engine = b.engine.clone();
                if let Some(draw) = engine.frame_record(b, &mut FrameCache { cache: &mut cache, client }, &d, n, &programs)? {
                    out.push(draw);
                }
                continue;
            }
            let (id, version, pixels) = match d.kind {
                0 => {
                    let Some(c) = b.canvases.get(&d.id) else { continue };
                    if c.width() == 0 || c.height() == 0 {
                        continue;
                    }
                    let entry = match cache.get(&d.id) {
                        Some((v, p)) if *v == c.version => p.clone(),
                        _ => {
                            let p = Arc::new(RgbaImage::new(client, [c.width(), c.height()], c.to_rgba().into())?);
                            cache.insert(d.id, (c.version, p.clone()));
                            p
                        }
                    };
                    (d.id, c.version, entry)
                }
                1 => {
                    let Some(i) = b.images.get(&d.id) else { continue };
                    let entry = match cache.get(&d.id) {
                        Some((_, p)) => p.clone(),
                        None => {
                            let p = Arc::new(RgbaImage::new(client, [i.surface.width, i.surface.height], i.surface.rgba.clone().into())?);
                            cache.insert(d.id, (0, p.clone()));
                            p
                        }
                    };
                    (d.id, 0, entry)
                }
                4 => (CLEAR, 0, clear.clone()),
                _ => (WHITE, 0, white.clone()),
            };
            let [iw, ih] = pixels_size(&pixels);
            let [sx, sy, sw, sh] = d.src;
            if sw <= 0. || sh <= 0. || (d.alpha <= 0. && d.kind != 4) {
                continue;
            }
            let [a, bb, c, dd, tx, ty] = d.m;
            if !(a * dd - bb * c).is_normal() {
                continue;
            }
            let video = (d.kind == 6).then(|| b.videos.get(&d.id).copied()).flatten();
            if d.kind == 6 && video.is_none() {
                continue;
            }
            // A mipmapped backdrop (id 1) addresses its power-of-two canvas.
            let canvas = if d.kind == 5 && d.id == 1 { size.map(|v| v.max(1).next_power_of_two()) } else { size };
            let uv = match d.kind {
                5 => [sx / canvas[0] as f32, sy / canvas[1] as f32, (sx + sw) / canvas[0] as f32, (sy + sh) / canvas[1] as f32],
                6 => {
                    let [vw, vh] = video.unwrap_or([1, 1]).map(|v| v.max(1) as f32);
                    [sx / vw, sy / vh, (sx + sw) / vw, (sy + sh) / vh]
                }
                2.. => [0., 0., 1., 1.],
                _ => [sx / iw as f32, sy / ih as f32, (sx + sw) / iw as f32, (sy + sh) / ih as f32],
            };
            let mut style = json!({"transform": {"local_matrix": [a, bb, 0., 0., c, dd, 0., 0., 0., 0., 1., 0., tx, ty, 0., 1.]}});
            match d.blend {
                1 => style["blend"] = json!("add"),
                2 => style["blend"] = json!("multiply"),
                3 => style["blend"] = json!("screen"),
                4 => style["blend"] = json!("subtract"),
                5 => style["blend"] = json!("destination_out"),
                _ => {}
            }
            if d.kind == 4 {
                style["blend"] = json!("destination_in");
            }
            if d.kind == 5 {
                if d.output.is_some() {
                    // Backdrops exist only in the top-level frame.
                    anyhow::bail!("backdrop record {n} inside a render target");
                }
                style["paint"] = if d.id == 1 {
                    json!({"kind": "backdrop", "mip_canvas": [canvas[0] as f32 / size[0].max(1) as f32, canvas[1] as f32 / size[1].max(1) as f32]})
                } else {
                    json!({"kind": "backdrop"})
                };
            }
            if d.kind == 6 {
                style["paint"] = json!({"kind": "image", "asset": format!("$media:{}", d.id)});
            }
            let tint = d.tint & 0xff_ffff;
            let mut extra = Vec::new();
            if d.kind == 3 {
                style["render_target"] = json!([sw.round() as u32, sh.round() as u32]);
                if let Some(p) = d.program.and_then(|i| programs.get(i)) {
                    style["filter"] = json!({"program": {"glsl": p.glsl, "params": p.params}});
                }
            } else if let Some(p) = d.program.and_then(|i| programs.get(i)) {
                // A program over the record's own image; its further samplers
                // are this frame's canvases and images.
                let mut images = Vec::new();
                for &(kind, image) in &p.images {
                    let pixels = match kind {
                        0 => {
                            let Some(c) = b.canvases.get(&image) else { continue };
                            match cache.get(&image) {
                                Some((v, p)) if *v == c.version => (c.version, p.clone()),
                                _ => {
                                    let p = Arc::new(RgbaImage::new(client, [c.width().max(1), c.height().max(1)], c.to_rgba().into())?);
                                    cache.insert(image, (c.version, p.clone()));
                                    (c.version, p)
                                }
                            }
                        }
                        _ => {
                            let Some(i) = b.images.get(&image) else { continue };
                            match cache.get(&image) {
                                Some((_, p)) => (0, p.clone()),
                                None => {
                                    let p = Arc::new(RgbaImage::new(client, [i.surface.width, i.surface.height], i.surface.rgba.clone().into())?);
                                    cache.insert(image, (0, p.clone()));
                                    (0, p)
                                }
                            }
                        }
                    };
                    images.push(if image == id { "$bitmap".to_owned() } else { format!("$image:{image}") });
                    if image != id && !extra.iter().any(|e: &crysirror_runtime::layer_presenter::ExtraImage| e.bitmap == image) {
                        extra.push(crysirror_runtime::layer_presenter::ExtraImage { bitmap: image, version: pixels.0, pixels: pixels.1 });
                    }
                }
                style["filter"] = json!({"program": {"glsl": p.glsl, "params": p.params, "images": images}});
            } else if tint != 0xff_ffff {
                style["filter"] = json!({"multiply": [((tint >> 16) & 255) as f32 / 255., ((tint >> 8) & 255) as f32 / 255., (tint & 255) as f32 / 255.]});
            }
            if let Some(o) = d.output {
                style["output"] = json!(o);
            }
            if let Some(cl) = d.clip {
                style["viewport_clip"] = json!(cl);
            }
            if d.repeat {
                style["sampling"] = json!({"linear": false, "address_u": "repeat", "address_v": "repeat"});
            } else if d.nearest {
                style["sampling"] = json!({"linear": false});
            }
            out.push(Draw { extra,
                id: d.key,
                bitmap: id,
                version,
                pixels,
                rect: [0, 0, sw.round().max(1.) as i32, sh.round().max(1.) as i32],
                uv,
                order: [0, n as i32],
                opacity: if d.kind == 4 { 255 } else { (d.alpha.clamp(0., 1.) * 255.).round() as u8 },
                style: Some(style),
            });
        }
        Ok(())
    })?;
    let engine = b.engine.clone();
    engine.frame_done(b);
    Ok(PFrame { rule: None, size, freeze: false, frozen_alpha: 0, brightness: 255, rate: 60, draws: out })
}
fn pixels_size(p: &Arc<RgbaImage>) -> [u32; 2] {
    use crysirror_core::image_processing::ImageResource;
    p.size()
}
