// SPDX-License-Identifier: MPL-2.0
//! v27 Win64 InitializeRuntimeMetadata. The generated caller passes the address
//! of an aligned writable word. An odd value is an encoded reference. The native
//! resolver replaces it with a pointer only after resolving it successfully.
//! Our guest addresses designate module-owned identities, never host pointers.
//! The 2020.3 Room Girl Win64 build jumps from RVA 0x384930 to 0x34b360,
//! then 0x34b1e0. Its switch passes a type index to RVA 0x345eb0 for usage 1.
//! It sends usages 3 and 6 to 0x341aa0, which selects a global MethodDefinition or a
//! 12-byte registered MethodSpec. All ten generated calls in
//! Unity.Collections.xxHash3.Initialize use these three usage kinds.
use crate::{
    code::{Architecture, is_data, within_section},
    types::{RegisteredTypes, data, table},
};
use anyhow::{Context, Result, bail, ensure};
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex},
};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum UsageIdentity {
    StringLiteral {
        index: u32,
    },
    Class {
        type_def: u32,
    },
    /// The one-dimensional, zero-based array class for a registered element type.
    VectorClass {
        element: u32,
    },
    /// Closed Il2CppClass: global definition and ordered registered by-value
    /// arguments. Field attributes on the referring Il2CppType do not
    /// participate in a runtime class identity.
    GenericClass {
        type_def: u32,
        arguments: Vec<u32>,
    },
    /// The Il2CppType registration pointer. This is a different runtime
    /// handle from the Il2CppClass resolved for a TypeInfo usage.
    Type {
        type_index: u32,
    },
    Method {
        method_def: u32,
        class_arguments: Vec<u32>,
        method_arguments: Vec<u32>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedUsage {
    pub handle: u64,
    pub identity: UsageIdentity,
}

pub struct RuntimeMethod<'a> {
    pub image: &'a str,
    pub namespace: &'a str,
    pub class: &'a str,
    pub name: &'a str,
    pub owner: u32,
    pub token: u32,
    pub return_type: u32,
    pub parameters: Vec<u32>,
    pub flags: u16,
    pub class_arity: usize,
    pub method_arity: usize,
}

impl<'m> RegisteredTypes<'m, '_> {
    pub fn class_identity(&self, index: u32) -> Result<UsageIdentity> {
        ensure!(
            self.arch == Architecture::Amd64 && matches!(self.metadata.version(), 27 | 29),
            "unsupported runtime class registration ABI"
        );
        let va = self
            .table
            .get(index as usize)
            .context("IL2CPP class type index")?;
        let row = data(&self.pe, self.arch, va, 16)?;
        let bits = u32::from_le_bytes(row[8..12].try_into()?);
        match bits >> 16 {
            tag @ (0x01..=0x0e | 0x16 | 0x18 | 0x19 | 0x1c) => {
                let name = match tag {
                    1=>"Void",2=>"Boolean",3=>"Char",4=>"SByte",5=>"Byte",6=>"Int16",7=>"UInt16",8=>"Int32",9=>"UInt32",10=>"Int64",11=>"UInt64",12=>"Single",13=>"Double",14=>"String",0x16=>"TypedReference",0x18=>"IntPtr",0x19=>"UIntPtr",0x1c=>"Object",_=>unreachable!(),
                };
                let (type_def, canonical)=self.metadata.by_value_type_index("mscorlib","System",name)?;
                let pointer=self.table.get(canonical as usize).context("unregistered intrinsic type")?;
                let expected=data(&self.pe,self.arch,pointer,16)?;
                ensure!(self.arch.word(row)==u64::from(type_def) && expected[10..12]==row[10..12] && self.arch.word(expected)==u64::from(type_def),"intrinsic TypeInfo disagrees with its class definition");
                Ok(UsageIdentity::Class{type_def})
            }
            0x1d => Ok(UsageIdentity::VectorClass {
                element: ClosedTypes::new(self).argument(self.arch.word(row))?,
            }),
            0x15 => {
                let (type_def, arguments) =
                    ClosedTypes::new(self).generic_class(self.arch.word(row))?;
                Ok(UsageIdentity::GenericClass {
                    type_def,
                    arguments,
                })
            }
            _ => Ok(UsageIdentity::Class {
                type_def: self.class_definition(index)?,
            }),
        }
    }

    pub fn method_definition(&self, index: u32) -> Result<RuntimeMethod<'m>> {
        let m = self.metadata.runtime_method(index)?;
        for &ty in std::iter::once(&m.return_type).chain(m.parameters.iter()) {
            let va = self
                .table
                .get(ty as usize)
                .context("invalid method signature type index")?;
            data(&self.pe, self.arch, va, 2 * self.arch.width())?;
        }
        Ok(m)
    }

    /// A non-byref, unmodified class or value type. Both its registration
    /// entry and the defining row's canonical by-value entry must agree.
    pub fn class_definition(&self, index: u32) -> Result<u32> {
        let get = |index: u32| -> Result<(u32, u32)> {
            let va = self
                .table
                .get(index as usize)
                .context("IL2CPP class type index")?;
            let w = self.arch.width();
            let row = data(&self.pe, self.arch, va, 2 * w)?;
            let tag = u32::from_le_bytes(row[w..w + 4].try_into()?) >> 16;
            ensure!(
                matches!(tag, 0x11 | 0x12),
                "unsupported IL2CPP class descriptor {tag:#x} at type index {index}"
            );
            Ok((u32::try_from(self.arch.word(row))?, tag))
        };
        let (def, tag) = get(index)?;
        let byval = self.metadata.definition_byval(def)?;
        ensure!(
            get(byval)? == (def, tag),
            "IL2CPP class/by-value definition mismatch"
        );
        Ok(def)
    }
}

const HANDLE_BASE: u64 = 0x0000_1000_0000_0000;
const HANDLE_STRIDE: u64 = 16;
// Per running module. Bounds include slots aliasing the same cached method.
const MAX_SLOTS: usize = 1 << 20;

#[derive(Default)]
struct State {
    registration: Option<Arc<()>>,
    ilpp_metadata_helper: Option<u32>,
    slots: HashMap<u32, u64>,
    scalar_words: HashSet<u32>,
    handles: HashMap<UsageIdentity, u64>,
    identities: Vec<UsageIdentity>,
}

#[derive(Clone, Default)]
pub struct RuntimeMetadata(Arc<Mutex<State>>);

