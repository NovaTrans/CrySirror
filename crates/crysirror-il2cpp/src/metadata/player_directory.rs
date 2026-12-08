// SPDX-License-Identifier: MPL-2.0
//! Windows v29 player layout with a length-prefixed XXTEA table directory.
//! Its reader is identified by the PE code that interprets the file. All
//! per-installation data used by the decode comes from the same game image.
use super::Metadata;
use anyhow::{Context, Result, ensure};
use crysirror_resource::pe::PeData;
use std::ops::Range;

pub(crate) struct Directory([Range<usize>; 31]);

impl Directory {
    pub(crate) fn metadata<'a>(&self, bytes: &'a [u8]) -> Result<Metadata<'a>> {
        let mut tables: [&[u8]; 31] = [&[]; 31];
        for (dst, range) in tables.iter_mut().zip(&self.0) {
            *dst = bytes
                .get(range.clone())
                .context("metadata table outside player file")?;
        }
        Metadata::from_tables(29, tables)
    }
}
fn word(bytes: &[u8], at: usize) -> Result<u32> {
    Ok(u32::from_le_bytes(
        bytes
            .get(at..)
            .and_then(|tail| tail.get(..4))
            .context("truncated player directory word")?
            .try_into()?,
    ))
}

fn add(rva: u32, offset: u32) -> Result<u32> {
    rva.checked_add(offset)
        .context("metadata instruction address overflow")
}

fn relative(pe: &PeData<'_>, next: u32) -> Result<u32> {
    let displacement = i32::from_le_bytes(
        pe.rva_slice(next.checked_sub(4).context("relative operand")?, 4)?
            .try_into()?,
    );
    next.checked_add_signed(displacement)
        .context("relative metadata operand outside PE")
}

// The constructor loads a compiler-encoded constant into TLS. The data are
// interpreted as a C string and the block decoder selects byte six for lane
// three of the first key word. No key or executable address is persisted.
fn key_from_loader(pe: &PeData<'_>, rva: u32) -> Result<[u8; 16]> {
    let factory = relative(pe, add(rva, 0x3c)?)?;
    ensure!(
        pe.rva_slice(add(factory, 10)?, 4)? == b"\x66\x0f\x6f\x05",
        "unexpected metadata initializer"
    );
    let constant = relative(pe, add(factory, 18)?)?;
    let transform = relative(pe, add(rva, 0x52)?)?;
    let scalar = pe.rva_slice(add(transform, 0x15e)?, 26)?;
    ensure!(
        scalar[..2] == [0x49, 0xba]
            && pe.rva_slice(add(transform, 0x17f)?, 4)? == [0x41, 0x30, 0x14, 0x00],
        "unrecognized metadata constant transform"
    );
    let decoder = relative(pe, add(rva, 0x6c)?)?;
    ensure!(
        pe.rva_slice(add(decoder, 0x12f)?, 5)? == [0x0f, 0xb6, 0x54, 0x24, 0x4e],
        "unrecognized directory key layout"
    );
    let mut key = [0u8; 16];
    for (i, (&a, b)) in pe.rva_slice(constant, 16)?.iter().zip(&mut key).enumerate() {
        *b = a ^ scalar[2 + i % 8];
        if *b == 0 {
            break;
        }
    }
    key[3] = key[6];
    Ok(key)
}

