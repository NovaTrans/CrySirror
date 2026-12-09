// SPDX-License-Identifier: MPL-2.0
use super::*;
use crate::managed::{Fields, Value as Field};
use crate::native::bind::{material, props};

#[test]
#[ignore = "requires original player assemblies"]
fn installed_sprite_render_data_follows_atlas_key_and_texture_owner() -> Result<()> {
    let (live, _) = boot("sprite-atlas-data")?;
    let e = &live.session.as_ref().context("session")?.engine;
    let mut vm = live.domain.lock()?;
    let mut asset = |ty: &str, class, f| -> Result<(Value, Field)> {
        let ty = e.managed_type(&vm, ty)?;
        let wrapper = vm.new_object(&ty)?;
        let id = material::new_asset(e, &mut vm, wrapper, class, "", f)?;
        Ok((
            Value::Object(wrapper),
            Field::PPtr(crate::PPtr {
                file_id: props::INSTANCE_FILE,
                path_id: i64::from(id),
            }),
        ))
    };
    let (color, cptr) = asset("UnityEngine.Texture2D", 28, Fields::default())?;
    let (alpha, aptr) = asset("UnityEngine.Texture2D", 28, Fields::default())?;
    let key = Field::Struct(Fields(vec![("second".into(), Field::Int(975))]));
    let record = |flags: i64, scale, color, alpha| {
        Field::Struct(Fields(vec![
            ("settingsRaw".into(), Field::Int(flags)),
            ("downscaleMultiplier".into(), Field::Float(scale)),
            ("texture".into(), color),
            ("alphaTexture".into(), alpha),
        ]))
    };
    let null = Field::PPtr(crate::PPtr {
        file_id: 0,
        path_id: 0,
    });
    let direct = record(0, 1., aptr.clone(), null.clone());
    let entry =
        |key, data| Field::Struct(Fields(vec![("first".into(), key), ("second".into(), data)]));
    let (_, atlas) = asset(
        "UnityEngine.U2D.SpriteAtlas",
        214,
        Fields(vec![(
            "m_RenderDataMap".into(),
            Field::Array(vec![
                entry(Field::Int(0), direct.clone()),
                entry(key.clone(), record(1 | 2 | (2 << 2), 0.5, cptr, aptr)),
            ]),
        )]),
    )?;
    let (sprite, _) = asset(
        "UnityEngine.Sprite",
        213,
        Fields(vec![
            ("m_RD".into(), direct),
            ("m_RenderDataKey".into(), key),
            ("m_SpriteAtlas".into(), atlas),
        ]),
    )?;
    let ty = e.managed_type(&vm, "UnityEngine.Sprite")?;
    let read = |vm: &mut Runtime, name: &str| -> Result<Value> {
        let m = vm.find_method(ty.assembly, "UnityEngine.Sprite", name, 0)?;
        vm.invoke(m, std::slice::from_ref(&sprite))?
            .context("getter")
    };
    ensure!(read(&mut vm, "get_texture")? == color);
    ensure!(read(&mut vm, "get_associatedAlphaSplitTexture")? == alpha);
    for (name, expected) in [
        ("get_packed", 1),
        ("get_packingMode", 1),
        ("get_packingRotation", 2),
    ] {
        ensure!(read(&mut vm, name)?.as_i32()? == expected, "{name}");
    }
    if vm
        .find_method(
            ty.assembly,
            "UnityEngine.Sprite",
            "get_spriteAtlasTextureScale",
            0,
        )
        .is_ok()
    {
        ensure!(read(&mut vm, "get_spriteAtlasTextureScale")? == Value::F32(0.5));
    }
    let id = e.world()?.id(&sprite)?;
    props::update_fields(e, id, |f| props::set_field(f, "m_SpriteAtlas", null))?;
    ensure!(read(&mut vm, "get_texture")? == alpha);
    ensure!(read(&mut vm, "get_associatedAlphaSplitTexture")?.is_null());
    ensure!(read(&mut vm, "get_packed")?.as_i32()? == 0);
    Ok(())
}
