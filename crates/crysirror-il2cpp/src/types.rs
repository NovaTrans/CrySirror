// SPDX-License-Identifier: MPL-2.0
//! Unity v27/v31 PE32/PE32+ file-image type registration for a bounded set of
//! ordinary static signatures. All pointer values refer to the on-disk PE.
use crate::Metadata;
use crate::code::{
    Architecture, PLAYER_IMAGE_LIMIT, Pointers, is_data, mapped_bytes, within_section,
};
use anyhow::{Context, Result, bail, ensure};
use crysirror_resource::pe::PeData;

pub use crate::native_image::{Primitive, StaticSignature};

// Unity's il2cpp-class-internals.h Il2CppMetadataRegistration pairs each
// count with a native pointer. Types, fieldOffsets and typeDefinitionsSizes
// start at native words 6, 10 and 12. Counts have alignment padding on Win64.
const CORE: [(&str, u8, Primitive); 4] = [
    ("Void", 1, Primitive::Void),
    ("Boolean", 2, Primitive::Bool),
    ("Int32", 8, Primitive::I32),
    ("UInt32", 9, Primitive::U32),
];

// v29 and v31 players set the Il2CppType valuetype bit on all four
// corlib scalar byval anchors, including System.Void.
// Keep checking all other high bits to exclude byref/pinned/modifier forms.
fn scalar_flags(version: u32, tag: u8) -> u32 {
    u32::from(tag) | if matches!(version, 29 | 31) { 0x8000 } else { 0 }
}

pub(crate) fn data<'a>(
    pe: &PeData<'a>,
    arch: Architecture,
    va: u64,
    size: usize,
) -> Result<&'a [u8]> {
    ensure!(
        va % arch.width() as u64 == 0,
        "unaligned IL2CPP type-registration pointer"
    );
    let rva = u32::try_from(
        va.checked_sub(pe.image_base())
            .context("IL2CPP registration VA below image")?,
    )?;
    ensure!(
        pe.sections()
            .iter()
            .any(|s| is_data(s) && within_section(s, rva, size)),
        "IL2CPP type registration points outside backed PE data"
    );
    pe.rva_slice(rva, size)
}

pub(crate) fn table<'a>(
    pe: &PeData<'a>,
    arch: Architecture,
    count: u64,
    addr: u64,
) -> Result<Pointers<'a>> {
    ensure!(count > 0, "empty IL2CPP registration pointer table");
    let size = usize::try_from(count)?
        .checked_mul(arch.width())
        .context("IL2CPP registration table size overflow")?;
    Ok(Pointers {
        arch,
        bytes: data(pe, arch, addr, size)?,
    })
}

pub(crate) fn type_row(pe: &PeData<'_>, table: Pointers<'_>, index: u32) -> Result<(u64, u32)> {
    let arch = table.arch;
    let va = table
        .get(index as usize)
        .context("IL2CPP type index out of bounds")?;
    let width = arch.width();
    // Il2CppType is a native-sized union followed by 32 packed bits.
    let row = data(pe, arch, va, width * 2)?;
    Ok((
        arch.word(row),
        u32::from_le_bytes(row[width..width + 4].try_into()?),
    ))
}

struct Anchor {
    row: u32,
    index: u32,
    tag: u8,
    primitive: Primitive,
}

pub struct RegisteredTypes<'m, 'p> {
    pub(crate) metadata: Metadata<'m>,
    pub(super) pe: PeData<'p>,
    pub arch: Architecture,
    pub(crate) table: Pointers<'p>,
    pub(crate) registration_rva: u32,
    pub(crate) registration_id: std::sync::Arc<()>,
    // Reverse lookup for GenericClasses, GenericInsts, and Il2CppType pointer
    // tables. Only players resolving constructed types pay for these maps.
    pointer_indices: [std::sync::Mutex<Option<std::collections::HashMap<u64, u32>>>; 3],
    core: Vec<Anchor>,
}

