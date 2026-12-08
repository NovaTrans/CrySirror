// SPDX-License-Identifier: MPL-2.0
//! Windows AMD64 IL2CPP v29 PreserveSig P/Invoke forwarders with up to two
//! signed scalar arguments. Addresses and the native symbol cache are guest
//! image data. Resolution and execution belong to the loaded CLR domain.
use crate::code::{Architecture, within_section};
use crate::native_image::{ImageRuntime, Primitive, StaticSignature};
use crate::types::{RegisteredTypes, type_row};
use anyhow::{Context, Result, ensure};
use crysirror_resource::pe::PeData;

const NULLARY: &[u8] = &[0x48, 0x83, 0xec, 0x58];
const UNARY: &[u8] = &[0x40, 0x53, 0x48, 0x83, 0xec, 0x50];
const BINARY: &[u8] = &[0x48, 0x89, 0x5c, 0x24, 8, 0x57, 0x48, 0x83, 0xec, 0x50];

pub(super) fn candidate(types: &RegisteredTypes, bytes: &[u8]) -> bool {
    types.arch == Architecture::Amd64
        && types.metadata.version() == 29
        && [NULLARY, UNARY, BINARY]
            .iter()
            .any(|p| bytes.starts_with(p))
}

struct Reader<'a> {
    rest: &'a [u8],
    rva: u32,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let (prefix, rest) = self
            .rest
            .split_at_checked(n)
            .context("truncated P/Invoke code")?;
        self.rest = rest;
        self.rva = self
            .rva
            .checked_add(u32::try_from(n)?)
            .context("P/Invoke RVA overflow")?;
        Ok(prefix)
    }

    fn op(&mut self, op: &[u8]) -> Result<()> {
        ensure!(
            self.take(op.len())? == op,
            "unrecognized P/Invoke instruction"
        );
        Ok(())
    }

    fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into()?))
    }

    fn relative(&mut self, op: &[u8]) -> Result<u32> {
        self.op(op)?;
        let delta = self.u32()? as i32;
        self.rva
            .checked_add_signed(delta)
            .context("P/Invoke relative target outside image")
    }
}

fn readonly<'a>(pe: &PeData<'a>, rva: u32, len: usize) -> Result<&'a [u8]> {
    ensure!(
        pe.sections()
            .iter()
            .any(|s| s.characteristics & 0xe000_0040 == 0x4000_0040 && within_section(s, rva, len)),
        "P/Invoke literal outside read-only image data"
    );
    pe.rva_slice(rva, len)
}

fn resolver(pe: &PeData, rva: u32) -> Result<()> {
    // This compiler profile's resolver first queries the function cache with
    // the name and charset from the descriptor. It then handles the internal
    // dynamic module and has distinct library and missing-entry diagnostics.
    const START: &[u8] = &[
        0x48, 0x89, 0x5c, 0x24, 0x18, 0x48, 0x89, 0x74, 0x24, 0x20, 0x55, 0x57, 0x41, 0x56, 0x48,
        0x8d, 0x6c, 0x24, 0xb9, 0x48, 0x81, 0xec, 0xa0, 0, 0, 0, 0x48, 0x8b, 0xf9, 0xc7, 0x45,
        0x67, 0, 0, 0, 0, 0x48, 0x8d, 0x51, 0x10, 0x44, 0x8b, 0x41, 0x24, 0xe8,
    ];
    let len = 0x2aa;
    ensure!(
        pe.sections()
            .iter()
            .any(|s| s.characteristics & 0xe000_0000 == 0x6000_0000 && within_section(s, rva, len)),
        "P/Invoke resolver outside executable code"
    );
    let body = pe.rva_slice(rva, len)?;
    ensure!(body.starts_with(START), "unrecognized P/Invoke resolver");
    for (offset, literal) in [
        (0xb5, b"__InternalDynamic\0".as_slice()),
        (0x225, b"Unable to load DLL '\0"),
        (0x2a3, b"Unable to find an entry point named '\0"),
    ] {
        let mut i = Reader {
            rest: &body[offset..],
            rva: rva
                .checked_add(offset as u32)
                .context("resolver RVA overflow")?,
        };
        let target = i.relative(&[0x48, 0x8d, 0x15])?;
        ensure!(
            readonly(pe, target, literal.len())? == literal,
            "unknown P/Invoke resolver diagnostic"
        );
    }
    Ok(())
}

