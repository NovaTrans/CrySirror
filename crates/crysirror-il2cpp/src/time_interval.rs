// SPDX-License-Identifier: MPL-2.0
//! Unity 2020.3 mscorlib's finite, constant TimeSpan interval path. Validate
//! both generated method bodies, their class guards, IsNaN and numeric operands
//! before specializing the conversion. Exceptional inputs require managed EH.
use crate::{RuntimeMetadata, UsageIdentity, burst_delegate::Reader, code, types::RegisteredTypes};
use anyhow::{Context, Result, ensure};

pub(crate) struct ClassGuard {
    pub flag: u32,
    pub slot: u32,
    pub owner: u32,
}
pub(crate) struct Conversion {
    pub guards: [ClassGuard; 2],
    pub ticks: i64,
}

fn method<'a>(
    types: &RegisteredTypes<'_, 'a>,
    table: code::Pointers<'a>,
    class: &str,
    name: &str,
    params: &[&str],
    result: &str,
) -> Result<Reader<'a>> {
    let md = &types.metadata;
    let token = md.static_method_token_with_arity(
        "mscorlib",
        "System",
        class,
        name,
        params.len().try_into()?,
    )?;
    let (returned, actual) = md.static_method_type_indices("mscorlib", token)?;
    let ty = |name: &str| {
        md.by_value_type_index("mscorlib", "System", name)
            .map(|v| v.1)
    };
    ensure!(
        returned == ty(result)?
            && actual
                == params
                    .iter()
                    .map(|name| ty(name))
                    .collect::<Result<Vec<_>>>()?,
        "unexpected mscorlib scalar interval signature"
    );
    let (base, bytes) = code::method_body(&types.pe, table, "mscorlib", token)?;
    Ok(Reader { base, bytes, pc: 0 })
}

fn prelude(
    r: &mut Reader<'_>,
    types: &RegisteredTypes<'_, '_>,
    class: &str,
    saves: &[u8],
) -> Result<ClassGuard> {
    let base = types.pe.image_base();
    let flag = r.rel(&[0x80, 0x3d], &[0])?;
    r.take(saves)?;
    r.take(&[0x75, 0x13])?;
    let slot = r.rel(&[0x48, 0x8d, 0x0d], &[])?;
    let metadata_helper = base + u64::from(r.call()?);
    ensure!(
        crate::runtime_metadata::is_initialize_thunk(&types.pe, metadata_helper),
        "invalid interval metadata initializer"
    );
    ensure!(
        r.rel(&[0xc6, 0x05], &[1])? == flag && r.slot(0x0d)? == slot,
        "inconsistent interval metadata guard"
    );
    let owner = types
        .metadata
        .by_value_type_index("mscorlib", "System", class)?
        .0;
    ensure!(
        RuntimeMetadata::describe(types, slot)? == (UsageIdentity::Class { type_def: owner }),
        "interval guard resolves a different type"
    );
    let guard = crate::class_init::decode(
        &r.bytes[r.pc..],
        base + u64::from(r.ip()),
        crate::class_init::helper_va(types)?,
    )?
    .context("unsupported interval class guard")?;
    ensure!(
        guard.class_register == 1 && guard.reload.is_none(),
        "invalid interval class operand"
    );
    r.pc += guard.consumed;
    Ok(ClassGuard { flag, slot, owner })
}