impl<'m, 'p> RegisteredTypes<'m, 'p> {
    pub fn parse(metadata: &Metadata<'m>, image: &'p [u8]) -> Result<Self> {
        let arch = Architecture::from_pe(image)?;
        let width = arch.width();
        let pe = PeData::parse_with_file_limit(image, PLAYER_IMAGE_LIMIT)?;
        let count = u64::try_from(metadata.type_count())?;
        ensure!(count > 0, "empty IL2CPP type definitions");
        let mut core = Vec::new();
        for (name, tag, primitive) in CORE {
            let (row, index) = metadata.by_value_type_index("mscorlib.dll", "System", name)?;
            core.push(Anchor {
                row,
                index,
                tag,
                primitive,
            });
        }
        let mut found = None;
        for section in pe
            .sections()
            .iter()
            .filter(|s| is_data(s) && mapped_bytes(s) != 0)
        {
            let region = pe.rva_slice(section.rva, mapped_bytes(section))?;
            let skip = section.rva.wrapping_neg() as usize & (width - 1);
            let Some(region) = region.get(skip..) else {
                continue;
            };
            for (index, header) in region.windows(14 * width).step_by(width).enumerate() {
                let word = |i: usize| arch.word(&header[i * width..]);
                if word(10) != count || word(12) != count {
                    continue;
                }
                if table(&pe, arch, count, word(11)).is_err()
                    || table(&pe, arch, count, word(13)).is_err()
                {
                    continue;
                }
                let Ok(entries) = table(&pe, arch, word(6), word(7)) else {
                    continue;
                };
                // An accidental pair of TypeDef-sized tables cannot identify a
                // registration. Require each corlib byval index to point back to
                // the corresponding TypeDef and carry the exact IL2CPP type tag.
                if !core.iter().all(|a| {
                    type_row(&pe, entries, a.index).is_ok_and(|(row, bits)| {
                        row == u64::from(a.row)
                            && bits >> 16 == scalar_flags(metadata.version(), a.tag)
                    })
                }) {
                    continue;
                }
                let registration_rva = section
                    .rva
                    .checked_add(u32::try_from(index * width + skip)?)
                    .context("IL2CPP registration RVA overflow")?;
                ensure!(
                    found.replace((entries, registration_rva)).is_none(),
                    "ambiguous IL2CPP metadata registration"
                );
            }
        }
        let (table, registration_rva) = found.context("IL2CPP type registration not found")?;
        Ok(Self {
            metadata: *metadata,
            pe,
            arch,
            table,
            registration_rva,
            registration_id: Default::default(),
            pointer_indices: Default::default(),
            core,
        })
    }

    pub(crate) fn registration_pair(&self, pair: usize) -> Result<(u64, u64)> {
        ensure!(pair < 7, "invalid IL2CPP registration pair");
        let w = self.arch.width();
        let rva = self
            .registration_rva
            .checked_add(u32::try_from(pair * 2 * w)?)
            .context("registration RVA overflow")?;
        let pair = self.pe.rva_slice(rva, 2 * w)?;
        Ok((self.arch.word(pair), self.arch.word(&pair[w..])))
    }

    pub(crate) fn registered_index(&self, pair: usize, va: u64) -> Result<u32> {
        let cache = match pair {
            0 => &self.pointer_indices[0],
            1 => &self.pointer_indices[1],
            3 => &self.pointer_indices[2],
            _ => bail!("invalid IL2CPP registration pointer table"),
        };
        ensure!(va != 0, "null IL2CPP registration pointer");
        let mut cache = cache
            .lock()
            .map_err(|_| anyhow::anyhow!("IL2CPP registration lookup lock poisoned"))?;
        if cache.is_none() {
            let (count, addr) = self.registration_pair(pair)?;
            ensure!(
                count <= 4_194_304,
                "IL2CPP registration lookup exceeds budget"
            );
            let entries = table(&self.pe, self.arch, count, addr)?;
            let mut map = std::collections::HashMap::new();
            map.try_reserve(entries.len())
                .context("cannot allocate IL2CPP registration lookup")?;
            for (i, bytes) in entries.bytes.chunks_exact(self.arch.width()).enumerate() {
                let address = self.arch.word(bytes);
                if address != 0 {
                    map.entry(address).or_insert(i as u32);
                }
            }
            *cache = Some(map);
        }
        cache
            .as_ref()
            .and_then(|m| m.get(&va).copied())
            .with_context(|| {
                format!("unregistered IL2CPP pointer {va:#x} in registration pair {pair}")
            })
    }

