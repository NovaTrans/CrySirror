// SPDX-License-Identifier: MPL-2.0
use super::*;

#[derive(Default)]
pub(super) struct RenderData {
    pub file: Option<usize>,
    pub color: Option<crate::PPtr>,
    alpha: Option<crate::PPtr>,
    pub rect: Option<[f32; 4]>,
    pub offset: [f32; 2],
    flags: u32,
    scale: Option<f32>,
}

impl RenderData {
    fn extract(rd: &Fields, file: Option<usize>) -> Self {
        Self {
            file,
            color: rd.pptr("texture"),
            alpha: rd.pptr("alphaTexture"),
            rect: rd.components("textureRect").and_then(|v| v.try_into().ok()),
            offset: rd
                .components("textureRectOffset")
                .and_then(|v| v.try_into().ok())
                .unwrap_or_default(),
            flags: rd.int("settingsRaw").unwrap_or_default() as u32,
            scale: rd.float("downscaleMultiplier").map(|x| x as f32),
        }
    }
}

pub(super) fn read(e: &Engine, vm: &mut Runtime, id: i32) -> R<RenderData> {
    let (direct, atlas, key, file) = props::with_fields(e, id, |f, file| {
        let direct = f
            .fields("m_RD")
            .map(|rd| RenderData::extract(rd, file))
            .unwrap_or_default();
        (
            direct,
            f.pptr("m_SpriteAtlas"),
            f.get("m_RenderDataKey").cloned(),
            file,
        )
    })?;
    let Some(key) = key else { return Ok(direct) };
    let value = props::resolve_pointer(e, vm, file, atlas)?;
    let Some(atlas) = e.world()?.try_id(&value) else {
        return Ok(direct);
    };
    let packed = props::with_fields(e, atlas, |f, file| {
        crate::unity6::atlas_entry(f, &key).map(|rd| RenderData::extract(rd, file))
    })?;
    Ok(packed.unwrap_or(direct))
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    const SPRITE: &str = "UnityEngine.Sprite";
    on(
        vm,
        e,
        SPRITE,
        &["get_associatedAlphaSplitTexture"],
        0,
        false,
        |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let render = read(e, vm, id)?;
            props::resolve_pointer(e, vm, render.file, render.alpha).map(Some)
        },
    );
    on(
        vm,
        e,
        SPRITE,
        &["get_spriteAtlasTextureScale"],
        0,
        false,
        |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            Ok(Some(Value::F32(read(e, vm, id)?.scale.unwrap_or(1.0))))
        },
    );
    for (names, shift, mask) in [
        (&["get_packed", "GetPacked"][..], 0, 1),
        (&["get_packingMode", "GetPackingMode"][..], 1, 1),
        (&["get_packingRotation", "GetPackingRotation"][..], 2, 15),
    ] {
        on(vm, e, SPRITE, names, 0, false, move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            Ok(Some(Value::I32(
                ((read(e, vm, id)?.flags >> shift) & mask) as i32,
            )))
        });
    }
}
