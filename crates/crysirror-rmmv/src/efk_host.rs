// SPDX-License-Identifier: MPL-2.0
//! MZ's Effekseer runtime on the shared host: the `efk` native op and the
//! projected-mesh frame records (kind 8) it produces.
use crate::effects::{self, Effects};
use anyhow::{Result, bail};
use boa_engine::object::builtins::JsArray;
use boa_engine::{Context, JsResult, JsValue, js_string};
use crysirror_runtime::layer_presenter::{Draw, ExtraImage};
use crysirror_webhost::frame::{ENGINE_FIXED, FrameCache};
use crysirror_webhost::host::{Bridge, DrawRec, err, num, s, with};
use serde_json::json;
use std::sync::Arc;

/// Effekseer's normal proxy texture.
const NORMAL: u32 = ENGINE_FIXED;
/// A null texture as WebGL samples it.
const BLACK: u32 = ENGINE_FIXED + 1;
const WHITE: u32 = crysirror_webhost::frame::WHITE;

fn efx(b: &mut Bridge) -> Result<&mut Effects> {
    b.ext_mut::<Effects>()
}

/// The decoded image of an Effekseer texture URL, cached per URL; None when
/// it cannot be decoded.
fn efk_image(b: &mut Bridge, url: &str) -> Result<Option<u32>> {
    if let Some(i) = efx(b)?.textures.get(url) {
        return Ok(*i);
    }
    let decoded = b.read(url).ok().and_then(|bytes| crysirror_image::decode_standard(&bytes).ok());
    let i = match decoded {
        Some(surface) => {
            let source = crysirror_image::canvas2d::Source::from_surface(&surface)?;
            let i = b.alloc_id();
            b.images.insert(i, crysirror_webhost::host::Img { surface: Arc::new(surface), source });
            Some(i)
        }
        None => {
            log::warn!("Effekseer texture {url} could not be decoded; drawn with the original's proxy texture");
            None
        }
    };
    efx(b)?.textures.insert(url.to_owned(), i);
    Ok(i)
}

/// An Effekseer texture's published image, or the 1×1 proxy.
fn published(b: &mut Bridge, cache: &mut FrameCache, url: Option<&str>, proxy: u32, rgba: [u8; 4]) -> Result<(u32, Arc<crysirror_core::image_processing::RgbaImage>)> {
    let image = match url {
        Some(url) => efk_image(b, url)?,
        None => None,
    };
    if let Some(i) = image
        && let Some(p) = cache.image(b, i)?
    {
        return Ok((i, p));
    }
    Ok((proxy, cache.fixed(proxy, rgba)?))
}

/// A record of kind 8: an Effekseer mesh part (`efk draw`), projected
/// triangles in a viewport-sized local canvas, textured with the effect's image.
pub(crate) fn mesh_record(b: &mut Bridge, cache: &mut FrameCache, d: &DrawRec, n: usize) -> Result<Option<Draw>> {
    if d.kind != 8 {
        return Ok(None);
    }
    let Some((images, mut frame)) = efx(b)?.meshes.get(&d.id).and_then(|p| p.get(d.src[0] as usize)).map(|p| (p.images.clone(), p.frame.clone())) else { return Ok(None) };
    // The first program image is the draw's bitmap, the others
    // extra images; proxies are shared 1×1 images.
    let mut resolved = Vec::with_capacity(images.len());
    for image in &images {
        let (url, rgba) = match image {
            effects::ImageRef::Url(url, rgba) => (Some(url.as_str()), *rgba),
            effects::ImageRef::Proxy(rgba) => (None, *rgba),
        };
        let proxy = match rgba {
            [255, 255, 255, 255] => WHITE,
            [0, 0, 0, 255] => BLACK,
            _ => NORMAL,
        };
        resolved.push(published(b, cache, url, proxy, rgba)?);
    }
    let Some((bitmap, pixels)) = resolved.first().cloned() else { return Ok(None) };
    let mut extra: Vec<ExtraImage> = Vec::new();
    for (id, pixels) in &resolved[1..] {
        if *id != bitmap && !extra.iter().any(|e| e.bitmap == *id) {
            extra.push(ExtraImage { bitmap: *id, version: 0, pixels: pixels.clone() });
        }
    }
    for image in frame.parts.iter_mut().filter_map(|p| p.program.as_mut()).flat_map(|p| &mut p.images) {
        let k = image.asset.as_deref().and_then(|a| a.strip_prefix("$img")).and_then(|k| k.parse::<usize>().ok());
        if let Some((id, _)) = k.and_then(|k| resolved.get(k)) {
            image.asset = Some(if *id == bitmap { "$bitmap".to_owned() } else { format!("$image:{id}") });
        }
    }
    let [a, bb, c, dd, tx, ty] = d.m;
    let mut style = json!({
        "transform": {"local_matrix": [a, bb, 0., 0., c, dd, 0., 0., 0., 0., 1., 0., tx, ty, 0., 1.]},
        "paint": {"kind": "projected_mesh", "frame": frame},
    });
    if let Some(o) = d.output {
        style["output"] = json!(o);
    }
    if let Some(cl) = d.clip {
        style["viewport_clip"] = json!(cl);
    }
    let [w, h] = frame.size;
    Ok(Some(Draw {
        extra,
        id: d.key,
        bitmap,
        version: 0,
        pixels,
        rect: [0, 0, w.round().max(1.) as i32, h.round().max(1.) as i32],
        uv: [0., 0., 1., 1.],
        order: [0, n as i32],
        opacity: (d.alpha.clamp(0., 1.) * 255.).round() as u8,
        style: Some(style),
    }))
}

