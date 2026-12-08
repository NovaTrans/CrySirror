// SPDX-License-Identifier: MPL-2.0
//! Read the Windows x86/AMD64 IL2CPP v27 / v31 codegen module prefix, as stored on disk.
//! Unity 2020.3's Il2CppCodeGenModule begins with moduleName, methodPointerCount
//! and methodPointers. The metadata token's one-based RID selects an entry.
//! All addresses here belong to the input image, never to the running process.
use anyhow::{Context, Result, ensure};
use crysirror_resource::pe::{PeData, PeSection};
use std::collections::HashSet;

pub(super) const PLAYER_IMAGE_LIMIT: usize = 512 << 20;

const EXECUTE: u32 = 0x2000_0000;
const READ: u32 = 0x4000_0000;
const INITIALIZED_DATA: u32 = 0x40;

pub(super) fn mapped_bytes(section: &PeSection) -> usize {
    section.virtual_size.min(section.file_size) as usize
}

pub(super) fn is_data(section: &PeSection) -> bool {
    section.characteristics & (READ | EXECUTE | INITIALIZED_DATA) == READ | INITIALIZED_DATA
}

pub(super) fn within_section(section: &PeSection, rva: u32, len: usize) -> bool {
    rva.checked_sub(section.rva)
        .and_then(|offset| (offset as usize).checked_add(len))
        .is_some_and(|end| end <= mapped_bytes(section))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Architecture {
    X86,
    Amd64,
}

impl Architecture {
    pub fn from_pe(file: &[u8]) -> Result<Self> {
        ensure!(file.starts_with(b"MZ"), "missing IL2CPP DOS header");
        let offset = file.get(0x3c..0x40).context("truncated DOS header")?;
        let nt = u32::from_le_bytes(offset.try_into()?) as usize;
        let header = file.get(nt..).context("invalid PE offset")?;
        ensure!(header.starts_with(b"PE\0\0"), "invalid PE signature");
        match (header.get(4..6), header.get(24..26)) {
            (Some([0x4c, 1]), Some([0x0b, 1])) => Ok(Self::X86),
            (Some([0x64, 0x86]), Some([0x0b, 2])) => Ok(Self::Amd64),
            _ => anyhow::bail!("unsupported IL2CPP PE machine/optional header combination"),
        }
    }

    pub(super) const MAX_SCALAR_ARGS: usize = 32;

    pub(super) fn width(self) -> usize {
        match self {
            Self::X86 => 4,
            Self::Amd64 => 8,
        }
    }

    pub(super) fn word(self, bytes: &[u8]) -> u64 {
        match self {
            Self::X86 => u64::from(u32::from_le_bytes(bytes[..4].try_into().unwrap())),
            Self::Amd64 => u64::from_le_bytes(bytes[..8].try_into().unwrap()),
        }
    }
}

/// Packed guest pointer words. Every table is already bounded to backed PE data.
#[derive(Clone, Copy)]
pub(super) struct Pointers<'a> {
    pub(super) arch: Architecture,
    pub(super) bytes: &'a [u8],
}

impl Pointers<'_> {
    pub(super) fn len(self) -> usize {
        self.bytes.len() / self.arch.width()
    }
    pub(super) fn get(self, index: usize) -> Option<u64> {
        let w = self.arch.width();
        let start = index.checked_mul(w)?;
        Some(
            self.arch
                .word(self.bytes.get(start..start.checked_add(w)?)?),
        )
    }
}
/// Resolve a retained, non-generic MethodDef to its file-backed code RVA.
/// Null slots (e.g. stripped or abstract methods) have no native target.
pub fn method_rva(game_assembly: &[u8], image_name: &str, method_token: u32) -> Result<u32> {
    let arch = Architecture::from_pe(game_assembly)?;
    let pe = PeData::parse_with_file_limit(game_assembly, PLAYER_IMAGE_LIMIT)?;
    let table = module_table(&pe, arch, image_name)?;
    Ok(method_body(&pe, table, image_name, method_token)?.0)
}