impl State {
    fn intern(&mut self, registration: &Arc<()>, identity: &UsageIdentity) -> Result<u64> {
        ensure!(
            self.registration
                .as_ref()
                .is_none_or(|old| Arc::ptr_eq(old, registration)),
            "metadata registration mismatch"
        );
        ensure!(
            self.handles.contains_key(identity) || self.identities.len() < MAX_SLOTS,
            "metadata identity budget exhausted"
        );
        let handle = if let Some(&known) = self.handles.get(identity) {
            known
        } else {
            let handle = HANDLE_BASE + HANDLE_STRIDE * self.identities.len() as u64;
            self.identities.push(identity.clone());
            self.handles.insert(identity.clone(), handle);
            handle
        };
        self.registration
            .get_or_insert_with(|| registration.clone());
        Ok(handle)
    }

    fn lookup(&self, handle: u64) -> Result<ResolvedUsage> {
        let offset = handle
            .checked_sub(HANDLE_BASE)
            .context("unknown guest metadata pointer")?;
        ensure!(
            offset % HANDLE_STRIDE == 0,
            "unaligned guest metadata pointer"
        );
        let identity = self
            .identities
            .get(usize::try_from(offset / HANDLE_STRIDE)?)
            .context("unknown guest metadata pointer")?
            .clone();
        Ok(ResolvedUsage { handle, identity })
    }
}

impl RuntimeMetadata {
    // Raw byte IL and typed runtime metadata use distinct representations.
    // Reject aliasing in either registration order until a raw pointer load
    // has typed guest-address semantics.
    pub(crate) fn bind_scalar_byte(&self, rva: u32) -> Result<()> {
        let mut state = self
            .0
            .lock()
            .map_err(|_| anyhow::anyhow!("IL2CPP metadata lock poisoned"))?;
        let word = rva & !7;
        ensure!(
            !state.slots.contains_key(&word),
            "scalar access aliases a resolved metadata slot"
        );
        ensure!(
            state.scalar_words.len() < 65536 || state.scalar_words.contains(&word),
            "scalar image budget"
        );
        state.scalar_words.insert(word);
        Ok(())
    }

    pub(crate) fn resolved_slot(&self, rva: u32) -> Option<u64> {
        self.0.lock().ok()?.slots.get(&rva).copied()
    }

    pub fn lookup(&self, handle: u64) -> Result<ResolvedUsage> {
        self.0
            .lock()
            .map_err(|_| anyhow::anyhow!("IL2CPP metadata lock poisoned"))?
            .lookup(handle)
    }

    /// Read from the installed PE only for an untouched slot. All writes land
    /// in the per-domain overlay. The lock covers decoding, interning and
    /// publication so two aliases or concurrent first reads share one identity.
    pub fn resolve(&self, types: &RegisteredTypes<'_, '_>, slot_rva: u32) -> Result<ResolvedUsage> {
        let identity = Self::describe(types, slot_rva)?;
        self.publish(&types.registration_id, slot_rva, &identity)
    }

    pub(crate) fn describe(
        types: &RegisteredTypes<'_, '_>,
        slot_rva: u32,
    ) -> Result<UsageIdentity> {
        ensure!(
            matches!(types.metadata.version(), 27 | 29) && types.arch == Architecture::Amd64,
            "unsupported runtime metadata initialization ABI"
        );
        ensure!(
            slot_rva.is_multiple_of(8)
                && types.pe.sections().iter().any(|s| is_data(s)
                    && s.characteristics & 0x8000_0000 != 0
                    && within_section(s, slot_rva, 8)),
            "metadata slot {slot_rva:#x} outside aligned writable PE data"
        );
        let word = u64::from_le_bytes(types.pe.rva_slice(slot_rva, 8)?.try_into()?);
        let (kind, index) = encoded_reference(word)?;
        ensure!(
            types.metadata.version() != 29 || matches!(kind, 1 | 2 | 3 | 6),
            "unsupported v29 runtime metadata usage {kind} at index {index}"
        );
        let identity = match kind {
            1 => types.class_identity(index)?,
            2 => {
                let va = types
                    .table
                    .get(index as usize)
                    .context("IL2CPP type handle index")?;
                data(&types.pe, types.arch, va, 16)?;
                // Two indices may refer to one Il2CppType*. Intern the actual
                // pointer identity without ever exposing the PE or a host VA.
                let canonical = (0..=index)
                    .find(|&i| types.table.get(i as usize) == Some(va))
                    .context("unregistered IL2CPP type handle")?;
                UsageIdentity::Type {
                    type_index: canonical,
                }
            }
            3 => {
                types.method_definition(index)?;
                UsageIdentity::Method {
                    method_def: index,
                    class_arguments: vec![],
                    method_arguments: vec![],
                }
            }
            5 => {
                types.metadata.string_literal(index)?;
                UsageIdentity::StringLiteral { index }
            }
            6 => method_spec(types, index)?,
            _ => bail!("unsupported IL2CPP runtime metadata usage {kind} at index {index}"),
        };
        Ok(identity)
    }

    pub(crate) fn publish(
        &self,
        registration: &Arc<()>,
        slot_rva: u32,
        identity: &UsageIdentity,
    ) -> Result<ResolvedUsage> {
        let mut state = self
            .0
            .lock()
            .map_err(|_| anyhow::anyhow!("IL2CPP metadata lock poisoned"))?;
        if let Some(id) = &state.registration {
            ensure!(
                Arc::ptr_eq(id, registration),
                "metadata cache belongs to a different registration"
            );
        }
        ensure!(
            !state.scalar_words.contains(&slot_rva),
            "metadata publication aliases a raw scalar word"
        );
        if let Some(&handle) = state.slots.get(&slot_rva) {
            return state.lookup(handle);
        }
        ensure!(state.slots.len() < MAX_SLOTS, "IL2CPP metadata slot limit");
        let handle = state.intern(registration, identity)?;
        state.slots.insert(slot_rva, handle);
        Ok(ResolvedUsage {
            handle,
            identity: identity.clone(),
        })
    }

    pub(crate) fn intern_type(&self, registration:&Arc<()>, type_index:u32)->Result<u64>{
        self.0.lock().map_err(|_|anyhow::anyhow!("metadata lock poisoned"))?.intern(registration,&UsageIdentity::Type{type_index})
    }