/// MZ's Effekseer runtime (effekseer.min.js over effekseer.wasm):
/// `efk(action, ...)`. Context calls pass the context id first.
pub(crate) fn efk_op(a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let action = s(a, 0, ctx)?;
    let undefined = |r: anyhow::Result<()>| r.map(|_| JsValue::undefined());
    match action.as_str() {
        "load" => {
            let url = s(a, 1, ctx)?;
            let scale = a.get(2).and_then(|v| v.as_number()).unwrap_or(1.) as f32;
            let r = with(|b| {
                let mut efk = std::mem::take(b.ext_mut::<Effects>()?);
                let r = efk.load(&url, scale, &|u: &str| b.read(u));
                *b.ext_mut::<Effects>()? = efk;
                Ok(r)
            })
            .map_err(err)?;
            use crate::effects::LoadOutcome;
            // [kind, value]: 0 loaded (id), 1 not found (url), 2 never, 3 trap.
            let (kind, value): (u32, JsValue) = match r {
                LoadOutcome::Loaded(id) => (0, id.into()),
                LoadOutcome::NotFound(u) => (1, js_string!(u.as_str()).into()),
                LoadOutcome::Never(m) => {
                    log::warn!("{m}");
                    (2, js_string!(m.as_str()).into())
                }
                LoadOutcome::Trap(m) => {
                    log::warn!("{m}");
                    (3, js_string!(m.as_str()).into())
                }
            };
            return Ok(JsArray::from_iter([JsValue::from(kind), value], ctx).into());
        }
        "release" => return undefined(with(|b| Ok(efx(b)?.release(num(a, 1) as u32)))).map_err(err),
        "create" => return Ok(with(|b| efx(b)?.create_context(num(a, 1).max(1.) as usize)).map_err(err)?.into()),
        "colorImages" => {
            let paths = with(|b| Ok(efx(b)?.color_images(num(a, 1) as u32))).map_err(err)?;
            let list: Vec<JsValue> = paths.iter().map(|p| js_string!(p.as_str()).into()).collect();
            return Ok(JsArray::from_iter(list, ctx).into());
        }
        _ => {}
    }
    let cid = num(a, 1) as u32;
    let a = &a[1..];
    // Arguments as cwrap's "number" parameters receive them: ToNumber for
    // floats (a missing one is NaN), ToInt32 of that for integers.
    let mut f = Vec::with_capacity(a.len());
    for v in a {
        f.push(if v.is_object() { f64::NAN } else { v.to_number(ctx)? });
    }
    let fl = |i: usize| f.get(i).copied().unwrap_or(f64::NAN) as f32;
    let int = |i: usize| {
        let v = f.get(i).copied().unwrap_or(f64::NAN);
        if v.is_finite() { v.trunc().rem_euclid(4_294_967_296.) as u32 as i32 } else { 0 }
    };
    let h = int(1);
    let v3 = |i: usize| glam::Vec3::new(fl(i), fl(i + 1), fl(i + 2));
    let matrix = |at: usize, ctx: &mut Context| -> JsResult<[f32; 16]> {
        let mut m = [0f32; 16];
        if let Some(o) = a.get(at).and_then(|v| v.as_object()) {
            for (i, slot) in m.iter_mut().enumerate() {
                *slot = o.get(i, ctx)?.to_number(ctx)? as f32;
            }
        }
        Ok(m)
    };
    match action.as_str() {
        "releaseContext" => undefined(with(|b| Ok(efx(b)?.release_context(cid)))).map_err(err),
        "play" => Ok(with(|b| efx(b)?.play(cid, int(1) as u32, v3(2))).map_err(err)?.into()),
        "update" | "updateHandle" | "beginUpdate" | "endUpdate" => undefined(with(|b| {
            match action.as_str() {
                "update" => efx(b)?.update(cid, fl(1))?,
                "updateHandle" => efx(b)?.update_handle(cid, h, fl(2))?,
                "beginUpdate" => efx(b)?.begin_update(cid)?,
                _ => efx(b)?.end_update(cid)?,
            }
            // Effect sounds (EffekseerSoundAL voices) on host channels.
            for action in std::mem::take(&mut efx(b)?.audio) {
                b.exchange(crysirror_webhost::Event::Audio(action))?;
            }
            Ok(())
        }))
        .map_err(err),
        "matrix" => {
            let m = matrix(2, ctx)?;
            undefined(with(|b| efx(b)?.set_matrix(cid, int(1) as u32, m))).map_err(err)
        }
        "handleMatrix" => {
            // ArrayToMatrix43: the first three columns of each row.
            let m = matrix(2, ctx)?;
            let m43 = crysirror_effekseer::math::Mat43 { m: std::array::from_fn(|r| std::array::from_fn(|c| m[r * 4 + c])) };
            undefined(with(|b| Ok(efx(b)?.manager(cid)?.set_matrix(h, m43)))).map_err(err)
        }
        "perspective" => undefined(with(|b| efx(b)?.set_perspective(cid, fl(1), fl(2), fl(3), fl(4)))).map_err(err),
        "orthographic" => undefined(with(|b| efx(b)?.set_orthographic(cid, fl(1), fl(2), fl(3), fl(4)))).map_err(err),
        "lookAt" => undefined(with(|b| efx(b)?.set_look_at(cid, v3(1), v3(4), v3(7)))).map_err(err),
        "draw" => {
            let size = [num(a, 2).max(1.) as f32, num(a, 3).max(1.) as f32];
            match with(|b| efx(b)?.draw(cid, h, size)).map_err(err)? {
                Some((id, n)) => Ok(JsArray::from_iter([JsValue::from(id), JsValue::from(n as u32)], ctx).into()),
                None => Ok(JsValue::null()),
            }
        }
        "handles" => {
            let list = with(|b| Ok(efx(b)?.manager(cid)?.handles())).map_err(err)?;
            Ok(JsArray::from_iter(list.into_iter().map(JsValue::from), ctx).into())
        }
        "exists" => Ok(with(|b| Ok(efx(b)?.manager(cid)?.exists(h))).map_err(err)?.into()),
        "getDynamicInput" => Ok(f64::from(with(|b| Ok(efx(b)?.manager(cid)?.dynamic_input(h, int(2)))).map_err(err)?).into()),
        "rest" => Ok(with(|b| Ok(efx(b)?.manager(cid)?.rest_instance_count())).map_err(err)?.into()),
        _ => undefined(with(|b| {
            let m = efx(b)?.manager(cid)?;
            match action.as_str() {
                "stopAll" => m.stop_all(),
                "stop" => m.stop(h),
                "stopRoot" => m.stop_root(h),
                "location" => m.set_location(h, v3(2)),
                "rotation" => m.set_rotation(h, fl(2), fl(3), fl(4)),
                "scale" => m.set_scale(h, v3(2)),
                "speed" => m.set_speed(h, fl(2)),
                "paused" => m.set_paused(h, int(2) != 0),
                "shown" => m.set_shown(h, int(2) != 0),
                "targetLocation" => m.set_target_location(h, v3(2)),
                // effekseer.js omits the value: NaN.
                "dynamicInput" => m.set_dynamic_input(h, int(2), fl(3)),
                other => bail!("Effekseer context call {other} is not implemented"),
            }
            Ok(())
        }))
        .map_err(err),
    }
}
