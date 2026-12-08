// SPDX-License-Identifier: MPL-2.0
//! Verify the installed v27 Burst global options and fallback protocol that
//! the interpreter can provide. Offsets are inside the MSVC-generated helper
//! bodies, never absolute game RVAs. Unknown implementation shapes fail.
use super::*;

pub(super) fn verify(types: &RegisteredTypes, compiler: u32) -> Result<()> {
    let meta = &types.metadata;
    let options = meta.named_type("Unity.Burst.dll", "Unity.Burst", "BurstCompilerOptions")?;
    let module = crate::code::module_table(&types.pe, types.arch, "Unity.Burst.dll")?;
    let cctor = |owner: u32| -> Result<u32> {
        let definition = types.method_definition(only_method(meta, types, owner, ".cctor")?)?;
        ensure!(
            definition.flags & 0x10 != 0 && definition.parameters.is_empty(),
            "invalid Burst class constructor"
        );
        Ok(method_body(&types.pe, module, "Unity.Burst.dll", definition.token)?.0)
    };
    let options_rva = cctor(options)?;
    let options_body = executable(&types.pe, options_rva, 0xed)?;
    let literal = |base, body: &[u8], pc, expected: &str| -> Result<()> {
        let mut r = Reader {
            base,
            bytes: body,
            pc,
        };
        let slot = r.slot(0x15)?;
        let encoded = word(types.pe.rva_slice(slot, 8)?);
        ensure!(
            encoded >> 29 == 5 && encoded & 1 != 0,
            "Burst option is not a string literal"
        );
        ensure!(
            meta.string_literal((encoded as u32 >> 1) & 0x0fffffff)? == expected,
            "unknown Burst option or reflection target"
        );
        Ok(())
    };
    // GetCommandLineArgs loop. A matching force-disable string sets the first
    // byte of the options statics. A second comparison handles force-sync.
    literal(
        options_rva,
        options_body,
        0x78,
        "--burst-disable-compilation",
    )?;
    literal(
        options_rva,
        options_body,
        0xa5,
        "--burst-force-sync-compilation",
    )?;
    ensure!(
        options_body.get(0xa0..0xa3) == Some(&[0xc6, 1, 1]),
        "unrecognized Burst disable option store"
    );
    field(
        meta,
        types,
        compiler,
        16,
        meta.named_type("mscorlib.dll", "System", "Action")?,
    )?;
    let address = cctor(compiler)?;
    let body = executable(&types.pe, address, 0x1f5)?;
    ensure!(
        body.get(0x7e..0x82) == Some(&[0xc6, 0x43, 0x12, 1]),
        "unrecognized Burst global option initialization"
    );
    ensure!(
        body.get(0xe4..0xec) == Some(&[0x80, 0x38, 0, 0x74, 3, 0x40, 0x32, 0xff]),
        "unrecognized Burst force-disable branch"
    );
    ensure!(
        body.get(0xf0..0xf4) == Some(&[0x40, 0x88, 0x7b, 0x10]),
        "unrecognized Burst enabled option field"
    );
    ensure!(
        body.get(0x14e..0x152) == Some(&[0xc6, 0x43, 0x11, 1]),
        "unrecognized Burst safety-check option field"
    );
    // The constructor resolves a private static method using BindingFlags
    // NonPublic | Static and stores the result beside the global Options.
    literal(address, body, 0x1b7, "DummyMethod")?;
    ensure!(
        body.get(0x1c4..0x1c8) == Some(&[0x45, 0x8d, 0x41, 0x28]),
        "unrecognized Burst reflection flags"
    );
    // The disabled edge of Compile(object, MethodInfo, bool, bool) is shared
    // with ILPP. For an ordinary static delegate R14 is null. The method must
    // root that delegate and pass it to Marshal, in that order.
    let token = meta.static_method_token_with_arity(
        "Unity.Burst.dll",
        "Unity.Burst",
        "BurstCompiler",
        "Compile",
        4,
    )?;
    let compile = method_body(&types.pe, module, "Unity.Burst.dll", token)?.0;
    let bytes = executable(&types.pe, compile, 0x4b8)?;
    let mut r = Reader {
        base: compile,
        bytes,
        pc: 0x401,
    };
    r.take(&[0x80, 0x79, 0x10, 0])?;
    r.take(&[0x74])?;
    let relative = r.byte()? as i8;
    let fallback = r
        .ip()
        .checked_add_signed(i32::from(relative))
        .context("fallback RVA overflow")?;
    r.pc = usize::try_from(
        fallback
            .checked_sub(compile)
            .context("disabled fallback outside Compile")?,
    )?;
    r.take(&[0x4d, 0x85, 0xf6, 0x75])?;
    r.byte()?;
    r.take(&[0x33, 0xd2, 0x48, 0x8b, 0xcb])?;
    let root = r.call()?;
    let core = crate::code::module_table(&types.pe, types.arch, "mscorlib.dll")?;
    let original = |class: &str, name: &str| -> Result<u32> {
        let owner = meta.named_type("mscorlib.dll", "System.Runtime.InteropServices", class)?;
        let mut matched = None;
        for index in meta.owner_methods(owner)? {
            let m = types.method_definition(index.try_into()?)?;
            if m.name == name && m.flags & 16 != 0 && m.parameters.len() == 1 && m.method_arity == 0
            {
                ensure!(
                    matched
                        .replace(method_body(&types.pe, core, "mscorlib.dll", m.token)?.0)
                        .is_none(),
                    "ambiguous managed fallback helper"
                );
            }
        }
        matched.context("missing managed fallback helper")
    };
    ensure!(
        root == original("GCHandle", "Alloc")?,
        "Burst fallback does not root its delegate"
    );
    r.pc = 0x490;
    r.take(&[0x33, 0xd2, 0x48, 0x8b, 0xcb])?;
    ensure!(
        r.call()? == original("Marshal", "GetFunctionPointerForDelegate")?,
        "unknown Burst fallback function-pointer conversion"
    );
    Ok(())
}
