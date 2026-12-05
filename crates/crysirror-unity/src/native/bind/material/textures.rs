// SPDX-License-Identifier: MPL-2.0
//! The rest of Texture2D and ImageConversion: mip streaming state, the
//! built-in solid textures, raw texel data, SetPixelData, atlas packing and
//! JPG/TGA/EXR encoding.
//!
//! Textures are fully resident (no mip streaming), so requested and loaded
//! mip levels are reported as level 0 and requests are kept for read-back.
//! Raw data is the serialized image data of an unmodified texture, or the
//! CPU pixels re-encoded for uncompressed 8-bit formats; compressed formats
//! cannot be re-encoded and fail visibly.
use super::*;
use super::volume::decode_texels;
use std::collections::HashMap;

#[derive(Default)]
struct State {
    requested: HashMap<i32, i32>,
    minimum: HashMap<i32, i32>,
    load_all: HashMap<i32, bool>,
    solids: HashMap<&'static str, i32>,
}

fn state() -> R<std::sync::MutexGuard<'static, State>> {
    static STATE: std::sync::OnceLock<std::sync::Mutex<State>> = std::sync::OnceLock::new();
    STATE.get_or_init(Default::default).lock().map_err(|_| host("texture state lock"))
}

/// A built-in 4x4 solid texture with Unity's default-texture colour.
fn named_solid(e: &Engine, vm: &mut Runtime, name: &'static str, unity_name: &str, linear: bool) -> R<Value> {
    if let Some(&id) = state()?.solids.get(name) {
        return e.world()?.wrapper(id);
    }
    let c = crate::shader::default_texture_value(name);
    let ty = e.managed_type(vm, "UnityEngine.Texture2D")?;
    let obj = vm.new_object(&ty)?;
    let id = create_texture(e, vm, &Value::Object(obj), 4, 4, 4)?;
    {
        let mut g = e.gfx()?;
        if let Some(p) = g.textures.get_mut(&id) {
            let px = c.map(|v| (v * 255.0).round() as u8);
            for chunk in std::sync::Arc::make_mut(&mut p.rgba).chunks_mut(4) {
                chunk.copy_from_slice(&px);
            }
        }
    }
    e.world()?.obj_mut(id)?.name = unity_name.to_owned();
    let _ = linear;
    state()?.solids.insert(name, id);
    e.world()?.wrapper(id)
}

/// Rows of an RGBA8 surface flipped between top-down and Unity's bottom-up.
pub(crate) fn flip_rows(rgba: &[u8], width: u32, height: u32) -> Vec<u8> {
    let row = width as usize * 4;
    let mut out = Vec::with_capacity(rgba.len());
    for y in (0..height as usize).rev() {
        out.extend_from_slice(&rgba[y * row..(y + 1) * row]);
    }
    out
}

/// Encode bottom-up RGBA8 texels into an uncompressed 8-bit TextureFormat.
pub(crate) fn encode_texels(rgba: &[u8], format: i32) -> R<Vec<u8>> {
    let px = rgba.chunks_exact(4);
    Ok(match format {
        1 => px.map(|p| p[3]).collect(),
        3 => px.flat_map(|p| [p[0], p[1], p[2]]).collect(),
        4 => rgba.to_vec(),
        5 => px.flat_map(|p| [p[3], p[0], p[1], p[2]]).collect(),
        14 => px.flat_map(|p| [p[2], p[1], p[0], p[3]]).collect(),
        63 => px.map(|p| p[0]).collect(),
        _ => return Err(host(format!("raw texture data for TextureFormat {format} cannot be re-encoded from decoded pixels"))),
    })
}

fn raw_data(e: &Engine, id: i32) -> R<Vec<u8>> {
    require_readable(e, id)?;
    let edited = e.gfx()?.texture_edits.contains_key(&id);
    let (fields, _) = asset_fields(e, id)?;
    if !edited
        && let Some(managed::Value::Bytes(b)) = fields.get("image data")
        && !b.is_empty()
    {
        return Ok(b.clone());
    }
    let p = cpu_pixels(e, id)?;
    let format = fields.int("m_TextureFormat").unwrap_or(4) as i32;
    encode_texels(&flip_rows(&p.rgba, p.width, p.height), format)
}