    /// Per-declaring-type native field offset, including original negative sentinels.
    pub fn field_offset(&self, owner_row: u32, index_in_class: usize) -> Result<i32> {
        let fields = self.metadata.field_count(owner_row)?;
        ensure!(index_in_class < fields, "field index outside owning type");
        let (count, field_table) = self.registration_pair(5)?;
        let base = table(&self.pe, self.arch, count, field_table)?
            .get(owner_row as usize)
            .context("fieldOffsets owner index")?;
        ensure!(base.is_multiple_of(4), "misaligned field offsets");
        let rva = u32::try_from(
            base.checked_sub(self.pe.image_base())
                .context("invalid field offsets VA")?,
        )?;
        let size = fields * 4;
        // The linker can put an all-zero offsets array in the virtual tail of
        // .data (as for RG.Setup). Windows maps that range as zeroes.
        let mut sections = self.pe.sections().iter().filter(|s| {
            s.characteristics & 0x6000_0000 == 0x4000_0000
                && s.characteristics & 0xc0 != 0
                && rva.checked_sub(s.rva).is_some_and(|o| {
                    (o as usize)
                        .checked_add(size)
                        .is_some_and(|end| end <= s.virtual_size as usize)
                })
        });
        let section = sections
            .next()
            .context("field offsets outside mapped PE data")?;
        ensure!(sections.next().is_none(), "ambiguous PE field offset range");
        let at = rva
            .checked_add(u32::try_from(4 * index_in_class)?)
            .context("field offset RVA overflow")?;
        let backed = section.file_size.saturating_sub(at - section.rva).min(4) as usize;
        let mut word = [0; 4];
        if backed > 0 {
            word[..backed].copy_from_slice(self.pe.rva_slice(at, backed)?);
        }
        Ok(i32::from_le_bytes(word))
    }

    pub(crate) fn primitive(&self, index: u32) -> Result<Primitive> {
        let (row, bits) = type_row(&self.pe, self.table, index)?;
        // Ignore parameter attrs in the low 16 bits; compare the full tag/flag word.
        if let Some(anchor) = self.core.iter().find(|a| {
            u64::from(a.row) == row && bits >> 16 == scalar_flags(self.metadata.version(), a.tag)
        }) {
            Ok(anchor.primitive)
        } else {
            bail!(
                "unsupported IL2CPP scalar type index {index}, tag {:#x}, modifiers {:#x}",
                (bits >> 16) & 255,
                bits >> 24
            )
        }
    }

    pub fn static_signature(&self, image: &str, token: u32) -> Result<StaticSignature> {
        let (result, params) = self.metadata.static_method_type_indices(image, token)?;
        ensure!(
            params.len() <= Architecture::MAX_SCALAR_ARGS,
            "IL2CPP scalar argument budget exceeded"
        );
        let result = self.primitive(result)?;
        let parameters = params
            .into_iter()
            .map(|idx| {
                let value = self.primitive(idx)?;
                ensure!(value != Primitive::Void, "void IL2CPP parameter");
                Ok(value)
            })
            .collect::<Result<_>>()?;
        Ok(StaticSignature { result, parameters })
    }
}