    /// An inflated method reached through a class RGCTX need not have a global
    /// writable PE usage slot. It shares the same per-domain identity space.
    pub(crate) fn intern_context_method(
        &self,
        registration: &Arc<()>,
        identity: &UsageIdentity,
    ) -> Result<u64> {
        ensure!(
            matches!(identity, UsageIdentity::Method { .. }),
            "expected RGCTX method"
        );
        self.0
            .lock()
            .map_err(|_| anyhow::anyhow!("metadata lock poisoned"))?
            .intern(registration, identity)
    }

    /// Identify the native v27 disabled ILPP path once per loaded registration.
    pub(crate) fn ilpp_metadata_helper(&self, types: &RegisteredTypes<'_, '_>) -> Result<u32> {
        let mut state = self
            .0
            .lock()
            .map_err(|_| anyhow::anyhow!("IL2CPP metadata lock poisoned"))?;
        if let Some(id) = &state.registration {
            ensure!(
                Arc::ptr_eq(id, &types.registration_id),
                "metadata cache belongs to a different registration"
            );
        }
        if let Some(rva) = state.ilpp_metadata_helper {
            return Ok(rva);
        }
        let rva = disabled_ilpp_profile(types)?;
        state
            .registration
            .get_or_insert_with(|| types.registration_id.clone());
        state.ilpp_metadata_helper = Some(rva);
        Ok(rva)
    }

    /// Resolve the three RuntimeHandles passed to BurstCompiler.CompileILPPMethod
    /// in the disabled compiler profile. The caller validates compiler options
    /// and owns OnCompileILPPMethod and the generated class's static fields.
    /// Room Girl's Compile at RVA 0x282e4f0 saves the delegate in R14. The
    /// disabled branch at 0x282e953 returns IntPtr.Zero for a non-null ILPP
    /// delegate; only ordinary CompileFunctionPointer takes the Marshal path.
    pub(crate) fn ilpp_fallback(
        &self,
        types: &RegisteredTypes<'_, '_>,
        burst_method_slot: u32,
        managed_method_slot: u32,
        delegate_type_slot: u32,
    ) -> Result<u64> {
        self.ilpp_metadata_helper(types)?;
        let method = |slot| -> Result<RuntimeMethod<'_>> {
            let UsageIdentity::Method {
                method_def,
                class_arguments,
                method_arguments,
            } = self.resolve(types, slot)?.identity
            else {
                bail!("expected ILPP method handle")
            };
            let definition = types.method_definition(method_def)?;
            ensure!(
                class_arguments.is_empty()
                    && method_arguments.is_empty()
                    && definition.class_arity == 0
                    && definition.method_arity == 0
                    && definition.flags & 0x410 == 0x10,
                "expected static non-generic concrete ILPP target"
            );
            Ok(definition)
        };
        let burst = method(burst_method_slot)?;
        let managed = method(managed_method_slot)?;
        let UsageIdentity::Type { type_index } = self.resolve(types, delegate_type_slot)?.identity
        else {
            bail!("expected ILPP delegate type handle")
        };
        let def = types.class_definition(type_index)?;
        let meta = &types.metadata;
        let parent = types.class_definition(meta.parent_type(def)?)?;
        ensure!(
            parent == meta.named_type("mscorlib.dll", "System", "MulticastDelegate")?,
            "ILPP type is not a concrete multicast delegate"
        );
        let attribute = meta
            .by_value_type_index("Unity.Burst.dll", "Unity.Burst", "BurstCompileAttribute")?
            .1;
        ensure!(
            meta.attributes_v27(burst.image, burst.token)?
                .contains(&attribute),
            "ILPP target is missing BurstCompileAttribute"
        );
        let mut invoke = None;
        for index in meta.owner_methods(def)? {
            let candidate = types.method_definition(index.try_into()?)?;
            if candidate.name == "Invoke" {
                ensure!(
                    invoke.replace(candidate).is_none(),
                    "ambiguous ILPP delegate Invoke"
                );
            }
        }
        let invoke = invoke.context("ILPP delegate has no Invoke")?;
        ensure!(
            invoke.flags & 16 == 0 && invoke.class_arity == 0 && invoke.method_arity == 0,
            "expected an instance Invoke on a closed ILPP delegate"
        );
        ensure!(
            burst.return_type == invoke.return_type
                && managed.return_type == invoke.return_type
                && burst.parameters == invoke.parameters
                && managed.parameters == invoke.parameters,
            "ILPP method and delegate signatures do not match"
        );
        Ok(0)
    }
}

/// Unity 2021.3 AMD64 emits a direct metadata resolver instead of two thunks.
/// Check the atomic fast path, packed usage decoder, Class / Type switch
/// destinations and conditional publication before admitting this ABI.
pub(crate) fn is_v29_initialize(types: &RegisteredTypes, va: u64) -> bool {
    let check = || -> Option<()> {
        let rva = u32::try_from(va.checked_sub(types.pe.image_base())?).ok()?;
        let body = crate::burst_delegate::executable(&types.pe, rva, 0x13d).ok()?;
        if !body.starts_with(&[
            0x40, 0x57, 0x48, 0x83, 0xec, 0x20, 0x45, 0x33, 0xc0, 0x48, 0x8b, 0xf9, 0x41, 0x8b,
            0xc8, 0xf0, 0x48, 0x0f, 0xc1, 0x0f,
        ]) || body[0x2c..0x40]
            != [
                0x8b, 0xc1, 0xc1, 0xe8, 0x1d, 0x8b, 0xd9, 0xd1, 0xeb, 0x81, 0xe3, 0xff, 0xff, 0xff,
                0x0f, 0xff, 0xc8, 0x83, 0xf8, 0x06,
            ]
            || body[0x4f..0x53] != [0x41, 0x8b, 0x94, 0x81]
            || body[0x6f..0x77] != [0x48, 0x8b, 0x48, 0x38, 0x4c, 0x8b, 0x04, 0xd9]
            || body[0x127..0x12f] != [0x4d, 0x85, 0xc0, 0x74, 3, 0x4c, 0x89, 0x07]
        {
            return None;
        }
        let table = u32::from_le_bytes(body[0x53..0x57].try_into().ok()?);
        let entries = types.pe.rva_slice(table, 24).ok()?;
        (u32::from_le_bytes(entries[..4].try_into().ok()?) == rva.checked_add(0x5c)?
            && u32::from_le_bytes(entries[4..8].try_into().ok()?) == rva.checked_add(0x68)?
            && u32::from_le_bytes(entries[8..12].try_into().ok()?) == rva.checked_add(0x7c)?
            && entries[20..24] == entries[8..12])
            .then_some(())
    };
    types.metadata.version() == 29 && check().is_some()
}