fn empty_cache(pe: &PeData, slot: u32) -> Result<()> {
    ensure!(slot % 8 == 0, "unaligned native export cache");
    let section = pe
        .sections()
        .iter()
        .find(|s| {
            s.characteristics & 0xe000_0000 == 0xc000_0000
                && slot
                    .checked_sub(s.rva)
                    .and_then(|o| o.checked_add(8))
                    .is_some_and(|end| end <= s.virtual_size)
        })
        .context("native export cache outside writable data")?;
    let backed = section.file_size.saturating_sub(slot - section.rva).min(8) as usize;
    ensure!(
        backed == 0 || pe.rva_slice(slot, backed)?.iter().all(|&b| b == 0),
        "native export cache contains an unvalidated initial target"
    );
    Ok(())
}

struct Import<'a> {
    library: String,
    symbol: &'a str,
}

fn import<'a>(pe: &PeData<'a>, rva: u32, bytes: &[u8], arity: usize) -> Result<Import<'a>> {
    ensure!(arity <= 2, "unsupported P/Invoke arity");
    let mut i = Reader { rest: bytes, rva };
    i.op([NULLARY, UNARY, BINARY][arity])?;
    let cache = i.relative(&[0x48, 0x8b, 0x05])?;
    i.op(match arity {
        2 => &[0x8b, 0xda, 0x8b, 0xf9],
        1 => &[0x8b, 0xd9],
        _ => &[],
    })?;
    i.op(&[0x48, 0x85, 0xc0, 0x75])?;
    let skip = i.take(1)?[0] as i8;
    let cached = i
        .rva
        .checked_add_signed(i32::from(skip))
        .context("cached export jump overflow")?;
    let lib = i.relative(&[0x48, 0x8d, 0x05])?;
    i.op(&[0x48, 0xc7, 0x44, 0x24, 0x28])?;
    let wide_len = i.u32()? as usize;
    i.op(&[0x48, 0x89, 0x44, 0x24, 0x20, 0x48, 0x8d, 0x4c, 0x24, 0x20])?;
    let entry = i.relative(&[0x48, 0x8d, 0x05])?;
    i.op(&[0x48, 0xc7, 0x44, 0x24, 0x38])?;
    let len = i.u32()? as usize;
    i.op(&[0x48, 0x89, 0x44, 0x24, 0x30])?;
    if arity == 0 {
        // MSVC zeroes the argument-byte count and PreserveSig descriptor
        // fields together when there are no native parameters to marshal.
        i.op(&[
            0x33, 0xc0, 0x89, 0x44, 0x24, 0x40, 0x88, 0x44, 0x24, 0x4c, 0x48, 0xc7, 0x44, 0x24,
            0x44, 2, 0, 0, 0,
        ])?;
    } else {
        i.op(&[
            0xc7, 0x44, 0x24, 0x40, 0, 0, 0, 0, 0xc7, 0x44, 0x24, 0x44, 2, 0, 0, 0, 0xc7, 0x44,
            0x24, 0x48,
        ])?;
        ensure!(
            i.u32()? == 4 * arity as u32,
            "P/Invoke descriptor argument size mismatch"
        );
        i.op(&[0xc6, 0x44, 0x24, 0x4c, 0])?;
    }
    let resolve = i.relative(&[0xe8])?;
    ensure!(
        i.relative(&[0x48, 0x89, 0x05])? == cache && i.rva == cached,
        "P/Invoke cache or tail jump mismatch"
    );
    i.op(if arity == 2 {
        &[
            0x8b, 0xd3, 0x8b, 0xcf, 0x48, 0x8b, 0x5c, 0x24, 0x60, 0x48, 0x83, 0xc4, 0x50, 0x5f,
        ]
    } else if arity == 1 {
        &[0x8b, 0xcb, 0x48, 0x83, 0xc4, 0x50, 0x5b]
    } else {
        &[0x48, 0x83, 0xc4, 0x58]
    })?;
    i.op(&[0x48, 0xff, 0xe0])?;
    resolver(pe, resolve)?;
    empty_cache(pe, cache)?;
    ensure!(
        (1..=255).contains(&len) && (1..=255).contains(&wide_len),
        "P/Invoke name length"
    );
    let lib = readonly(pe, lib, 2 * (wide_len + 1))?;
    ensure!(
        lib[2 * wide_len..] == [0, 0],
        "unterminated P/Invoke library"
    );
    let library = lib[..2 * wide_len]
        .chunks_exact(2)
        .map(|c| {
            ensure!(
                c[1] == 0 && c[0].is_ascii() && c[0] != 0,
                "unsupported P/Invoke library spelling"
            );
            Ok(char::from(c[0]))
        })
        .collect::<Result<String>>()?;
    let symbol = readonly(pe, entry, len + 1)?;
    ensure!(
        symbol[len] == 0 && symbol[..len].iter().all(|c| c.is_ascii() && *c != 0),
        "invalid P/Invoke symbol"
    );
    Ok(Import {
        library,
        symbol: std::str::from_utf8(&symbol[..len])?,
    })
}