pub fn static_signature(
    metadata: &Metadata<'_>,
    game_assembly: &[u8],
    image: &str,
    token: u32,
) -> Result<StaticSignature> {
    RegisteredTypes::parse(metadata, game_assembly)?.static_signature(image, token)
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Context;
    use std::{fs, path::PathBuf};

    #[test]
    #[ignore = "set AMANATSU_ROOT to the installed Unity 6000.0.65f1 player"]
    fn unity6_v31_static_methods_resolve_and_execute_from_player_files() -> Result<()> {
        let root = PathBuf::from(std::env::var_os("AMANATSU_ROOT").context("AMANATSU_ROOT")?);
        let image = fs::read(root.join("GameAssembly.dll"))?;
        let bytes =
            fs::read(root.join("AmanatsuLocation_Data/il2cpp_data/Metadata/global-metadata.dat"))?;
        let metadata = Metadata::parse(&bytes)?;
        assert_eq!(
            (
                metadata.version(),
                metadata.image_count(),
                metadata.type_count(),
                metadata.method_count()
            ),
            (31, 132, 23078, 134750)
        );
        let types = RegisteredTypes::parse(&metadata, &image)?;
        assert_eq!(types.table.len(), 83112);
        let cases = [
            (
                "mscorlib",
                "System",
                "Array",
                "CombineHashCodes",
                2,
                0x0600_0d03,
                0x022e_1760,
            ),
            (
                "Unity.Collections",
                "Unity.Collections",
                "CollectionHelper",
                "AssumePositive",
                1,
                0x0600_00aa,
                0x012e_f8a0,
            ),
        ];
        for (assembly, ns, class, method, arity, token, rva) in cases {
            assert_eq!(
                metadata.static_method_token_with_arity(assembly, ns, class, method, arity)?,
                token
            );
            assert_eq!(
                types.static_signature(assembly, token)?,
                StaticSignature {
                    result: Primitive::I32,
                    parameters: vec![Primitive::I32; arity as usize]
                }
            );
            assert_eq!(crate::code::method_rva(&image, assembly, token)?, rva);
        }
        let namespace = "CharacterCreation.UI.View.Accessory";
        let method = "<Draw>g__Add|8_25";
        let token = metadata.static_method_token_with_arity(
            "Assembly-CSharp",
            namespace,
            "VisibleTimingEdit",
            method,
            2,
        )?;
        assert_eq!(token, 0x0600_1d6a);
        assert_eq!(
            crate::code::method_rva(&image, "Assembly-CSharp", token)?,
            0x008c_0a70
        );
        drop(types);
        let mut vm = crate::domain::LoadedModule::load(bytes, image)?;
        for (a, b) in [(7i32, 11i32), (-1, 9), (i32::MAX, i32::MIN)] {
            assert_eq!(
                vm.invoke_static("mscorlib", "System", "Array", "CombineHashCodes", &[a, b])?,
                Some(a.wrapping_mul(33) ^ b)
            );
        }
        assert_eq!(
            vm.invoke_static(
                "Unity.Collections",
                "Unity.Collections",
                "CollectionHelper",
                "AssumePositive",
                &[91]
            )?,
            Some(91)
        );
        for (old, new) in [(1, 4), (12, 8), (0, -1)] {
            assert_eq!(
                vm.invoke_static(
                    "Assembly-CSharp",
                    namespace,
                    "VisibleTimingEdit",
                    method,
                    &[old, new]
                )?,
                Some(old | new)
            );
        }
        assert_eq!(vm.compiled_count(), 3);
        Ok(())
    }

    #[test]
    #[ignore = "set ROOM_GIRL_ROOT to the installed 2020.3 standalone player"]
    fn installed_type_registration_resolves_image_local_method_signatures() -> Result<()> {
        let root = PathBuf::from(std::env::var_os("ROOM_GIRL_ROOT").context("ROOM_GIRL_ROOT")?);
        let image = fs::read(root.join("GameAssembly.dll"))?;
        let globals =
            fs::read(root.join("RoomGirl_Data/il2cpp_data/Metadata/global-metadata.dat"))?;
        let metadata = Metadata::parse(&globals)?;
        let types = RegisteredTypes::parse(&metadata, &image)?;
        assert_eq!(types.table.len(), 45673);
        let hash = metadata.static_method_token_with_arity(
            "mscorlib",
            "System",
            "Array",
            "CombineHashCodes",
            2,
        )?;
        assert_eq!(hash, 0x0600_039c);
        assert_eq!(
            types.static_signature("mscorlib", hash)?,
            StaticSignature {
                result: Primitive::I32,
                parameters: vec![Primitive::I32; 2]
            }
        );
        assert_eq!(
            types.static_signature("mscorlib", 0x0600_06f3)?,
            StaticSignature {
                result: Primitive::U32,
                parameters: vec![Primitive::Bool]
            }
        );
        let identity = types.static_signature("Unity.Collections", 0x0600_0042)?;
        assert_eq!(
            identity,
            StaticSignature {
                result: Primitive::I32,
                parameters: vec![Primitive::I32]
            }
        );
        assert!(
            types
                .static_signature("Unity.Mathematics", 0x0600_0003)
                .is_err()
        ); // float argument
        assert!(types.static_signature("Unity.Mathematics", hash).is_err()); // token belongs to another image
        assert!(types.static_signature("mscorlib", 0x0200_039c).is_err());
        Ok(())
    }
}
