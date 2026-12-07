// SPDX-License-Identifier: MPL-2.0
//! The v27 Regex AppDomain timeout lookup. The portable path reads the same
//! rooted CLR domain data as managed callers and the live translated statics.
use super::*;
use crate::{
    RuntimeMetadata, UsageIdentity,
    burst_delegate::{Reader, executable, only_method},
    clr,
};
use anyhow::bail;
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

struct Lookup {
    flag: u32,
    slots: [u32; 3],
    validate_flag: u32,
    regex: u32,
    span: u32,
    key: String,
    template: String,
}

fn part<'a>(base: u32, bytes: &'a [u8], pc: usize) -> Reader<'a> {
    Reader { base, bytes, pc }
}
fn literal(t: &RegisteredTypes<'_, '_>, slot: u32) -> Result<String> {
    let UsageIdentity::StringLiteral { index } = RuntimeMetadata::describe(t, slot)? else {
        bail!("expected timeout string literal")
    };
    Ok(t.metadata.string_literal(index)?.to_owned())
}

fn registered<'m, 'a>(
    t: &RegisteredTypes<'m, 'a>,
    image: &str,
    owner: u32,
    name: &str,
) -> Result<(crate::runtime_metadata::RuntimeMethod<'m>, u32, &'a [u8])> {
    let def = only_method(&t.metadata, t, owner, name)?;
    let method = t.method_definition(def)?;
    let table = il2cpp_code::module_table(&t.pe, t.arch, image)?;
    let (base, bytes) = il2cpp_code::method_body(&t.pe, table, image, method.token)?;
    Ok((method, base, bytes))
}