// ECMA-335 enums have exactly one instance field, value__, with both
// SpecialName flags. Literal fields denote named constants and carry no storage.
fn i32_parameter(types: &RegisteredTypes, index: u32) -> Result<()> {
    let (owner, bits) = type_row(&types.pe, types.table, index)?;
    ensure!(
        bits & 0xffff == 0,
        "unsupported P/Invoke parameter attributes"
    );
    if types.primitive(index).ok() == Some(Primitive::I32) {
        return Ok(());
    }
    ensure!(bits >> 16 == 0x8011, "unsupported P/Invoke parameter type");
    let owner = u32::try_from(owner)?;
    let meta = &types.metadata;
    let (_, enum_idx) = meta.by_value_type_index("mscorlib.dll", "System", "Enum")?;
    ensure!(
        meta.object_flags(owner)?.1 & 3 == 3 && meta.parent_type(owner)? == enum_idx,
        "expected original signed i32 enum"
    );
    let (_, _, _, fields) = meta.layout_owner(owner)?;
    let mut found = false;
    for field in fields {
        let (name, idx, _) = meta.layout_field(field)?;
        let (_, field_bits) = type_row(&types.pe, types.table, idx)?;
        if field_bits & 0x10 != 0 {
            continue;
        }
        ensure!(
            !found
                && name == "value__"
                && field_bits & 0x2600 == 0x600
                && types.primitive(idx)? == Primitive::I32,
            "unsupported native enum storage"
        );
        found = true;
    }
    ensure!(found, "native enum has no storage field");
    Ok(())
}