fn surface(e: &Engine, id: i32) -> R<crysirror_image::ImageSurface> {
    let p = cpu_pixels(e, id)?;
    Ok(crysirror_image::ImageSurface { width: p.width, height: p.height, rgba: std::sync::Arc::unwrap_or_clone(p.rgba) })
}

fn bytes_out(vm: &mut Runtime, bytes: Vec<u8>) -> R<Option<Value>> {
    Ok(Some(Value::Object(vm.new_byte_array(bytes)?)))
}

fn exr(s: &crysirror_image::ImageSurface, flags: i32) -> R<Vec<u8>> {
    let px: Vec<[f32; 4]> = s.rgba.chunks_exact(4).map(|p| std::array::from_fn(|i| f32::from(p[i]) / 255.0)).collect();
    // Texture2D.EXRFlags.OutputAsFloat = 1; compression flags select an
    // encoding only, and the file is written uncompressed.
    crysirror_image::encode_exr(s.width, s.height, &px, flags & 1 != 0).map_err(anyhow_err)
}

/// Shelf packing of `sizes` (width, height) with `padding` into a square of
/// side `atlas`; `None` for entries that do not fit.
fn shelf_pack(sizes: &[(i32, i32)], padding: i32, atlas: i32) -> Vec<Option<[i32; 4]>> {
    let mut order: Vec<usize> = (0..sizes.len()).collect();
    order.sort_by_key(|&i| std::cmp::Reverse(sizes[i].1));
    let mut out = vec![None; sizes.len()];
    let (mut x, mut y, mut shelf) = (0, 0, 0);
    for i in order {
        let (w, h) = sizes[i];
        if x + w > atlas {
            x = 0;
            y += shelf + padding;
            shelf = 0;
        }
        if x + w <= atlas && y + h <= atlas {
            out[i] = Some([x, y, w, h]);
            x += w + padding;
            shelf = shelf.max(h);
        }
    }
    out
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    const T2: &str = "UnityEngine.Texture2D";
    // ---- Mip streaming: every level is resident ----
    for name in ["get_calculatedMipmapLevel", "get_desiredMipmapLevel", "get_loadedMipmapLevel", "get_loadingMipmapLevel"] {
        for owner in [T2, "UnityEngine.Cubemap"] {
            on(vm, e, owner, &[name], 0, false, |_, _, _| Ok(Some(Value::I32(0))));
        }
    }
    for owner in [T2, "UnityEngine.Cubemap"] {
        on(vm, e, owner, &["get_requestedMipmapLevel"], 0, false, |e, _, a| { let id = e.world()?.id(&a[0])?; Ok(Some(Value::I32(*state()?.requested.get(&id).unwrap_or(&0)))) });
        on(vm, e, owner, &["set_requestedMipmapLevel"], 1, false, |e, _, a| { let id = e.world()?.id(&a[0])?; state()?.requested.insert(id, a[1].as_i32()?); Ok(None) });
        on(vm, e, owner, &["ClearRequestedMipmapLevel"], 0, false, |e, _, a| { let id = e.world()?.id(&a[0])?; state()?.requested.remove(&id); Ok(None) });
        on(vm, e, owner, &["IsRequestedMipmapLevelLoaded"], 0, false, |_, _, _| Ok(boolean(true)));
        on(vm, e, owner, &["get_loadAllMips"], 0, false, |e, _, a| { let id = e.world()?.id(&a[0])?; Ok(boolean(*state()?.load_all.get(&id).unwrap_or(&false))) });
        on(vm, e, owner, &["set_loadAllMips"], 1, false, |e, _, a| { let id = e.world()?.id(&a[0])?; state()?.load_all.insert(id, bool_arg(&a[1])?); Ok(None) });
        table(vm, e, owner, &[
            ("streamingMipmaps", "m_StreamingMipmaps", P::Bool(false)),
            ("streamingMipmapsPriority", "m_StreamingMipmapsPriority", P::Int(0)),
        ]);
    }
    on(vm, e, T2, &["get_minimumMipmapLevel"], 0, false, |e, _, a| { let id = e.world()?.id(&a[0])?; Ok(Some(Value::I32(*state()?.minimum.get(&id).unwrap_or(&0)))) });
    on(vm, e, T2, &["set_minimumMipmapLevel"], 1, false, |e, _, a| { let id = e.world()?.id(&a[0])?; state()?.minimum.insert(id, a[1].as_i32()?); Ok(None) });
    on(vm, e, T2, &["ClearMinimumMipmapLevel"], 0, false, |e, _, a| { let id = e.world()?.id(&a[0])?; state()?.minimum.remove(&id); Ok(None) });
    on(vm, e, T2, &["get_isPreProcessed"], 0, false, |_, _, _| Ok(boolean(false)));

    // ---- Built-in solid textures ----
    on(vm, e, T2, &["get_grayTexture"], 0, true, |e, vm, _| named_solid(e, vm, "gray", "UnityGrey", false).map(Some));
    on(vm, e, T2, &["get_linearGrayTexture"], 0, true, |e, vm, _| named_solid(e, vm, "lineargray", "UnityLinearGrey", true).map(Some));
    on(vm, e, T2, &["get_normalTexture"], 0, true, |e, vm, _| named_solid(e, vm, "bump", "UnityNormalMap", true).map(Some));
    on(vm, e, T2, &["get_redTexture"], 0, true, |e, vm, _| named_solid(e, vm, "red", "UnityRed", false).map(Some));

    // ---- Raw data ----
    on(vm, e, T2, &["GetRawTextureData"], 0, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let bytes = raw_data(e, id)?;
        bytes_out(vm, bytes)
    });
    on(vm, e, T2, &["GetRawImageDataSize"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(Some(Value::I32(raw_data(e, id)?.len() as i32)))
    });
    on(vm, e, T2, &["SetPixelDataImplArray"], 5, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        require_readable(e, id)?;
        if a[2].as_i32()? != 0 {
            return Err(host("Texture2D.SetPixelData: only mip 0 is stored (textures keep no CPU mip chain)"));
        }
        let element = a[3].as_i32()?.max(1) as usize;
        let start = usize::try_from(a[5].as_i32()?).map_err(|_| host("SetPixelData start index"))? * element;
        let bytes = super::volume::array_bytes(vm, &a[1])?;
        let bytes = bytes.get(start..).ok_or_else(|| host("SetPixelData start index out of range"))?;
        let (w, h) = texture_size(e, id)?;
        let format = asset_fields(e, id)?.0.int("m_TextureFormat").unwrap_or(4) as i32;
        let texels = decode_texels(bytes, format, (w * h).max(0) as usize)?;
        write_block(e, id, 0, 0, w, h, &texels)?;
        Ok(boolean(true))
    });
    // A compressed copy decodes to the same pixels here.
    on(vm, e, T2, &["INTERNAL_CALL_Compress"], 2, true, |_, _, _| Ok(None));

    // ---- Atlases ----
    let atlas_rects = |e: &Engine, vm: &mut Runtime, sizes: &Value, padding: i32, atlas: i32| -> R<Vec<[f32; 4]>> {
        let items = if sizes.is_null() { Vec::new() } else { vm.array_values(sizes)? };
        let sizes = items.iter().map(|v| e.layouts.vec2(vm, v).map(|s| (s.x.round() as i32, s.y.round() as i32))).collect::<R<Vec<_>>>()?;
        Ok(shelf_pack(&sizes, padding, atlas).into_iter().map(|r| r.map_or([0.0; 4], |r| r.map(|v| v as f32))).collect())
    };
    on(vm, e, T2, &["GenerateAtlasImpl"], 4, true, move |e, vm, a| {
        let rects = atlas_rects(e, vm, &a[0], a[1].as_i32()?, a[2].as_i32()?)?;
        let values = rects.into_iter().map(|r| e.layouts.new_rect(vm, r)).collect::<R<Vec<_>>>()?;
        let ty = e.managed_type(vm, "UnityEngine.Rect")?;
        let array = Value::Object(vm.new_array(ty, values)?);
        crate::native::math::put(vm, &a[3], array)?;
        Ok(None)
    });
    on(vm, e, T2, &["GenerateAtlasInternal"], 4, true, move |e, vm, a| {
        let rects = atlas_rects(e, vm, &a[0], a[1].as_i32()?, a[2].as_i32()?)?;
        let values = rects.into_iter().map(|r| e.layouts.new_rect(vm, r)).collect::<R<Vec<_>>>()?;
        if let Value::Object(l) = &a[3] {
            vm.list_assign(*l, values)?;
        }
        Ok(None)
    });
    // PackTextures: shelf-pack into the smallest power-of-two square up to
    // the maximum, halving every source when they do not fit.
    on(vm, e, T2, &["PackTextures"], 4, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let padding = a[2].as_i32()?.max(0);
        let max = a[3].as_i32()?.clamp(1, 16384);
        let sources = if a[1].is_null() { Vec::new() } else { vm.array_values(&a[1])? };
        let mut surfaces = Vec::with_capacity(sources.len());
        for s in &sources {
            let sid = e.world()?.id(s)?;
            surfaces.push(surface(e, sid)?);
        }
        let mut scale = 1u32;
        let (side, rects) = loop {
            let sizes: Vec<(i32, i32)> = surfaces.iter().map(|s| ((s.width / scale).max(1) as i32, (s.height / scale).max(1) as i32)).collect();
            let mut side = 1;
            let fit = loop {
                let r = shelf_pack(&sizes, padding, side);
                if r.iter().all(Option::is_some) || side >= max {
                    break r;
                }
                side = (side * 2).min(max);
            };
            if fit.iter().all(Option::is_some) || scale >= 1 << 14 {
                break (side, fit);
            }
            scale *= 2;
        };
        let mut atlas = vec![0u8; (side * side * 4) as usize];
        for (s, r) in surfaces.iter().zip(&rects) {
            let Some([x, y, w, h]) = *r else { continue };
            // Nearest sampling of the (possibly halved) source, bottom-up.
            for j in 0..h {
                for i in 0..w {
                    let sx = (i as u32 * s.width / w as u32).min(s.width - 1);
                    let sy = (j as u32 * s.height / h as u32).min(s.height - 1);
                    let src = (((s.height - 1 - sy) * s.width + sx) * 4) as usize;
                    let (tx, ty) = (x + i, y + j);
                    let dst = (((side - 1 - ty) * side + tx) * 4) as usize;
                    atlas[dst..dst + 4].copy_from_slice(&s.rgba[src..src + 4]);
                }
            }
        }
        {
            let mut g = e.gfx()?;
            let revision = g.revision();
            g.texture_edits.remove(&id);
            g.textures.insert(id, Pixels { width: side as u32, height: side as u32, rgba: atlas.into(), revision });
        }
        props::update_fields(e, id, |f| {
            props::set_field(f, "m_Width", managed::Value::Int(i64::from(side)));
            props::set_field(f, "m_Height", managed::Value::Int(i64::from(side)));
            if bool_arg(&a[4]).unwrap_or(false) {
                props::set_field(f, "m_IsReadable", managed::Value::Bool(false));
            }
        })?;
        let n = side as f32;
        let values = rects.iter().map(|r| e.layouts.new_rect(vm, r.map_or([0.0; 4], |[x, y, w, h]| [x as f32 / n, y as f32 / n, w as f32 / n, h as f32 / n]))).collect::<R<Vec<_>>>()?;
        let ty = e.managed_type(vm, "UnityEngine.Rect")?;
        Ok(Some(Value::Object(vm.new_array(ty, values)?)))
    });

    // ---- Encoding ----
    const IC: &str = "UnityEngine.ImageConversion";
    on(vm, e, IC, &["EncodeToJPG"], 2, true, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let s = surface(e, id)?;
        let jpg = crysirror_image::encode_jpeg(&s, a[1].as_i32()?.clamp(1, 100) as u8).map_err(anyhow_err)?;
        bytes_out(vm, jpg)
    });
    on(vm, e, IC, &["EncodeToTGA"], 1, true, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let tga = crysirror_image::encode_tga(&surface(e, id)?).map_err(anyhow_err)?;
        bytes_out(vm, tga)
    });
    on(vm, e, IC, &["EncodeToEXR"], 2, true, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let out = exr(&surface(e, id)?, a[1].as_i32()?)?;
        bytes_out(vm, out)
    });
    // EncodeArrayTo*(data, GraphicsFormat, width, height, rowBytes, …):
    // uncompressed 8-bit texel rows, bottom row first.
    let array_surface = |e: &Engine, vm: &mut Runtime, a: &[Value]| -> R<crysirror_image::ImageSurface> {
        let _ = e;
        let format = super::super::graphics_format::texture_id(a[1].as_i32()?)?;
        let (w, h) = (a[2].as_i32()? as u32, a[3].as_i32()? as u32);
        let row_bytes = a[4].as_i32()? as usize;
        let bytes = super::volume::array_bytes(vm, &a[0])?;
        let mut rgba = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h as usize {
            let row = bytes.get(y * row_bytes..).ok_or_else(|| host("image array is shorter than its rows"))?;
            for p in decode_texels(row, format, w as usize)? {
                rgba.extend_from_slice(&p);
            }
        }
        Ok(crysirror_image::ImageSurface { width: w, height: h, rgba: flip_rows(&rgba, w, h) })
    };
    on(vm, e, IC, &["EncodeArrayToPNG"], 5, true, move |e, vm, a| {
        let s = array_surface(e, vm, a)?;
        bytes_out(vm, crysirror_image::encode_png(&s).map_err(anyhow_err)?)
    });
    on(vm, e, IC, &["EncodeArrayToTGA"], 5, true, move |e, vm, a| {
        let s = array_surface(e, vm, a)?;
        bytes_out(vm, crysirror_image::encode_tga(&s).map_err(anyhow_err)?)
    });
    on(vm, e, IC, &["EncodeArrayToJPG"], 6, true, move |e, vm, a| {
        let s = array_surface(e, vm, a)?;
        bytes_out(vm, crysirror_image::encode_jpeg(&s, a[5].as_i32()?.clamp(1, 100) as u8).map_err(anyhow_err)?)
    });
    on(vm, e, IC, &["EncodeArrayToEXR"], 6, true, move |e, vm, a| {
        let s = array_surface(e, vm, a)?;
        bytes_out(vm, exr(&s, a[5].as_i32()?)?)
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shelf_packing_places_tallest_first_without_overlap() {
        let r = shelf_pack(&[(4, 2), (4, 4), (2, 2)], 0, 8);
        assert_eq!(r[1], Some([0, 0, 4, 4]));
        assert_eq!(r[0], Some([4, 0, 4, 2]));
        assert_eq!(r[2], Some([0, 4, 2, 2]));
        assert_eq!(shelf_pack(&[(9, 1)], 0, 8), vec![None]);
    }

    #[test]
    fn raw_texels_round_trip_through_their_formats() {
        let rgba = [10, 20, 30, 40, 50, 60, 70, 80];
        for format in [4, 5, 14] {
            let raw = encode_texels(&rgba, format).unwrap();
            let back: Vec<u8> = decode_texels(&raw, format, 2).unwrap().concat();
            assert_eq!(back, rgba, "format {format}");
        }
        assert!(encode_texels(&rgba, 12).is_err());
    }
}