/// V27 AMD64 metadata resolver reached from generated code in any assembly.
/// Validate both relative thunks, the atomic read, the untagged fast return
/// and the encoded usage tag/index extraction before using the Rust resolver.
pub(crate) fn is_initialize_thunk(pe: &crysirror_resource::pe::PeData, va: u64) -> bool {
    let check = || -> Option<()> {
        let code = |rva, len| {
            pe.sections()
                .iter()
                .find(|s| s.characteristics & 0x2000_0000 != 0 && within_section(s, rva, len))?;

            pe.rva_slice(rva, len).ok()
        };
        let jump = |rva: u32, prefix: &[u8]| {
            let bytes = code(rva, prefix.len() + 4)?;
            let rel = i32::from_le_bytes(bytes.strip_prefix(prefix)?.try_into().ok()?);
            u32::try_from(i64::from(rva) + bytes.len() as i64 + i64::from(rel)).ok()
        };
        let entry = u32::try_from(va.checked_sub(pe.image_base())?).ok()?;
        let shim = jump(entry, &[0xe9])?;
        let resolver = jump(shim, &[0xb2, 1, 0xe9])?;
        let prefix = [
            0x40, 0x57, 0x48, 0x83, 0xec, 0x20, 0x45, 0x33, 0xc9, 0x44, 0x0f, 0xb6, 0xda, 0x45,
            0x8b, 0xd1, 0x48, 0x8b, 0xf9, 0xf0, 0x4c, 0x0f, 0xc1, 0x11, 0x45, 0x0f, 0xb6, 0xc2,
            0x41, 0xf6, 0xd0, 0x41, 0xf6, 0xc0, 1, 0x74, 9, 0x49, 0x8b, 0xc2, 0x48, 0x83, 0xc4,
            0x20, 0x5f, 0xc3, 0x45, 0x8b, 0xc2, 0x41, 0x8b, 0xc2, 0x41, 0xd1, 0xe8, 0x41, 0x81,
            0xe0, 0xff, 0xff, 0xff, 0x0f, 0xc1, 0xe8, 0x1d, 0xff, 0xc8, 0x83, 0xf8, 5,
        ];
        let publish_if_nonnull = [0x4d, 0x85, 0xc9, 0x74, 3, 0x4c, 0x89, 0x0f];
        (code(resolver, prefix.len())? == prefix
            && code(resolver.checked_add(0x146)?, publish_if_nonnull.len())? == publish_if_nonnull)
            .then_some(())
    };
    check().is_some()
}