pub(super) fn link(
    types: &RegisteredTypes,
    vm: &ImageRuntime,
    image: &str,
    token: u32,
    rva: u32,
    bytes: &[u8],
) -> Result<(StaticSignature, crate::clr::MethodHandle)> {
    let (result, args) = types
        .metadata
        .method_type_indices_for_import(image, token, true)?;
    ensure!(args.len() <= 2, "unsupported native export arity");
    ensure!(
        types.primitive(result)? == Primitive::I32
            && type_row(&types.pe, types.table, result)?.1 & 0xffff == 0,
        "unsupported native export return ABI"
    );
    for idx in &args {
        i32_parameter(types, *idx)?;
    }
    let import = import(&types.pe, rva, bytes, args.len())?;
    let method = vm.shared_runtime().lock()?.bind_component_i32(
        &import.library,
        import.symbol,
        args.len(),
    )?;
    Ok((
        StaticSignature {
            result: Primitive::I32,
            parameters: vec![Primitive::I32; args.len()],
        },
        method,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::LoadedModule;
    use crate::clr::runtime::native_components::{I32Export, NativeComponent};
    use std::{fs, path::PathBuf};

    fn installed() -> Result<(Vec<u8>, Vec<u8>)> {
        let root = PathBuf::from(std::env::var("SAMABAKE_ROOT")?);
        Ok((
            fs::read(root.join("SamabakeScramble_Data/il2cpp_data/Metadata/global-metadata.dat"))?,
            fs::read(root.join("GameAssembly.dll"))?,
        ))
    }

    #[test]
    #[ignore = "requires installed SAMABAKE_ROOT"]
    fn shipped_native_components_enter_guest_clr_and_reject_corrupt_stubs() -> Result<()> {
        let (metadata, native) = installed()?;
        {
            let pe = PeData::parse_with_file_limit(&native, crate::code::PLAYER_IMAGE_LIMIT)?;
            let rva = 0x2748570;
            let code = pe.rva_slice(rva, 131)?;
            let original = import(&pe, rva, code, 2)?;
            assert_eq!(
                (original.library.as_str(), original.symbol),
                ("libOni", "MakePhase")
            );
            assert!(import(&pe, rva, code, 1).is_err());
            // Cached branch skips past tail, marshalled stack-byte count changes,
            // call redirected to another executable address, mismatched cache slot,
            // argument restore or tail call changes.
            for at in [24, 91 + 4, 102, 109, 115, 130] {
                let mut damaged = code.to_vec();
                damaged[at] ^= 1;
                assert!(
                    import(&pe, rva, &damaged, 2).is_err(),
                    "accepted changed stub byte {at}"
                );
            }
        }
        let mut module = LoadedModule::load(metadata, native)?;
        const MAKE: u32 = 0x0600007f;
        const GROUP: u32 = 0x06000080;
        const FLAGS: u32 = 0x06000081;
        let cpus = std::thread::available_parallelism().map_or(1, |n| n.get().min(64) as i32);
        assert_eq!(
            module.invoke_static_token("Obi.dll", 0x06000088, &[])?,
            Some(cpus)
        );
        for (group, flags, expected) in [
            (0x7fa12340, 0x81000001u32 as i32, 0x81a12341u32 as i32),
            (-1, 0, 0x00ffffff),
            (0, -1, -1),
        ] {
            assert_eq!(
                module.invoke_static_token("Obi.dll", MAKE, &[group, flags])?,
                Some(expected)
            );
            assert_eq!(
                module.invoke_static_token("Obi.dll", GROUP, &[expected])?,
                Some(expected & 0xffffff)
            );
            assert_eq!(
                module.invoke_static_token("Obi.dll", FLAGS, &[expected])?,
                Some(expected & !0xffffff)
            );
        }
        assert!(
            module
                .invoke_static_token("Obi.dll", GROUP, &[1, 2])
                .is_err()
        );
        Ok(())
    }

    #[test]
    #[ignore = "requires installed SAMABAKE_ROOT"]
    fn component_resolution_uses_only_loaded_domain_exports() -> Result<()> {
        static TEST: NativeComponent = NativeComponent {
            library: "AuxLib.dll",
            exports: &[
                ("GetGroupFromPhase", I32Export::Unary(|v| v.reverse_bits())),
                ("MakePhase", I32Export::Unary(|v| v)),
            ],
        };
        let (metadata, mut native) = installed()?;
        // Change only the shared descriptor's library string in our private image
        // copy. Keep MethodDefs, method names, instructions and ABI intact.
        let pe = PeData::parse_with_file_limit(&native, crate::code::PLAYER_IMAGE_LIMIT)?;
        let rva = 0x35ba850;
        let name = readonly(&pe, rva, 12)?;
        assert_eq!(name, b"l\0i\0b\0O\0n\0i\0");
        let s = pe
            .sections()
            .iter()
            .find(|s| within_section(s, rva, 12))
            .unwrap();
        let start = (s.file_offset + rva - s.rva) as usize;
        native[start..start + 12].copy_from_slice(b"A\0u\0x\0L\0i\0b\0");
        let mut module = LoadedModule::load(metadata, native)?;
        let unknown = module
            .invoke_static_token("Obi.dll", 0x06000080, &[45])
            .unwrap_err();
        assert!(
            format!("{unknown:#}")
                .contains("unregistered native component AuxLib!GetGroupFromPhase"),
            "{unknown:#}"
        );
        module
            .shared_runtime()
            .lock()?
            .register_native_component(&TEST)?;
        assert_eq!(
            module.invoke_static_token("Obi.dll", 0x06000080, &[45])?,
            Some(45i32.reverse_bits())
        );
        let wrong = module
            .invoke_static_token("Obi.dll", 0x0600007f, &[1, 2])
            .unwrap_err();
        assert!(
            format!("{wrong:#}").contains("export signature mismatch"),
            "{wrong:#}"
        );
        let absent = module
            .invoke_static_token("Obi.dll", 0x06000081, &[45])
            .unwrap_err();
        assert!(
            format!("{absent:#}")
                .contains("unregistered native component AuxLib!GetFlagsFromPhase"),
            "{absent:#}"
        );
        Ok(())
    }
}