pub(super) fn module_table<'a>(
    pe: &PeData<'a>,
    arch: Architecture,
    image_name: &str,
) -> Result<Pointers<'a>> {
    let name = if image_name.ends_with(".dll") {
        image_name.to_owned()
    } else {
        format!("{image_name}.dll")
    };
    registered_modules(pe, arch, &[&name])?
        .remove(name.as_str())
        .with_context(|| format!("no backed IL2CPP method table for {image_name}"))
}

// Find all CodeGenModule headers in two passes over file-backed data. A name
// can also be a suffix of another assembly name. The pointer in the actual
// header identifies its precise starting byte.
fn registered_modules<'p, 'm>(
    pe: &PeData<'p>,
    arch: Architecture,
    names: &[&'m str],
) -> Result<std::collections::HashMap<&'m str, Pointers<'p>>> {
    use std::collections::HashMap;
    let mut expected = HashSet::new();
    let mut lengths = Vec::new();
    for &name in names {
        ensure!(
            !name.is_empty() && name.len() <= 1024 && !name.contains('\0'),
            "invalid IL2CPP image name"
        );
        ensure!(expected.insert(name), "duplicate IL2CPP image {name}");
        lengths.push(name.len());
    }
    lengths.sort_unstable();
    lengths.dedup();
    let sections = pe
        .sections()
        .iter()
        .filter(|s| is_data(s) && mapped_bytes(s) != 0)
        .map(|s| Ok((s, pe.rva_slice(s.rva, mapped_bytes(s))?)))
        .collect::<Result<Vec<_>>>()?;
    let mut addresses = HashMap::new();
    for &(section, bytes) in &sections {
        for (i, _) in bytes
            .windows(5)
            .enumerate()
            .filter(|(_, s)| *s == b".dll\0")
        {
            let end = i + 4;
            for &len in lengths.iter().take_while(|&&len| len <= end) {
                let start = end - len;
                if let Ok(text) = std::str::from_utf8(&bytes[start..end])
                    && let Some(&name) = expected.get(text)
                {
                    ensure!(addresses.len() < 1_048_576, "IL2CPP module name budget");
                    let va = pe
                        .image_base()
                        .checked_add(u64::from(section.rva) + start as u64)
                        .context("PE module name VA overflow")?;
                    addresses.insert(va, name);
                }
            }
        }
    }
    let mut result = HashMap::new();
    let width = arch.width();
    for &(section, bytes) in &sections {
        let align = section.rva.wrapping_neg() as usize & (width - 1);
        let Some(bytes) = bytes.get(align..) else {
            continue;
        };
        for header in bytes.windows(3 * width).step_by(width) {
            let Some(&name) = addresses.get(&arch.word(header)) else {
                continue;
            };
            let count = u32::from_le_bytes(header[width..width + 4].try_into()?);
            let table_va = arch.word(&header[2 * width..]);
            if count == 0 || count > 0x00ff_ffff || table_va % width as u64 != 0 {
                continue;
            }
            let Some(rva) = table_va
                .checked_sub(pe.image_base())
                .and_then(|n| u32::try_from(n).ok())
            else {
                continue;
            };
            let size = count as usize * width;
            if !sections.iter().any(|(s, _)| within_section(s, rva, size)) {
                continue;
            }
            let table = Pointers {
                arch,
                bytes: pe.rva_slice(rva, size)?,
            };
            ensure!(
                result.insert(name, table).is_none(),
                "ambiguous IL2CPP codegen module {name}"
            );
        }
    }
    Ok(result)
}

/// Direct native calls carry a VA; MethodDef tokens are local to an image.
/// Reject shared implementations when the direct instruction cannot identify
/// which registered managed signature was intended.
pub(super) struct CallIndex<'m> {
    names: Vec<&'m str>,
    targets: Vec<(u64, u32, u32)>,
}
#[derive(Debug)]
pub(crate) struct UnregisteredCallee(pub u64);
impl std::fmt::Display for UnregisteredCallee {
    fn fmt(&self,f:&mut std::fmt::Formatter<'_>)->std::fmt::Result {write!(f,"no registered native callee at guest VA {:#x}",self.0)}
}
impl std::error::Error for UnregisteredCallee {}

impl<'m> CallIndex<'m> {
    pub(super) fn build(
        meta: &crate::Metadata<'m>,
        pe: &PeData,
        arch: Architecture,
    ) -> Result<Self> {
        ensure!(
            meta.image_count() <= 16384,
            "IL2CPP assembly count exceeds lookup budget"
        );
        let names = meta.image_names().collect::<Result<Vec<_>>>()?;
        let tables = registered_modules(pe, arch, &names)?;
        let mut targets = Vec::new();
        let mut slots = 0usize;
        for (idx, &name) in names.iter().enumerate() {
            let Some(table) = tables.get(name) else {
                continue;
            };
            slots = slots
                .checked_add(table.len())
                .context("native target index overflow")?;
            ensure!(slots <= 1_048_576, "native target index budget");
            targets.try_reserve(table.len())?;
            for (rid, word) in table.bytes.chunks_exact(arch.width()).enumerate() {
                let target = arch.word(word);
                if target != 0 {
                    targets.push((target, idx as u32, 0x0600_0001 + rid as u32));
                }
            }
        }
        targets.sort_unstable();
        Ok(Self { names, targets })
    }
    pub(super) fn contains(&self, va:u64) -> bool {
        self.targets.binary_search_by_key(&va, |entry| entry.0).is_ok()
    }
    pub(super) fn lookup(&self, va: u64) -> Result<(&'m str, u32)> {
        let i = self.targets.partition_point(|entry| entry.0 < va);
        let &(_, idx, token) = self
            .targets
            .get(i)
            .filter(|entry| entry.0 == va)
            .ok_or(UnregisteredCallee(va))?;
        ensure!(
            self.targets.get(i + 1).is_none_or(|entry| entry.0 != va),
            "ambiguous shared native destination {va:#x}"
        );
        Ok((self.names[idx as usize], token))
    }
}

/// Bound code by the next same-module method, executable section and decode budget.
pub(super) fn method_body<'a>(
    pe: &PeData<'a>,
    table: Pointers<'_>,
    image_name: &str,
    method_token: u32,
) -> Result<(u32, &'a [u8])> {
    let rid = method_token & 0x00ff_ffff;
    ensure!(
        method_token >> 24 == 6 && rid != 0,
        "invalid IL2CPP MethodDef token"
    );
    let va = table.get((rid - 1) as usize).with_context(|| {
        format!(
            "IL2CPP method RID {rid} exceeds {image_name} pointer count {}",
            table.len()
        )
    })?;
    ensure!(
        va != 0,
        "IL2CPP method {image_name} 0x{method_token:08x} has no native pointer"
    );
    let rva = va
        .checked_sub(pe.image_base())
        .and_then(|x| u32::try_from(x).ok())
        .context("IL2CPP code VA outside image")?;
    let section = pe
        .sections()
        .iter()
        .find(|s| s.characteristics & EXECUTE != 0 && within_section(s, rva, 1))
        .context("IL2CPP method points outside executable section")?;
    let section_remaining = mapped_bytes(section) - (rva - section.rva) as usize;
    let next = table
        .bytes
        .chunks_exact(table.arch.width())
        .map(|word| table.arch.word(word))
        .filter(|&addr| addr > va)
        .min();
    let length = next
        .map_or(4096, |addr| (addr - va).min(4096) as usize)
        .min(section_remaining);
    Ok((rva, pe.rva_slice(rva, length)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Vec<u8> {
        let mut bytes = vec![0; 0x600];
        bytes[..2].copy_from_slice(b"MZ");
        bytes[0x3c..0x40].copy_from_slice(&0x80_u32.to_le_bytes());
        bytes[0x80..0x88].copy_from_slice(b"PE\0\0\x64\x86\x02\x00");
        bytes[0x94..0x96].copy_from_slice(&240_u16.to_le_bytes());
        bytes[0x98..0x9a].copy_from_slice(&0x20b_u16.to_le_bytes());
        let base = 0x180000000_u64;
        bytes[0xb0..0xb8].copy_from_slice(&base.to_le_bytes());
        bytes[0xd0..0xd4].copy_from_slice(&0x3000_u32.to_le_bytes());
        bytes[0xd4..0xd8].copy_from_slice(&0x200_u32.to_le_bytes());
        for (i, flags) in [READ | INITIALIZED_DATA, READ | EXECUTE | 0x20]
            .into_iter()
            .enumerate()
        {
            let s = 0x188 + 40 * i;
            for (off, value) in [
                (8, 0x180),
                (12, (i as u32 + 1) * 4096),
                (16, 0x200),
                (20, (i as u32 + 1) * 512),
                (36, flags),
            ] {
                bytes[s + off..s + off + 4].copy_from_slice(&value.to_le_bytes());
            }
        }
        bytes[0x200..0x209].copy_from_slice(b"Game.dll\0");
        bytes[0x218..0x220].copy_from_slice(&(base + 0x1000).to_le_bytes());
        bytes[0x220] = 2;
        bytes[0x228..0x230].copy_from_slice(&(base + 0x1080).to_le_bytes());
        bytes[0x288..0x290].copy_from_slice(&(base + 0x2012).to_le_bytes());
        bytes
    }

    // Self-authored v27 fixture with independent mscorlib and Example images.
    // Every VA, Il2CppType union, and registration-table element occupies four bytes.
    fn pe32_fixture() -> (Vec<u8>, Vec<u8>) {
        fn put(bytes: &mut [u8], at: usize, value: u32) {
            bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
        }
        let mut metadata = vec![0; 256];
        put(&mut metadata, 0, 0xfab1_1baf);
        put(&mut metadata, 4, 27);
        put(&mut metadata, 8, 256);
        let mut table = |slot: usize, bytes: &[u8]| {
            let offset = metadata.len() as u32;
            put(&mut metadata, 8 + slot * 8, offset);
            put(&mut metadata, 12 + slot * 8, bytes.len() as u32);
            metadata.extend_from_slice(bytes);
        };
        let mut strings = Vec::new();
        let mut string = |value: &str| {
            let start = strings.len() as u32;
            strings.extend_from_slice(value.as_bytes());
            strings.push(0);
            start
        };
        let empty = string("");
        let mscorlib = string("mscorlib");
        let corlib_image = string("mscorlib.dll");
        let game = string("Example");
        let game_image = string("Example.dll");
        let system = string("System");
        let method_names = [string("Subtract"), string("CallSubtractThenAddSeven")];
        let classes = ["Void", "Boolean", "Int32", "UInt32", "Math"].map(string);
        table(2, &strings);
        let mut methods = [[0; 32]; 2];
        for (i, method) in methods.iter_mut().enumerate() {
            put(method, 0, method_names[i]);
            put(method, 4, 4); // Math
            put(method, 8, 2); // Int32
            put(method, 12, 2 * i as u32);
            put(method, 16, u32::MAX);
            put(method, 20, 0x0600_0001 + i as u32);
            method[24] = 0x10;
            method[30] = 2;
        }
        table(5, methods.as_flattened());
        let mut parameters = [0; 48];
        for (i, row) in parameters.chunks_exact_mut(12).enumerate() {
            put(row, 4, 0x0800_0001 + i as u32);
            put(row, 8, 2);
        }
        table(10, &parameters);
        let mut types = [[0; 88]; 5];
        for (index, row) in types.iter_mut().enumerate() {
            put(row, 0, classes[index]);
            put(row, 4, if index == 4 { empty } else { system });
            put(row, 8, index as u32);
            put(row, 12, u32::MAX);
            put(row, 24, u32::MAX);
            row[64] = if index == 4 { 2 } else { 0 };
        }
        table(19, types.as_flattened());
        let mut images = [[0; 40]; 2];
        put(&mut images[0], 0, corlib_image);
        put(&mut images[0], 12, 4);
        put(&mut images[1], 0, game_image);
        put(&mut images[1], 4, 1);
        put(&mut images[1], 8, 4);
        put(&mut images[1], 12, 1);
        table(20, images.as_flattened());
        let mut assemblies = [[0; 64]; 2];
        put(&mut assemblies[0], 16, mscorlib);
        put(&mut assemblies[1], 0, 1);
        put(&mut assemblies[1], 16, game);
        table(21, assemblies.as_flattened());

        let mut image = vec![0; 0x600];
        image[..2].copy_from_slice(b"MZ");
        put(&mut image, 0x3c, 0x80);
        image[0x80..0x88].copy_from_slice(b"PE\0\0\x4c\x01\x02\0");
        image[0x94..0x96].copy_from_slice(&224u16.to_le_bytes());
        image[0x98..0x9a].copy_from_slice(&0x10bu16.to_le_bytes());
        let base = 0x0040_0000;
        put(&mut image, 0xb4, base);
        put(&mut image, 0xd0, 0x3000);
        put(&mut image, 0xd4, 0x200);
        for (index, flags) in [READ | INITIALIZED_DATA, READ | EXECUTE | 0x20]
            .into_iter()
            .enumerate()
        {
            let header = 0x178 + 40 * index;
            put(&mut image, header + 8, 0x200);
            put(&mut image, header + 12, (index as u32 + 1) * 0x1000);
            put(&mut image, header + 16, 0x200);
            put(&mut image, header + 20, (index as u32 + 1) * 0x200);
            put(&mut image, header + 36, flags);
        }

        image[0x200..0x20c].copy_from_slice(b"Example.dll\0");
        // Codegen module: name pointer, count and method-pointer table.
        put(&mut image, 0x210, base + 0x1000);
        put(&mut image, 0x214, 2);
        put(&mut image, 0x218, base + 0x1044);
        put(&mut image, 0x244, base + 0x2000);
        put(&mut image, 0x248, base + 0x2020);
        // Metadata registration and the 5 entries in each data pointer table.
        for (word, value) in [
            (6, 5),
            (7, base + 0x10c4),
            (10, 5),
            (11, base + 0x1124),
            (12, 5),
            (13, base + 0x1144),
        ] {
            put(&mut image, 0x280 + 4 * word, value);
        }
        for (index, tag) in [1, 2, 8, 9, 0x12].into_iter().enumerate() {
            let at = 0x2e4 + index * 8;
            put(
                &mut image,
                0x2c4 + 4 * index,
                base + 0x1000 + (at - 0x200) as u32,
            );
            put(&mut image, at, index as u32);
            put(&mut image, at + 4, tag << 16);
            put(&mut image, 0x324 + 4 * index, base + 0x1160);
            put(&mut image, 0x344 + 4 * index, base + 0x1170);
        }
        // mov eax,[esp+4]; mov ecx,[esp+8]; sub eax,ecx; ret
        image[0x400..0x40b]
            .copy_from_slice(&[0x8b, 0x44, 0x24, 4, 0x8b, 0x4c, 0x24, 8, 0x2b, 0xc1, 0xc3]);
        let wrapper = [
            0x8b, 0x44, 0x24, 4, // mov eax,[esp+4] (lhs)
            0x8b, 0x4c, 0x24, 8, // mov ecx,[esp+8] (rhs)
            0x6a, 0, 0x51, 0x50, // push null MethodInfo; push rhs; push lhs
            0xe8, 0xcf, 0xff, 0xff, 0xff, // call 0x2000 from 0x202c
            0x83, 0xc4, 12, // add esp,12
            0x83, 0xc0, 7, 0xc3, // add eax,7; ret
        ];
        image[0x420..0x420 + wrapper.len()].copy_from_slice(&wrapper);
        (metadata, image)
    }

    #[test]
    fn loads_pe32_registration_and_invokes_two_cdecl_arguments() -> Result<()> {
        let (metadata, image) = pe32_fixture();
        assert_eq!(Architecture::from_pe(&image)?, Architecture::X86);
        assert_eq!(method_rva(&image, "Example", 0x0600_0001)?, 0x2000);
        let mut module = crate::LoadedModule::load(metadata, image)?;
        for (lhs, rhs) in [(9i32, 4i32), (4, 9), (i32::MIN, 1)] {
            assert_eq!(
                module.invoke_static("Example", "", "Math", "Subtract", &[lhs, rhs])?,
                Some(lhs.wrapping_sub(rhs))
            );
        }
        assert_eq!(module.compiled_count(), 1);
        Ok(())
    }

    #[test]
    fn resolves_pe32_relative_call_with_live_stack_arguments_and_return() -> Result<()> {
        let (metadata, image) = pe32_fixture();
        let mut module = crate::LoadedModule::load(metadata, image)?;
        // Compile the wrapper first, forcing its E8 dependency to be resolved.
        for (lhs, rhs) in [(17i32, 3i32), (3, 17), (i32::MIN, 1)] {
            assert_eq!(
                module.invoke_static(
                    "Example",
                    "",
                    "Math",
                    "CallSubtractThenAddSeven",
                    &[lhs, rhs]
                )?,
                Some(lhs.wrapping_sub(rhs).wrapping_add(7))
            );
        }
        assert_eq!(module.compiled_count(), 2);
        Ok(())
    }

    #[test]
    fn direct_call_uses_the_callee_image_when_tokens_are_equal() -> Result<()> {
        let (mut meta, mut image) = pe32_fixture();
        let start = |slot: usize| {
            u32::from_le_bytes(meta[8 + slot * 8..12 + slot * 8].try_into().unwrap()) as usize
        };
        let (methods, types) = (start(5), start(19));
        // Put Subtract on mscorlib Int32 and its caller on Example.Math.
        // Each owning image now has exactly one method, numbered RID 1.
        meta[methods + 4..methods + 8].copy_from_slice(&2u32.to_le_bytes());
        meta[methods + 32 + 20..methods + 32 + 24].copy_from_slice(&0x0600_0001u32.to_le_bytes());
        meta[types + 2 * 88 + 64..types + 2 * 88 + 66].copy_from_slice(&1u16.to_le_bytes());
        meta[types + 4 * 88 + 36..types + 4 * 88 + 40].copy_from_slice(&1u32.to_le_bytes());
        meta[types + 4 * 88 + 64..types + 4 * 88 + 66].copy_from_slice(&1u16.to_le_bytes());
        image[0x220..0x22d].copy_from_slice(b"mscorlib.dll\0");
        for (at, value) in [
            (0x214, 1u32),
            (0x218, 0x401048),
            (0x230, 0x401020),
            (0x234, 1),
            (0x238, 0x401044),
        ] {
            image[at..at + 4].copy_from_slice(&value.to_le_bytes());
        }
        let mut module = crate::LoadedModule::load(meta.clone(), image.clone())?;
        assert_eq!(
            module.invoke_static_token("Example", 0x06000001, &[17, 3])?,
            Some(21)
        );
        assert_eq!(
            module.invoke_static_token("mscorlib", 0x06000001, &[17, 3])?,
            Some(14)
        );
        assert_eq!(module.compiled_count(), 2);
        // Add an alias for the destination in another module. An E8 alone
        // cannot distinguish which managed signature the shared code means.
        image[0x214..0x218].copy_from_slice(&2u32.to_le_bytes());
        image[0x24c..0x250].copy_from_slice(&0x402000u32.to_le_bytes());
        let mut ambiguous = crate::LoadedModule::load(meta, image)?;
        let error = ambiguous
            .invoke_static_token("Example", 0x06000001, &[17, 3])
            .unwrap_err();
        assert!(format!("{error:#}").contains("ambiguous shared native destination"));
        Ok(())
    }

    #[test]
    fn rejects_machine_magic_mismatch_and_invalid_pe32_type_pointer() {
        let (metadata, mut image) = pe32_fixture();
        image[0x98..0x9a].copy_from_slice(&0x20bu16.to_le_bytes());
        assert!(Architecture::from_pe(&image).is_err());
        image[0x98..0x9a].copy_from_slice(&0x10bu16.to_le_bytes());
        image[0x2c4..0x2c8].copy_from_slice(&0xffff_fffcu32.to_le_bytes());
        assert!(crate::LoadedModule::load(metadata, image).is_err());
    }

    /// Exercises owner-provided 2020.3.33f1 files without distributing native images.
    #[test]
    #[ignore = "requires ROOM_GIRL_DATA pointing at RoomGirl_Data"]
    fn room_girl_initializer_method_tables() -> Result<()> {
        let data =
            std::path::PathBuf::from(std::env::var_os("ROOM_GIRL_DATA").context("ROOM_GIRL_DATA")?);
        let bytes = std::fs::read(data.join("il2cpp_data/Metadata/global-metadata.dat"))?;
        let metadata = crate::Metadata::parse(&bytes)?;
        let image = std::fs::read(
            data.parent()
                .context("player directory")?
                .join("GameAssembly.dll"),
        )?;
        let manifest: serde_json::Value =
            serde_json::from_slice(&std::fs::read(data.join("RuntimeInitializeOnLoads.json"))?)?;
        let callbacks = manifest["root"]
            .as_array()
            .context("initialize manifest root")?;
        let mut resolved = 0;
        for cb in callbacks {
            let field = |key: &str| cb[key].as_str().context("initialize manifest field");
            let (a, ns, c, m) = (
                field("assemblyName")?,
                field("nameSpace")?,
                field("className")?,
                field("methodName")?,
            );
            let token = metadata.static_method_token(a, ns, c, m);
            if a.starts_with("Sirenix.") {
                assert!(token.is_err());
                continue;
            }
            let token = token?;
            let rva = method_rva(&image, a, token)?;
            if a == "Unity.Collections" && c == "xxHash3" {
                assert_eq!((token, rva), (0x060000be, 0x2792a50));
            }
            if c == "XRSystem" {
                assert_eq!((token, rva), (0x060010b7, 0x8186a0));
            }
            resolved += 1;
        }
        assert_eq!((callbacks.len(), resolved), (28, 18));
        Ok(())
    }

    #[test]
    fn selects_backed_executable_target_by_rid() {
        let bytes = fixture();
        assert_eq!(method_rva(&bytes, "Game", 0x0600_0002).unwrap(), 0x2012);
        assert!(method_rva(&bytes, "Game.dll", 0x0600_0001).is_err());
        assert!(method_rva(&bytes, "Game", 0x0600_0003).is_err());
        assert!(method_rva(&bytes, "Game", 0x0200_0001).is_err());
    }

    #[test]
    fn rejects_non_executable_targets_and_duplicate_candidates() {
        let mut bytes = fixture();
        bytes[0x288..0x290].copy_from_slice(&0x180001000_u64.to_le_bytes());
        assert!(method_rva(&bytes, "Game", 0x0600_0002).is_err());
        let mut bytes = fixture();
        bytes.copy_within(0x218..0x230, 0x248);
        assert!(method_rva(&bytes, "Game", 0x0600_0002).is_err());
    }
}