/// The fifth jump table entry reads an 8-byte (length, offset) record and
/// atomically caches the string returned by the exported String::NewLen body.
pub(crate) fn literal_resolver(types: &RegisteredTypes, va: u64) -> Result<()> {
    use crate::burst_delegate::{executable, helper_target};
    let pe = &types.pe;
    let entry = u32::try_from(
        va.checked_sub(pe.image_base())
            .context("foreign metadata initializer")?,
    )?;
    let shim = helper_target(pe, entry, &[0xe9])?;
    let resolver = helper_target(pe, shim, &[0xb2, 1, 0xe9])?;
    let jump = executable(pe, resolver + 0x5f, 7)?;
    ensure!(jump[..3] == [0x8b, 0x94, 0x81], "unknown metadata switch");
    let table = u32::from_le_bytes(jump[3..].try_into()?);
    let case = u32::from_le_bytes(
        pe.rva_slice(
            table
                .checked_add(16)
                .context("invalid metadata jump table")?,
            4,
        )?
        .try_into()?,
    );
    ensure!(
        executable(pe, case + 7, 17)?
            == [
                0x4a, 0x8d, 0x1c, 0xc5, 0, 0, 0, 0, 0x4c, 0x8b, 0x0c, 3, 0x4d, 0x85, 0xc9, 0x75,
                0x5b
            ]
            && executable(pe, case + 0x26, 0x1a)?
                == [
                    0x48, 0x63, 0x50, 8, 0x48, 0x63, 0x40, 0x10, 0x48, 3, 0xd3, 0x49, 3, 0xc0,
                    0x4a, 0x63, 0x4c, 2, 4, 0x42, 0x8b, 0x14, 2, 0x48, 3, 0xc8
                ]
            && helper_target(pe, case + 0x40, &[0xe8])?
                == helper_target(pe, pe.export_rva("il2cpp_string_new_len")?, &[0xe9])?
            && executable(pe, case + 0x51, 6)? == [0xf0, 0x48, 0x0f, 0xb1, 0x34, 0x0b],
        "unknown literal cache ABI"
    );
    Ok(())
}
// In this ABI the direct-call path is materially different from the normal
// CompileFunctionPointer path. Check the registered methods and relocatable
// branches before accepting its null return on another v27 installation.
fn disabled_ilpp_profile(types: &RegisteredTypes<'_, '_>) -> Result<u32> {
    use crate::code::{method_body, module_table};
    ensure!(
        types.arch == Architecture::Amd64 && types.metadata.version() == 27,
        "unsupported ILPP metadata ABI"
    );
    let pe = &types.pe;
    let executable = |rva: u32, len: usize| {
        ensure!(
            pe.sections()
                .iter()
                .any(|s| s.characteristics & 0x2000_0000 != 0 && within_section(s, rva, len)),
            "ILPP code outside executable image"
        );
        pe.rva_slice(rva, len)
    };
    let require = |base: u32, offset: u32, expected: &[u8]| -> Result<()> {
        let rva = base.checked_add(offset).context("ILPP code RVA overflow")?;
        ensure!(
            executable(rva, expected.len())? == expected,
            "unsupported ILPP instruction at RVA {rva:#x}"
        );
        Ok(())
    };
    let target = |base: u32, offset: u32, opcode: &[u8]| -> Result<u32> {
        require(base, offset, opcode)?;
        let pc = base
            .checked_add(offset)
            .and_then(|i| i.checked_add(opcode.len() as u32))
            .context("ILPP branch RVA overflow")?;
        let displacement = i32::from_le_bytes(executable(pc, 4)?.try_into()?);
        Ok(u32::try_from(i64::from(pc) + 4 + i64::from(displacement))?)
    };
    let md = &types.metadata;
    let burst_image = "Unity.Burst.dll";
    let burst = module_table(pe, types.arch, burst_image)?;
    let method_rva = |name, arity| -> Result<u32> {
        let token = md.static_method_token_with_arity(
            burst_image,
            "Unity.Burst",
            "BurstCompiler",
            name,
            arity,
        )?;
        Ok(method_body(pe, burst, burst_image, token)?.0)
    };
    let ilpp = method_rva("CompileILPPMethod", 3)?;
    let compile = method_rva("Compile", 4)?;
    let core_image = "mscorlib.dll";
    let core = module_table(pe, types.arch, core_image)?;
    let core_rva = |ns, class, name, parameters: &[u32]| -> Result<u32> {
        let owner = md.named_type(core_image, ns, class)?;
        let mut result = None;
        for n in md.owner_methods(owner)? {
            let m = types.method_definition(n.try_into()?)?;
            if m.name == name && m.flags & 0x10 != 0 && m.parameters == parameters {
                ensure!(
                    result
                        .replace(method_body(pe, core, core_image, m.token)?.0)
                        .is_none(),
                    "ambiguous core ILPP helper"
                );
            }
        }
        result.context("missing registered core ILPP helper")
    };
    let byval = |ns, class| {
        md.by_value_type_index(core_image, ns, class)
            .map(|(_, i)| i)
    };
    let get_method = core_rva(
        "System.Reflection",
        "MethodBase",
        "GetMethodFromHandle",
        &[byval("System", "RuntimeMethodHandle")?],
    )?;
    let get_type = core_rva(
        "System",
        "Type",
        "GetTypeFromHandle",
        &[byval("System", "RuntimeTypeHandle")?],
    )?;
    let create = core_rva(
        "System",
        "Delegate",
        "CreateDelegate",
        &[
            byval("System", "Type")?,
            byval("System.Reflection", "MethodInfo")?,
        ],
    )?;

    let metadata_helper = target(ilpp, 0x28, &[0xe8])?;
    let shim = target(metadata_helper, 0, &[0xe9])?;
    let resolver = target(shim, 0, &[0xb2, 1, 0xe9])?;
    require(
        resolver,
        0x13,
        &[
            0xf0, 0x4c, 0x0f, 0xc1, 0x11, 0x45, 0x0f, 0xb6, 0xc2, 0x41, 0xf6, 0xd0, 0x41, 0xf6,
            0xc0, 1,
        ],
    )?;
    // ILPP rejects a missing Burst method, managed method or delegate type.
    let equality = target(ilpp, 0x6c, &[0xe8])?;
    require(equality, 0, &[0x48, 0x3b, 0xca, 0x0f, 0x94, 0xc0, 0xc3])?;
    for call in [0x6c, 0x81, 0x96] {
        ensure!(
            target(ilpp, call, &[0xe8])? == equality,
            "invalid ILPP null check"
        );
        require(ilpp, call + 5, &[0x84, 0xc0, 0x0f, 0x85])?;
    }
    // The optional OnCompileILPPMethod is invoked before reflection.
    require(
        ilpp,
        0xd2,
        &[
            0x48, 0x8b, 0x48, 0x10, 0x48, 0x85, 0xc9, 0x74, 7, 0x33, 0xd2, 0xe8,
        ],
    )?;
    ensure!(
        target(ilpp, 0xec, &[0xe8])? == get_method
            && target(ilpp, 0x138, &[0xe8])? == get_method
            && target(ilpp, 0x1a5, &[0xe8])? == get_type
            && target(ilpp, 0x1b3, &[0xe8])? == create,
        "unrecognized reflection and delegate construction in CompileILPPMethod"
    );
    require(ilpp, 0x1bf, &[0x48, 0x8b, 0xf0])?; // RSI = created fallback delegate
    require(
        ilpp,
        0x201,
        &[
            0x4c, 0x8b, 0xce, 0x48, 0x89, 0x5c, 0x24, 0x20, 0x41, 0xb0, 1, 0x48, 0x8b, 0xd5, 0x48,
            0x8b, 0xcf,
        ],
    )?;
    ensure!(
        target(ilpp, 0x212, &[0xe8])? == compile,
        "ILPP does not call the registered Compile overload"
    );
    let cast = target(ilpp, 0x230, &[0xe9])?;
    require(cast, 0, &[0x48, 0x8b, 0xc1, 0xc3])?; // IntPtr cast preserves the returned word.
    // R14 = fourth argument (the checked non-null fallback delegate).
    require(compile, 0x12, &[0x4d, 0x8b, 0xf1])?;
    require(
        compile,
        0x3ed,
        &[
            0x48, 0x8b, 0x80, 0xb8, 0, 0, 0, 0x48, 0x8b, 0x48, 8, 0x48, 0x85, 0xc9, 0x0f, 0x84,
        ],
    )?;
    require(compile, 0x401, &[0x80, 0x79, 0x10, 0, 0x74, 0x5c])?; // option=false -> +0x463
    require(compile, 0x463, &[0x4d, 0x85, 0xf6, 0x75, 0x43])?; // valid ILPP delegate -> +0x4ab
    require(
        compile,
        0x4ab,
        &[
            0x33, 0xc0, 0x48, 0x83, 0xc4, 0x28, 0x41, 0x5f, 0x41, 0x5e, 0x5f, 0x5b, 0xc3,
        ],
    )?;
    Ok(metadata_helper)
}

fn encoded_reference(word: u64) -> Result<(u32, u32)> {
    let word =
        u32::try_from(word).context("initial metadata slot is not a 32-bit encoded reference")?;
    ensure!(
        word & 1 != 0,
        "initial metadata slot is not encoded: {word:#x}"
    );
    Ok((word >> 29, (word >> 1) & 0x0fff_ffff))
}

fn method_spec(types: &RegisteredTypes<'_, '_>, index: u32) -> Result<UsageIdentity> {
    let (count, addr) = types.registration_pair(4)?;
    ensure!(
        u64::from(index) < count,
        "method spec index {index} exceeds registration"
    );
    let len = usize::try_from(count)?
        .checked_mul(12)
        .context("method spec table size overflow")?;
    let rows = data(&types.pe, types.arch, addr, len)?;
    let base = index as usize * 12;
    let word =
        |col: usize| u32::from_le_bytes(rows[base + col..base + col + 4].try_into().unwrap());
    let method_def = word(0);
    let method = types.method_definition(method_def)?;
    let class_arguments = arguments(types, word(4), method.class_arity)?;
    let method_arguments = arguments(types, word(8), method.method_arity)?;
    ensure!(
        !class_arguments.is_empty() || !method_arguments.is_empty(),
        "uninstantiated IL2CPP method spec {index}"
    );
    Ok(UsageIdentity::Method {
        method_def,
        class_arguments,
        method_arguments,
    })
}