fn verify(t: &RegisteredTypes<'_, '_>, va: u64) -> Result<Option<Lookup>> {
    let pe = &t.pe;
    if t.arch != il2cpp_code::Architecture::Amd64 || t.metadata.version() != 27 {
        return Ok(None);
    }
    let Some(rva) = va
        .checked_sub(pe.image_base())
        .and_then(|n| u32::try_from(n).ok())
    else {
        return Ok(None);
    };
    let Ok(prefix) = executable(pe, rva, 12) else {
        return Ok(None);
    };
    if prefix
        != [
            0x48, 0x89, 0x5c, 0x24, 8, 0x57, 0x48, 0x83, 0xec, 0x40, 0x80, 0x3d,
        ]
    {
        return Ok(None);
    }
    let Ok((regex, _)) =
        t.metadata
            .by_value_type_index("System", "System.Text.RegularExpressions", "Regex")
    else {
        return Ok(None);
    };
    let (method, base, bytes) = registered(t, "System", regex, "InitDefaultMatchTimeout")?;
    if base != rva {
        return Ok(None);
    }
    let core = |s: &str| t.metadata.by_value_type_index("mscorlib", "System", s);
    let (span, span_type) = core("TimeSpan")?;
    ensure!(
        method.flags & 0x10 != 0 && method.parameters.is_empty() && method.return_type == span_type,
        "unexpected timeout getter signature"
    );
    let mut r = part(base, bytes, 10);
    let flag = r.rel(&[0x80, 0x3d], &[0])?;
    r.take(&[0x75, 0x2b])?;
    let mut slots = [0; 3];
    for slot in &mut slots {
        *slot = r.rel(&[0x48, 0x8d, 0x0d], &[])?;
        ensure!(
            crate::runtime_metadata::is_initialize_thunk(
                pe,
                pe.image_base() + u64::from(r.call()?)
            ),
            "invalid timeout metadata initialization"
        );
    }
    ensure!(
        r.rel(&[0xc6, 5], &[1])? == flag,
        "timeout metadata guard mismatch"
    );
    for (slot, owner) in slots.iter().zip([regex, span]) {
        ensure!(
            RuntimeMetadata::describe(t, *slot)? == (UsageIdentity::Class { type_def: owner }),
            "wrong class in timeout metadata guard"
        );
    }
    let key = literal(t, slots[2])?;
    r.take(&[0x33, 0xdb, 0x89, 0x5c, 0x24, 0x38, 0x33, 0xc9])?;
    let (app, app_type) = core("AppDomain")?;
    let (current, curr_rva, curr_code) = registered(t, "mscorlib", app, "get_CurrentDomain")?;
    ensure!(
        r.call()? == curr_rva
            && current.flags & 0x10 != 0
            && current.parameters.is_empty()
            && current.return_type == app_type,
        "invalid current domain call"
    );
    r.take(&[
        0x48, 0x85, 0xc0, 0x0f, 0x84, 0xbe, 0, 0, 0, 0x45, 0x33, 0xc0,
    ])?;
    ensure!(r.slot(0x15)? == slots[2], "invalid timeout key load");
    r.take(&[0x48, 0x8b, 0xc8])?;
    let (get, get_rva, get_code) = registered(t, "mscorlib", app, "GetData")?;
    ensure!(
        r.call()? == get_rva
            && get.flags & 0x10 == 0
            && get.parameters == [core("String")?.1]
            && get.return_type == core("Object")?.1,
        "invalid domain data call"
    );
    // Native icall thunks: the first caches one object in the current domain;
    // the second compares UTF-16 keys and returns either null or the stored ref.
    let curr = part(curr_rva, curr_code, 0).rel(&[0xe9], &[])?;
    let native = executable(pe, curr, 0x2b)?;
    part(curr, native, 0x0b).take(&[
        0x48, 0x8b, 0xd8, 0x48, 0x8b, 0, 0x48, 0x85, 0xc0, 0x75, 0x0f,
    ])?;
    part(curr, native, 0x22).take(&[0x48, 0x89, 3, 0x48, 0x83, 0xc4, 0x20, 0x5b, 0xc3])?;
    let getter = part(get_rva, get_code, 0).rel(&[0xe9], &[])?;
    let native = executable(pe, getter, 0x15d)?;
    part(getter, native, 0xa3).take(&[
        0x48, 0x8b, 8, 0x48, 0x8b, 0x68, 8, 0x48, 0x3b, 0xcd, 0x74, 0x76, 0x4c, 0x8d, 0x5f, 0x14,
    ])?;
    part(getter, native, 0x100).take(&[
        0x41, 0x0f, 0xb7, 0x10, 0x66, 0x43, 0x39, 0x14, 2, 0x75, 0x11,
    ])?;
    part(getter, native, 0x11c).take(&[
        0x48, 0x83, 0xc1, 0x28, 0x48, 0x3b, 0xcd, 0x75, 0x9b, 0x49, 0x8b, 0xde,
    ])?;
    part(getter, native, 0x14b).take(&[0x48, 0x8b, 0x59, 0x20, 0xeb, 0xd7])?;
    part(getter, native, 0x15a).take(&[0x48, 0x8b, 0xc3])?;
    r.take(&[
        0x48, 0x8b, 0xc8, 0x48, 0x85, 0xc0, 0x74, 0x67, 0x4c, 0x8b, 0x00,
    ])?;
    ensure!(r.slot(0x15)? == slots[1], "incorrect boxed timeout type");
    r.take(&[
        0x4c, 0x3b, 0xc2, 0x48, 0x0f, 0x44, 0xd8, 0x48, 0x85, 0xdb, 0x0f, 0x84, 0x44, 1, 0, 0,
        0x48, 0x8b, 0x42, 0x40, 0x49, 0x39, 0x40, 0x40, 0x0f, 0x85, 0x30, 1, 0, 0,
    ])?;
    ensure!(
        r.call()? == pe.export_rva("il2cpp_object_unbox")?,
        "unexpected timeout unbox helper"
    );
    r.take(&[0x48, 0x8b, 0x18])?;
    ensure!(r.slot(0x0d)? == slots[0], "unexpected timeout owner");
    let g = crate::class_init::decode(
        &bytes[r.pc..],
        pe.image_base() + u64::from(r.ip()),
        crate::class_init::helper_va(t)?,
    )?
    .context("timeout class init guard")?;
    r.pc += g.consumed;
    r.take(&[0x33, 0xd2, 0x48, 0x8b, 0xcb])?;
    let (check, check_rva, check_bytes) = registered(t, "System", regex, "ValidateMatchTimeout")?;
    ensure!(
        r.call()? == check_rva
            && check.parameters == [span_type]
            && check.return_type == core("Void")?.1,
        "incorrect timeout validation call"
    );
    let mut null = part(base, bytes, 0xd5);
    ensure!(
        null.slot(5)? == slots[0],
        "fallback reads a different class"
    );
    null.take(&[
        0xf6, 0x80, 0x33, 1, 0, 0, 4, 0x74, 0x17, 0x39, 0x98, 0xe0, 0, 0, 0, 0x75, 0x0f, 0x48,
        0x8b, 0xc8,
    ])?;
    ensure!(
        pe.image_base() + u64::from(null.call()?) == crate::class_init::helper_va(t)?
            && null.slot(5)? == slots[0],
        "wrong fallback class guard"
    );
    null.take(&[
        0x48, 0x8b, 0x80, 0xb8, 0, 0, 0, 0x48, 0x8b, 0x40, 0x10, 0x48, 0x8b, 0x5c, 0x24, 0x50,
        0x48, 0x83, 0xc4, 0x40, 0x5f, 0xc3,
    ])?;

    // Validation accepts the live InfiniteMatchTimeout, otherwise requires
    // TimeSpan.Zero < ticks <= MaximumMatchTimeout. Check the registered
    // comparison bodies as several mscorlib MethodDefs share their addresses.
    let v = |offset| part(check_rva, check_bytes, offset);
    let validate_flag = v(10).rel(&[0x80, 0x3d], &[0])?;
    ensure!(
        v(0x16).rel(&[0x48, 0x8d, 0x0d], &[])? == slots[0]
            && v(0x22).rel(&[0x48, 0x8d, 0x0d], &[])? == slots[1]
            && v(0x2e).rel(&[0xc6, 5], &[1])? == validate_flag,
        "unexpected validation metadata"
    );
    for (at, op, result) in [
        (0x8f, 0x94, "op_Equality"),
        (0xd1, 0x9c, "op_LessThan"),
        (0x133, 0x9e, "op_LessThanOrEqual"),
    ] {
        let dest = v(at).call()?;
        let (method, expected, cmp) = registered(t, "mscorlib", span, result)?;
        ensure!(
            dest == expected
                && method.parameters == [span_type, span_type]
                && cmp.starts_with(&[0x48, 0x3b, 0xca, 0x0f, op, 0xc0, 0xc3]),
            "unexpected signed timeout comparison"
        );
    }
    v(0x72).take(&[0x48, 0x8b, 0x7f, 8])?;
    v(0xce).take(&[0x48, 0x8b, 0x09])?;
    v(0x117).take(&[0x48, 0x8b, 0x3f])?;
    v(0x94).take(&[0x84, 0xc0, 0x0f, 0x85, 0xa0, 0, 0, 0])?;
    v(0xd6).take(&[0x84, 0xc0, 0x74, 0x6d])?;
    v(0x138).take(&[0x84, 0xc0, 0x74, 0x0b])?;
    let error = |offset| part(base, bytes, offset).rel(&[0x48, 0x8d, 0x0d], &[]);
    let template = literal(t, error(0x16c)?)?;
    ensure!(
        error(0x220)? == error(0x16c)? && template.contains("{0}"),
        "invalid timeout exception message"
    );
    for (pos, name) in [
        (0x189, "ArgumentOutOfRangeException"),
        (0x23d, "InvalidCastException"),
    ] {
        ensure!(
            RuntimeMetadata::describe(t, error(pos)?)?
                == (UsageIdentity::Class {
                    type_def: core(name)?.0
                }),
            "wrong timeout exception type"
        );
    }
    Ok(Some(Lookup {
        flag,
        slots,
        validate_flag,
        regex,
        span,
        key,
        template,
    }))
}