pub(crate) fn read(bytes: &mut [u8], image: &[u8]) -> Result<Option<Directory>> {
    if bytes.starts_with(&0xfab1_1bafu32.to_le_bytes()) {
        return Ok(None);
    }
    let pe = PeData::parse_with_file_limit(image, crate::code::PLAYER_IMAGE_LIMIT)?;
    let text = pe
        .sections()
        .iter()
        .find(|s| s.name == *b".text\0\0\0" && s.characteristics & 0x2000_0000 != 0)
        .context("missing IL2CPP loader code")?;
    let code = pe.rva_slice(text.rva, text.file_size as usize)?;
    const ANCHOR: &[u8] = b"\x2b\x01\x48\x98\x48\x63\x74\x08\xfc\x48\x8d\x8e";
    let mut hits = code
        .windows(ANCHOR.len())
        .enumerate()
        .filter(|(_, s)| *s == ANCHOR)
        .filter_map(|(i, _)| i.checked_sub(5))
        .filter(|&i| code[i] == 0xb8);
    let at = hits
        .next()
        .context("unrecognized IL2CPP metadata header and native reader")?;
    ensure!(hits.next().is_none(), "ambiguous metadata reader");
    let rva = text
        .rva
        .checked_add(u32::try_from(at)?)
        .context("metadata loader RVA overflow")?;
    let loader = pe.rva_slice(rva, 0x17e)?;
    ensure!(
        loader[0x37] == 0xe8
            && loader[0x4d] == 0xe8
            && loader[0x67] == 0xe8
            && loader[0x8b..0x93] == [0x80, 0x73, 0x09, 0x27, 0x80, 0x73, 0x05, 0x59],
        "unknown metadata reader layout"
    );
    // The two loops use different byte schedules. Include the table base and
    // both loop bodies in the reader profile so a changed transform fails here.
    ensure!(
        loader[0xfd..0x10f]
            == [
                0x4c, 0x63, 0x86, 0x8c, 1, 0, 0, 0x8b, 0x86, 0x94, 1, 0, 0, 5, 0xe4, 1, 0, 0
            ]
            && loader[0x138..0x143] == [0xb9, 13, 0, 0, 0, 0x2a, 0xca, 0x42, 0x32, 0x0c, 0x38]
            && loader[0x168..0x16f] == [0x8d, 0x4a, 95, 0x42, 0x32, 0x0c, 0x30],
        "unknown player metadata string transform"
    );
    let key = key_from_loader(&pe, rva)?;
    let end = word(loader, 1)?.wrapping_sub(word(bytes, 0)?) as usize;
    let size = word(
        bytes,
        end.checked_sub(4).context("metadata length position")?,
    )?
    .wrapping_add(word(loader, 17)?) as usize;
    ensure!(
        size == 636 && end >= size + 8 && end <= bytes.len(),
        "invalid player directory envelope"
    );
    let mut h = crysirror_resource::xxtea::decrypt(
        bytes.get(4..4 + size).context("truncated directory")?,
        &key,
    )
    .context("invalid player directory length word")?;
    ensure!(h.len() == 632, "unexpected player metadata directory size");
    let last = h.len() - 1;
    h.swap(0, last);
    h[9] ^= 0x27;
    h[5] ^= 0x59;
    // Field pairs consumed by Metadata::from_tables. Offsets are relative to
    // the native reader's file base + 484. Adjacent table boundaries determine
    // the generic parameter count without relying on unused directory words.
    let base = |field| {
        (word(&h, field)? as usize)
            .checked_add(484)
            .context("metadata offset overflow")
    };
    let mut ranges = std::array::from_fn(|_| 0..0);
    ranges[12] = base(0x1c8)?..base(0x268)?;
    ensure!(
        ranges[12].start >= 4 + size
            && ranges[12].end <= bytes.len()
            && ranges[12].start <= ranges[12].end,
        "invalid generic parameter table range"
    );
    for (i, off, len) in [
        (0, 0xd0, 0x11c),
        (1, 0xa4, 0x9c),
        (2, 0x194, 0x18c),
        (5, 0x138, 0xe0),
        (10, 0xb4, 0x164),
        (11, 0x174, 0x144),
        (14, 0xac, 0x15c),
        (16, 0x48, 0x218),
        (19, 0x1e8, 0x30),
        (20, 0x10, 0x17c),
        (21, 0x260, 0x100),
        (24, 0x94, 0x7c),
        (25, 0x250, 0x20c),
    ] {
        let start = base(off)?;
        let end = start
            .checked_add(word(&h, len)? as usize)
            .context("metadata size overflow")?;
        ensure!(
            start >= 4 + size && end <= bytes.len(),
            "invalid metadata table {i}"
        );
        ranges[i] = start..end;
    }
    let mut prev = 4 + size;
    for range in ranges.iter().filter(|r| !r.is_empty()) {
        ensure!(range.start >= prev, "overlapping player metadata tables");
        prev = range.end;
    }
    let directory = Directory(ranges);
    directory.metadata(bytes)?;
    for (i, b) in bytes[directory.0[1].clone()].iter_mut().enumerate() {
        *b ^= 13u8.wrapping_sub(i as u8);
    }
    for (i, b) in bytes[directory.0[2].clone()].iter_mut().enumerate() {
        *b ^= (i as u8).wrapping_add(95);
    }
    Ok(Some(directory))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_header_needs_no_native_reader() {
        let mut header = 0xfab1_1bafu32.to_le_bytes();
        assert!(read(&mut header, &[]).unwrap().is_none());
        assert!(read(&mut [0; 4], &[]).is_err());
    }

    #[test]
    #[ignore = "requires installed SAMABAKE_ROOT"]
    fn installed_directory_resolves_original_images_types_and_methods() -> Result<()> {
        let root = std::path::PathBuf::from(std::env::var("SAMABAKE_ROOT")?);
        let native = std::fs::read(root.join("GameAssembly.dll"))?;
        let mut bytes = std::fs::read(
            root.join("SamabakeScramble_Data/il2cpp_data/Metadata/global-metadata.dat"),
        )?;
        let directory = read(&mut bytes, &native)?.context("expected native directory")?;
        let m = directory.metadata(&bytes)?;
        assert_eq!(
            (m.image_count(), m.type_count(), m.method_count()),
            (112, 19319, 116995)
        );
        assert!(
            m.image_names()
                .any(|name| name.ok() == Some("Assembly-CSharp.dll"))
        );
        m.by_value_type_index("mscorlib", "System", "Int32")?;
        m.static_method_token_with_arity("mscorlib", "System", "GC", "Collect", 0)?;
        let types = crate::types::RegisteredTypes::parse(&m, &native)?;
        let resolver = types.pe.image_base() + 0x338ee0;
        assert!(crate::runtime_metadata::is_v29_initialize(&types, resolver));
        assert!(!crate::runtime_metadata::is_v29_initialize(
            &types,
            resolver + 1
        ));
        let slot = 0x41564b8;
        let crate::UsageIdentity::Class { type_def } =
            crate::RuntimeMetadata::describe(&types, slot)?
        else {
            anyhow::bail!("expected Setup class")
        };
        let setup = types.class_layout(type_def)?;
        assert_eq!(setup.name, "Setup");
        assert_eq!(setup.static_field_at(0)?.name, "_registeredSerializer");
        assert_eq!(setup.static_field_at(0)?.width, Some(1));
        let pc = 0x9bb231;
        let helper = crate::class_init::helper_va(&types)?;
        let guard = crate::class_init::decode(
            types.pe.rva_slice(pc, 32)?,
            types.pe.image_base() + u64::from(pc),
            helper,
        )?
        .unwrap();
        assert_eq!(
            guard.reload,
            Some((1, types.pe.image_base() + u64::from(slot)))
        );
        let array_slot = 0x41564b0;
        let crate::UsageIdentity::VectorClass { element } =
            crate::RuntimeMetadata::describe(&types, array_slot)?
        else {
            anyhow::bail!("expected resolver vector")
        };
        let allocation = types.pe.image_base() + 0x311680;
        assert_eq!(
            crate::vector_code::allocation(&types, allocation, array_slot)?,
            Some(element)
        );
        assert_eq!(
            crate::vector_code::allocation(&types, allocation + 1, array_slot)?,
            None
        );
        let mut module = crate::domain::Domain::new(&m, &native)?;
        module.initialize(
            "BehaviorDesigner.Runtime",
            "BehaviorDesigner.Runtime",
            "BehaviorManager",
            "DomainReset",
        )?;
        module.initialize(
            "BehaviorDesigner.Runtime",
            "BehaviorDesigner.Runtime",
            "GlobalVariables",
            "DomainReset",
        )?;
        for (slot, name) in [
            (0x4146858, "MagicaPhysicsManager"),
            (0x414deb0, "SimpleInputManager"),
        ] {
            let crate::UsageIdentity::Method {
                method_def,
                class_arguments,
                method_arguments,
            } = crate::RuntimeMetadata::describe(&types, slot)?
            else {
                anyhow::bail!("expected constructed MagicaCloth method")
            };
            let method = types.method_definition(method_def)?;
            assert_eq!(
                (method.class, method.name),
                ("CreateSingleton`1", "InitMember")
            );
            assert!(method_arguments.is_empty());
            assert_eq!(
                class_arguments,
                [m.by_value_type_index("MagicaCloth", "MagicaCloth", name)?.1]
            );
        }
        assert_eq!(
            crate::vector_code::inline_static_barrier(&types, 0x10171b5, 0x4152ca0)?,
            Some(0x4c)
        );
        assert!(crate::vector_code::inline_static_barrier(&types, 0x10171b5, slot).is_err());
        let state = crate::RuntimeMetadata::default();
        for slot in [
            0x41b1b80, 0x41564b0, 0x41564c0, 0x41bfd30, 0x41564b8, 0x41564a8, 0x41564a0,
        ] {
            let published = state.resolve(&types, slot)?;
            assert_eq!(published, state.resolve(&types, slot)?);
        }
        assert_eq!(
            module.invoke_static("mscorlib", "System", "Array", "CombineHashCodes", &[7, 11])?,
            Some(236)
        );
        Ok(())
    }
}