fn arguments(types: &RegisteredTypes<'_, '_>, inst: u32, arity: usize) -> Result<Vec<u32>> {
    if inst == u32::MAX {
        ensure!(
            arity == 0,
            "missing IL2CPP generic instantiation for {arity} arguments"
        );
        return Ok(Vec::new());
    }
    let (count, addr) = types.registration_pair(1)?;
    let view = table(&types.pe, types.arch, count, addr)?;
    let inst_va = view
        .get(inst as usize)
        .context("generic instantiation index exceeds registration")?;
    ClosedTypes::new(types).instantiation(inst_va, arity)
}

// Il2CppGenericClass in this v27 ABI contains the open Il2CppType*, a class
// and method instantiation pointer, and an initially null cached class.
// Registration provides the authoritative arrays for both generic structures.
// Inspect closed argument graphs before publishing a class or MethodInfo;
// an open VAR/MVAR would require the enclosing method's generic context.
struct ClosedTypes<'r, 'm, 'p> {
    types: &'r RegisteredTypes<'m, 'p>,
    visiting: Vec<u64>,
    remaining: usize,
}

impl<'r, 'm, 'p> ClosedTypes<'r, 'm, 'p> {
    fn new(types: &'r RegisteredTypes<'m, 'p>) -> Self {
        Self {
            types,
            visiting: Vec::new(),
            remaining: 8192,
        }
    }

    fn generic_class(&mut self, addr: u64) -> Result<(u32, Vec<u32>)> {
        let types = self.types;
        types.registered_index(0, addr)?;
        let class = data(&types.pe, types.arch, addr, 32)?;
        let word = |offset: usize| types.arch.word(&class[offset..]);
        ensure!(
            word(16) == 0 && word(24) == 0,
            "unexpected method context or preinitialized generic class"
        );
        let open_va = word(0);
        let open = types.registered_index(3, open_va)?;
        let def = types.class_definition(open)?;
        ensure!(
            types
                .table
                .get(types.metadata.definition_byval(def)? as usize)
                == Some(open_va),
            "generic class points to a noncanonical open type"
        );
        let arity = types.metadata.type_generic_arity(def)?;
        types.registered_index(1, word(8))?;
        let args = self.instantiation(word(8), arity)?;
        Ok((def, args))
    }

    fn instantiation(&mut self, va: u64, arity: usize) -> Result<Vec<u32>> {
        let types = self.types;
        let inst = data(&types.pe, types.arch, va, 16)?;
        let argc = u32::from_le_bytes(inst[..4].try_into()?) as usize;
        ensure!(
            argc == arity && (1..=1024).contains(&argc),
            "invalid IL2CPP generic instantiation arity {argc}, expected {arity}"
        );
        let argv = table(
            &types.pe,
            types.arch,
            argc as u64,
            types.arch.word(&inst[8..]),
        )?;
        (0..argc)
            .map(|i| self.argument(argv.get(i).context("missing IL2CPP generic argument")?))
            .collect()
    }

    fn argument(&mut self, va: u64) -> Result<u32> {
        ensure!(
            self.remaining > 0 && self.visiting.len() < 32,
            "IL2CPP generic argument graph limit"
        );
        ensure!(
            !self.visiting.contains(&va),
            "cyclic IL2CPP generic argument"
        );
        self.remaining -= 1;
        self.visiting.push(va);
        let result = self.argument_inner(va);
        self.visiting.pop();
        result
    }