pub(crate) fn recognize(
    types: &RegisteredTypes<'_, '_>,
    va: u64,
    arg: u64,
) -> Result<Option<Conversion>> {
    if types.metadata.version() != 27 || types.arch != code::Architecture::Amd64 {
        return Ok(None);
    }
    let Some(rva) = va
        .checked_sub(types.pe.image_base())
        .and_then(|n| u32::try_from(n).ok())
    else {
        return Ok(None);
    };
    let Ok(prologue) = crate::burst_delegate::executable(&types.pe, rva, 19) else {
        return Ok(None);
    };
    if !prologue.starts_with(&[0x48, 0x83, 0xec, 0x38, 0x80, 0x3d])
        || prologue[10..19] != [0, 0x0f, 0x29, 0x74, 0x24, 0x20, 0x0f, 0x28, 0xf0]
    {
        return Ok(None);
    }
    let table = code::module_table(&types.pe, types.arch, "mscorlib")?;
    let mut outer = method(
        types,
        table,
        "TimeSpan",
        "FromMilliseconds",
        &["Double"],
        "TimeSpan",
    )?;
    if types.pe.image_base() + u64::from(outer.base) != va {
        return Ok(None);
    }
    let mut inner = method(
        types,
        table,
        "TimeSpan",
        "Interval",
        &["Double", "Int32"],
        "TimeSpan",
    )?;
    let nan = method(types, table, "Double", "IsNaN", &["Double"], "Boolean")?;
    outer.take(&[0x48, 0x83, 0xec, 0x38])?;
    let a = prelude(
        &mut outer,
        types,
        "TimeSpan",
        &[0x0f, 0x29, 0x74, 0x24, 0x20, 0x0f, 0x28, 0xf0],
    )?;
    outer.take(&[
        0x45, 0x33, 0xc0, 0x0f, 0x28, 0xc6, 0x41, 0x8d, 0x50, 1, 0x0f, 0x28, 0x74, 0x24, 0x20,
        0x48, 0x83, 0xc4, 0x38,
    ])?;
    ensure!(
        outer.rel(&[0xe9], &[])? == inner.base,
        "unexpected interval tail target"
    );
    inner.take(&[0x40, 0x53, 0x48, 0x83, 0xec, 0x30])?;
    let b = prelude(
        &mut inner,
        types,
        "Double",
        &[0x8b, 0xda, 0x0f, 0x29, 0x74, 0x24, 0x20, 0x0f, 0x28, 0xf0],
    )?;
    inner.take(&[0x33, 0xd2, 0x48, 0x89, 0x7c, 0x24, 0x40, 0x0f, 0x28, 0xc6])?;
    ensure!(
        inner.call()? == nan.base,
        "unexpected interval NaN predicate"
    );
    // abs(bits) > +infinity, using unsigned integer comparison.
    ensure!(
        nan.starts(&[
            0x48, 0xb9, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x7f, 0xf2, 0x0f, 0x11, 0x44,
            0x24, 8, 0x48, 0x8b, 0x44, 0x24, 8, 0x48, 0x23, 0xc1, 0x48, 0xb9, 0, 0, 0, 0, 0, 0,
            0xf0, 0x7f, 0x48, 0x3b, 0xc1, 0x0f, 0x97, 0xc0, 0xc3
        ]),
        "different NaN predicate"
    );
    inner.take(&[
        0x84, 0xc0, 0x75, 0x63, 0x0f, 0x57, 0xc0, 0x66, 0x0f, 0x6e, 0xcb, 0x66, 0x0f, 0x2f, 0xf0,
        0xf3, 0x0f, 0xe6, 0xc9, 0x72, 0x0a,
    ])?;
    let constant = |r: &mut Reader<'_>, prefix: &[u8]| -> Result<f64> {
        Ok(f64::from_bits(crate::domain::immutable_qword(
            &types.pe,
            r.rel(prefix, &[])?,
        )?))
    };
    let positive = constant(&mut inner, &[0xf2, 0x0f, 0x10, 0x05])?;
    inner.take(&[0xeb, 8])?;
    let negative = constant(&mut inner, &[0xf2, 0x0f, 0x10, 0x05])?;
    inner.take(&[0xf2, 0x0f, 0x59, 0xce, 0xf2, 0x0f, 0x58, 0xc8])?;
    let max = constant(&mut inner, &[0x66, 0x0f, 0x2f, 0x0d])?;
    let overflow = inner.rel(&[0x0f, 0x87], &[])?;
    let min = constant(&mut inner, &[0xf2, 0x0f, 0x10, 0x05])?;
    inner.take(&[0x66, 0x0f, 0x2f, 0xc1, 0x77])?;
    let distance = inner.byte()?;
    ensure!(
        inner.ip().checked_add(u32::from(distance)) == Some(overflow),
        "inconsistent interval overflow branches"
    );
    inner.take(&[
        0x48, 0x8b, 0x7c, 0x24, 0x40, 0x0f, 0x28, 0x74, 0x24, 0x20, 0xf2, 0x48, 0x0f, 0x2c, 0xc1,
        0x48, 0x69, 0xc0, 0x10, 0x27, 0, 0, 0x48, 0x83, 0xc4, 0x30, 0x5b, 0xc3,
    ])?;
    ensure!(
        positive == 0.5 && negative == -0.5 && max == 922337203685477. && min == -max,
        "unexpected millisecond rounding profile"
    );
    let x = f64::from_bits(arg);
    let millis = x + if x < 0.0 { negative } else { positive };
    ensure!(
        millis >= min && millis <= max,
        "TimeSpan.Interval exceptional input requires the original managed exception path"
    );
    let ticks = (millis as i64)
        .checked_mul(10_000)
        .context("TimeSpan tick overflow")?;
    Ok(Some(Conversion {
        guards: [a, b],
        ticks,
    }))
}