impl Domain<'_, '_> {
    pub(super) fn link_regex_timeout(
        &mut self,
        va: u64,
        callers: &mut Vec<(String, u32)>,
    ) -> Result<Option<native_image::ManagedQwordCall>> {
        let Some(p) = verify(&self.types, va)? else {
            return Ok(None);
        };
        let mut meta = vec![];
        for slot in p.slots[..2].iter().copied() {
            meta.push((self.vm.link_metadata(&self.types, slot)?.method, false));
        }
        let validate = self
            .vm
            .metadata_once(p.validate_flag, &meta, &self.types.pe)?;
        let UsageIdentity::StringLiteral { index } =
            RuntimeMetadata::describe(&self.types, p.slots[2])?
        else {
            bail!("invalid timeout key")
        };
        let (string, _) =
            self.objects
                .literal(&mut self.vm, &self.types, p.slots[2], index, true)?;
        meta.push((string, true));
        let enter = self.vm.metadata_once(p.flag, &meta, &self.types.pe)?;
        let regex_init = self.link_initializer(p.regex, callers)?.method;
        let span_init = self.link_initializer(p.span, callers)?.method;
        let mut field = |owner, offset, name: &str| -> Result<crate::class_statics::WideField> {
            let layout = self.types.class_layout(owner)?;
            let f = layout.static_field_at(offset)?;
            ensure!(
                f.name == name
                    && self.types.class_definition(f.type_index)? == p.span
                    && self.types.integral_qword(f)?,
                "unexpected timeout static field"
            );
            self.statics.wide_field(&mut self.vm, f)
        };
        let max = field(p.regex, 0, "MaximumMatchTimeout")?;
        let infinite = field(p.regex, 8, "InfiniteMatchTimeout")?;
        let fallback = field(p.regex, 16, "FallbackDefaultMatchTimeout")?;
        let zero = field(p.span, 0, "Zero")?;
        let shared = self.vm.shared_runtime();
        let mut vm = shared.lock()?;
        let result = Arc::new(AtomicU64::new(0));
        let saved = result.clone();
        let run = vm.define_scalar_runtime_action(move |vm| {
            vm.invoke_preserving_exception(enter.clone(), &[])?;
            let current = vm.current_app_domain()?;
            if !matches!(current, Value::Object(_)) {
                return Err(clr::Error::Host(
                    "current AppDomain is not an object".into(),
                ));
            }
            let value = vm.app_domain_value(&p.key)?;
            let ticks = if value == Value::Null {
                vm.invoke_preserving_exception(regex_init.clone(), &[])?;
                fallback.bits()
            } else {
                let message = || p.template.replace("{0}", &p.key);
                let Some(ticks) = vm.unbox_timespan_ticks(&value)? else {
                    return Err(vm.invalid_cast_error(&message()));
                };
                vm.invoke_preserving_exception(regex_init.clone(), &[])?;
                vm.invoke_preserving_exception(validate.clone(), &[])?;
                vm.invoke_preserving_exception(span_init.clone(), &[])?;
                if ticks != infinite.bits() as i64
                    && !(ticks > zero.bits() as i64 && ticks <= max.bits() as i64)
                {
                    return Err(vm.argument_out_of_range_error(&message()));
                }
                ticks as u64
            };
            saved.store(ticks, Ordering::Relaxed);
            Ok(())
        })?;
        let mut read = |shift: u32| {
            let result = result.clone();
            vm.define_scalar_factory(move |_| Ok((result.load(Ordering::Relaxed) >> shift) as i32))
        };
        Ok(Some(native_image::ManagedQwordCall {
            run,
            read: [read(0)?, read(32)?],
        }))
    }
}