    fn argument_inner(&mut self, va: u64) -> Result<u32> {
        let types = self.types;
        let index = types.registered_index(3, va)?;
        let row = data(&types.pe, types.arch, va, 16)?;
        let bits = u32::from_le_bytes(row[8..12].try_into()?);
        ensure!(
            bits & 0xff00_ffff == 0,
            "modified IL2CPP generic argument at index {index}"
        );
        let payload = types.arch.word(row);
        match bits >> 16 {
            0x02..=0x0e | 0x11 | 0x12 | 0x18 | 0x19 | 0x1c => {
                let def = u32::try_from(payload)?;
                let byval = types.metadata.definition_byval(def)?;
                ensure!(
                    types.table.get(byval as usize) == Some(va),
                    "generic argument is not its canonical by-value type"
                );
                ensure!(
                    types.metadata.type_generic_arity(def)? == 0,
                    "open uninstantiated generic argument"
                );
                Ok(byval)
            }
            0x15 => {
                self.generic_class(payload)?;
                Ok(index)
            }
            0x1d => {
                self.argument(payload)?;
                Ok(index)
            }
            0x14 => {
                let array = data(&types.pe, types.arch, payload, 32)?;
                // Concrete multidimensional types in the installation use a rank
                // and element type. Explicit lower bounds and sizes are distinct
                // shapes; reject those until the runtime represents them.
                ensure!(
                    (1..=32).contains(&array[8])
                        && array[9..11] == [0, 0]
                        && types.arch.word(&array[16..]) == 0
                        && types.arch.word(&array[24..]) == 0,
                    "unsupported IL2CPP array shape in generic argument"
                );
                self.argument(types.arch.word(array))?;
                Ok(index)
            }
            tag => bail!("unsupported or open generic argument tag {tag:#x}, index {index}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Metadata;
    use std::{fs, path::PathBuf};

    #[test]
    fn encoded_references_skip_tag_marker_and_reject_native_pointers() {
        assert_eq!(encoded_reference(0xc003a505).unwrap(), (6, 119426));
        assert_eq!(encoded_reference(0x20000001).unwrap(), (1, 0));
        assert_eq!(encoded_reference(0x7fffffff).unwrap(), (3, 0x0fffffff));
        for raw in [0, 8, 0x1_2000_0001] {
            assert!(encoded_reference(raw).is_err());
        }
    }

    fn original() -> Result<(Vec<u8>, Vec<u8>)> {
        let root = PathBuf::from(std::env::var_os("ROOM_GIRL_ROOT").context("ROOM_GIRL_ROOT")?);
        Ok((
            fs::read(root.join("GameAssembly.dll"))?,
            fs::read(root.join("RoomGirl_Data/il2cpp_data/Metadata/global-metadata.dat"))?,
        ))
    }
    #[test]
    #[ignore = "requires ROOM_GIRL_ROOT"]
    fn vector_class_in_setup_keeps_registered_element_identity() -> Result<()> {
        let (image, bytes) = original()?;
        let metadata = Metadata::parse(&bytes)?;
        let types = RegisteredTypes::parse(&metadata, &image)?;
        let (_, element) =
            metadata.by_value_type_index("MessagePack.dll", "MessagePack", "IFormatterResolver")?;
        let cache = RuntimeMetadata::default();
        let vector = cache.resolve(&types, 0x34deaa8)?;
        assert_eq!(vector.identity, UsageIdentity::VectorClass { element });
        assert_eq!(vector, cache.resolve(&types, 0x34deaa8)?);
        Ok(())
    }

    #[test]
    #[ignore = "requires ROOM_GIRL_ROOT"]
    fn xxhash_initialize_resolves_all_ten_original_usage_slots() -> Result<()> {
        let (image, bytes) = original()?;
        let md = Metadata::parse(&bytes)?;
        let types = RegisteredTypes::parse(&md, &image)?;
        let cache = RuntimeMetadata::default();
        let method =
            |method_def, class_arguments: &[u32], method_arguments: &[u32]| UsageIdentity::Method {
                method_def,
                class_arguments: class_arguments.to_vec(),
                method_arguments: method_arguments.to_vec(),
            };
        let cases = [
            (0x34e26a0, method(61326, &[], &[45089])),
            (0x34e2770, method(61326, &[], &[45091])),
            (0x347b900, UsageIdentity::Class { type_def: 9836 }),
            (0x34d6968, method(61365, &[45089], &[])),
            (0x34d6a38, method(61365, &[45091], &[])),
            (0x3499308, UsageIdentity::Class { type_def: 10323 }),
            (0x34993d8, UsageIdentity::Class { type_def: 10322 }),
            (0x3505648, method(63783, &[], &[])),
            (0x35057f8, method(63782, &[], &[])),
            (0x34aec98, UsageIdentity::Class { type_def: 10328 }),
        ];
        let mut seen = std::collections::HashSet::new();
        for (slot, expected) in cases {
            let usage = cache.resolve(&types, slot)?;
            assert_eq!(usage.identity, expected);
            assert_eq!(cache.lookup(usage.handle)?, usage);
            assert_eq!(cache.resolve(&types, slot)?, usage);
            assert!(seen.insert(usage.handle));
            assert_eq!(usage.handle & 1, 0);
        }
        let sig = types.method_definition(61326)?;
        assert_eq!(
            (sig.image, sig.class, sig.name, sig.token),
            (
                "Unity.Burst.dll",
                "BurstCompiler",
                "CompileFunctionPointer",
                0x0600000d
            )
        );
        let other = RegisteredTypes::parse(&md, &image)?;
        assert!(cache.resolve(&other, 0x34e26a0).is_err());
        assert_eq!(
            (
                types.field_offset(10328, 0)?,
                types.field_offset(10328, 1)?,
                types.field_offset(10328, 2)?
            ),
            (0, 8, 16)
        );
        assert!(types.field_offset(10328, 3).is_err());
        Ok(())
    }

    #[test]
    #[ignore = "requires ROOM_GIRL_ROOT; mutations are in memory only"]
    fn concurrent_aliases_intern_once_and_invalid_slots_do_not_publish() -> Result<()> {
        let (mut image, bytes) = original()?;
        let md = Metadata::parse(&bytes)?;
        let source = 0x34e26a0;
        let alias = 0x34e2770;
        let bad_spec = 0x34d6968;
        let bad_kind = 0x34d6a38;
        {
            let pe = crysirror_resource::pe::PeData::parse_with_file_limit(
                &image,
                crate::code::PLAYER_IMAGE_LIMIT,
            )?;
            let offset = |rva: u32| -> usize {
                let s = pe
                    .sections()
                    .iter()
                    .find(|s| within_section(s, rva, 8))
                    .unwrap();
                (s.file_offset + rva - s.rva) as usize
            };
            let raw = pe.rva_slice(source, 8)?.to_vec();
            let (alias, bad_spec, bad_kind) = (offset(alias), offset(bad_spec), offset(bad_kind));
            image[alias..alias + 8].copy_from_slice(&raw);
            image[bad_spec..bad_spec + 8].copy_from_slice(&0xdfff_ffffu64.to_le_bytes());
            image[bad_kind..bad_kind + 8].copy_from_slice(&0x8000_0001u64.to_le_bytes());
        }
        let types = RegisteredTypes::parse(&md, &image)?;
        let cache = RuntimeMetadata::default();
        for bad in [bad_spec, bad_kind, source + 1, 0x2792a50] {
            assert!(cache.resolve(&types, bad).is_err());
            assert!(cache.0.lock().unwrap().slots.is_empty());
        }
        let start = std::sync::Barrier::new(4);
        std::thread::scope(|scope| -> Result<()> {
            let threads: Vec<_> = [source, alias, source, alias]
                .into_iter()
                .map(|slot| {
                    let (cache, types, start) = (&cache, &types, &start);
                    scope.spawn(move || {
                        start.wait();
                        cache.resolve(types, slot)
                    })
                })
                .collect();
            for t in threads {
                assert_eq!(t.join().unwrap()?.handle, HANDLE_BASE);
            }
            Ok(())
        })?;
        assert_eq!(cache.0.lock().unwrap().slots.len(), 2);
        assert_eq!(cache.0.lock().unwrap().identities.len(), 1);
        Ok(())
    }

    #[test]
    #[ignore = "requires ROOM_GIRL_ROOT"]
    fn five_ilpp_initializers_bind_concrete_delegates_and_return_null_when_burst_is_disabled()
    -> Result<()> {
        let (image, bytes) = original()?;
        let md = Metadata::parse(&bytes)?;
        let types = RegisteredTypes::parse(&md, &image)?;
        let cache = RuntimeMetadata::default();
        assert_eq!(cache.ilpp_metadata_helper(&types)?, 0x384930);
        let registrations = [
            (0x348d458, 0x348d528, 0x34b6c28, 0x34998b8),
            (0x348d2b8, 0x348d388, 0x34b6a88, 0x34997e8),
            (0x34869d0, 0x3486aa8, 0x34a8cb8, 0x347cdd8),
            (0x35057f8, 0x35058d0, 0x34b6410, 0x3499578),
            (0x3505648, 0x3505720, 0x34b6270, 0x34994a8),
        ];
        for (burst, managed, delegate, owner) in registrations {
            let UsageIdentity::Class { type_def } = cache.resolve(&types, owner)?.identity else {
                panic!("missing ILPP class")
            };
            assert!(md.has_type_initializer(type_def)?);
            assert_eq!(cache.ilpp_fallback(&types, burst, managed, delegate)?, 0);
            assert!(
                cache
                    .ilpp_fallback(&types, managed, burst, delegate)
                    .is_err()
            );
            assert!(cache.ilpp_fallback(&types, burst, managed, owner).is_err());
        }
        // The 128-bit Hash delegate has a different output parameter.
        assert!(
            cache
                .ilpp_fallback(&types, 0x35057f8, 0x35058d0, 0x34b6270)
                .is_err()
        );
        Ok(())
    }

    #[test]
    #[ignore = "requires ROOM_GIRL_ROOT; mutations are in memory only"]
    fn a_changed_disabled_compile_branch_is_rejected() -> Result<()> {
        let (mut image, bytes) = original()?;
        let md = Metadata::parse(&bytes)?;
        let pe = crysirror_resource::pe::PeData::parse_with_file_limit(
            &image,
            crate::code::PLAYER_IMAGE_LIMIT,
        )?;
        let rva = 0x282e8f5;
        let section = pe
            .sections()
            .iter()
            .find(|s| within_section(s, rva, 1))
            .unwrap();
        let i = (section.file_offset + rva - section.rva) as usize;
        assert_eq!(image[i], 0x74);
        image[i] = 0x75;
        let types = RegisteredTypes::parse(&md, &image)?;
        let cache = RuntimeMetadata::default();
        let error = cache
            .ilpp_fallback(&types, 0x348d458, 0x348d528, 0x34b6c28)
            .unwrap_err();
        assert!(
            error.to_string().contains("unsupported ILPP instruction"),
            "{error:#}"
        );
        assert!(cache.0.lock().unwrap().slots.is_empty());
        Ok(())
    }

    #[test]
    #[ignore = "requires ROOM_GIRL_ROOT"]
    fn original_subsystem_lists_retain_their_closed_class_and_ordered_arguments() -> Result<()> {
        let (image, bytes) = original()?;
        let metadata = Metadata::parse(&bytes)?;
        let types = RegisteredTypes::parse(&metadata, &image)?;
        let cache = RuntimeMetadata::default();
        let list = metadata.named_type("mscorlib.dll", "System.Collections.Generic", "List`1")?;
        let mut handles = HashSet::new();
        for (slot, field, argument) in [
            (0x34a9ec8, 16358, 36955), // XRDisplaySubsystem
            (0x34a0250, 15911, 30177), // IntegratedSubsystem
            (0x34a6b00, 16197, 34871), // SubsystemWithProvider
            (0x34a6890, 16191, 34865), // deprecated Subsystem
        ] {
            let expected = UsageIdentity::GenericClass {
                type_def: list,
                arguments: vec![argument],
            };
            let usage = cache.resolve(&types, slot)?;
            assert_eq!(usage.identity, expected);
            assert_eq!(types.class_identity(field)?, expected);
            assert!(handles.insert(usage.handle));
        }
        // List<List<Int32>> and List<List<IChara[]>> exercise recursively
        // validated constructed arguments, including scalar and array leaves.
        for (outer, inner, element) in [(15458, 15900, 30081), (15454, 15555, 23270)] {
            assert_eq!(
                types.class_identity(outer)?,
                UsageIdentity::GenericClass {
                    type_def: list,
                    arguments: vec![inner]
                }
            );
            assert_eq!(
                types.class_identity(inner)?,
                UsageIdentity::GenericClass {
                    type_def: list,
                    arguments: vec![element]
                }
            );
        }
        Ok(())
    }

    #[test]
    #[ignore = "requires ROOM_GIRL_ROOT; mutations are in memory only"]
    fn closed_class_slots_intern_aliases_and_reject_broken_generic_graphs() -> Result<()> {
        let (mut image, bytes) = original()?;
        let md = Metadata::parse(&bytes)?;
        let source = 0x34a9ec8;
        let alias = 0x34998b8;
        let (alias_pos, descriptor_pos, class_pos, inst_pos, arg_pos, class_type, xr_type) = {
            let types = RegisteredTypes::parse(&md, &image)?;
            let pe = &types.pe;
            let file = |va: u64| -> usize {
                let rva = (va - pe.image_base()) as u32;
                let s = pe
                    .sections()
                    .iter()
                    .find(|s| within_section(s, rva, 8))
                    .unwrap();
                (s.file_offset + rva - s.rva) as usize
            };
            let class_type = types.table.get(16357).unwrap();
            let descriptor = file(class_type);
            let class = file(types.arch.word(&image[descriptor..]));
            let inst = file(types.arch.word(&image[class + 8..]));
            let arg = file(types.arch.word(&image[inst + 8..]));
            (
                file(pe.image_base() + u64::from(alias)),
                descriptor,
                class,
                inst,
                arg,
                class_type,
                types.table.get(36955).unwrap(),
            )
        };
        // This existing pointer-sized data word now references the field's
        // attributed descriptor for the SAME native List<XRDisplaySubsystem>.
        image[alias_pos..alias_pos + 8]
            .copy_from_slice(&(0x2000_0001u64 + 2 * 16358).to_le_bytes());
        {
            let types = RegisteredTypes::parse(&md, &image)?;
            let cache = RuntimeMetadata::default();
            assert_eq!(
                cache.resolve(&types, source)?,
                cache.resolve(&types, alias)?
            );
            assert_eq!(cache.0.lock().unwrap().identities.len(), 1);
        }
        for (offset, value) in [
            (descriptor_pos, xr_type), // Type pointer in place of a registered GenericClass*
            (class_pos, xr_type),      // non-generic open owner
            (class_pos + 8, xr_type),  // unregistered GenericInst*
            (class_pos + 16, xr_type), // method context on a class
            (inst_pos, 2),             // List declares exactly one argument
            (arg_pos, class_type),     // List refers to itself as its argument
            (arg_pos, 1),              // unregistered argument pointer
        ] {
            let saved: [u8; 8] = image[offset..offset + 8].try_into()?;
            image[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
            let types = RegisteredTypes::parse(&md, &image)?;
            let cache = RuntimeMetadata::default();
            assert!(cache.resolve(&types, source).is_err());
            assert!(cache.resolved_slot(source).is_none());
            image[offset..offset + 8].copy_from_slice(&saved);
        }
        Ok(())
    }
}
