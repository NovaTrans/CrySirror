//! Method descriptors of intrinsic types, taken from the installed core
//! library. The runtime implements types such as `Dictionary<TKey, TValue>`
//! natively; reflection still sees the MethodDefs of the shipped mscorlib.
//! Each descriptor lives in the intrinsic assembly: its signature names
//! intrinsic types, and invoking it dispatches to the runtime's own
//! implementation by owner, name and signature.
use super::*;

const METHOD_BASE: u32 = 0x06d0_0000;
const METHOD_LIMIT: u32 = 0x06e0_0000;

#[derive(Default)]
pub(crate) struct CorlibReflection {
    methods: Vec<MethodDef>,
    /// The core-library MethodDef each descriptor was taken from.
    origins: Vec<u32>,
    /// Descriptor tokens per intrinsic owner; `None` when the installed core
    /// library does not define the type.
    owners: HashMap<u32, Option<Vec<u32>>>,
}

impl Runtime {
    pub(crate) fn corlib_reflection_members(&mut self, owner: &TypeHandle) -> Option<Result<Vec<MethodHandle>>> {
        if !owner.is_builtin() {
            return None;
        }
        // Array types declare only runtime Get/Set/Address accessors, which
        // have no metadata rows; their listed members come from System.Array.
        if self.array_types.contains_key(owner) {
            return Some(Ok(Vec::new()));
        }
        if !self.corlib_reflection.owners.contains_key(&owner.token) {
            let tokens = match self.corlib_reflection_describe(owner) {
                Ok(tokens) => tokens,
                Err(error) => return Some(Err(error)),
            };
            self.corlib_reflection.owners.insert(owner.token, tokens);
        }
        let tokens = self.corlib_reflection.owners.get(&owner.token)?.as_ref()?;
        Some(Ok(tokens.iter().map(|&token| MethodHandle::new(usize::MAX, token)).collect()))
    }

    pub(crate) fn corlib_reflection_definition(&self, token: u32) -> Option<Result<MethodDef>> {
        if !(METHOD_BASE..METHOD_LIMIT).contains(&token) {
            return None;
        }
        Some(
            self.corlib_reflection
                .methods
                .get((token - METHOD_BASE) as usize)
                .cloned()
                .ok_or_else(|| invalid("unknown core-library reflection method")),
        )
    }

    /// (core library, MethodDef) behind a descriptor, for its custom attributes.
    pub(crate) fn corlib_reflection_origin(&self, token: u32) -> Option<(usize, u32)> {
        let index = token.checked_sub(METHOD_BASE).filter(|_| token < METHOD_LIMIT)? as usize;
        Some((self.corlib_il?, *self.corlib_reflection.origins.get(index)?))
    }

    /// (core library, MethodDef) matching an intrinsic method declaration by
    /// owner, name, arity and instance-ness.
    pub(crate) fn corlib_reflection_method_origin(&self, owner: &TypeHandle, definition: &MethodDef) -> Option<(usize, u32)> {
        let (corlib, type_token) = self.corlib_reflection_type_origin(owner)?;
        let assembly = self.assembly(corlib).ok()?;
        let methods = &assembly.type_def(type_token).ok()?.methods;
        let token = methods.iter().copied().find(|&t| {
            assembly.method(t).is_ok_and(|m| {
                m.name == definition.name
                    && m.signature.params.len() == definition.signature.params.len()
                    && m.signature.has_this == definition.signature.has_this
            })
        })?;
        Some((corlib, token))
    }

    /// Whether the core library defines an intrinsic type as a value type
    /// (extending System.ValueType or System.Enum).
    pub(crate) fn corlib_value_type(&self, ty: &TypeHandle) -> bool {
        // System.Enum derives from System.ValueType but, like it, is a class.
        if self.base_type_name(ty).is_ok_and(|n| n == "System.Enum") {
            return false;
        }
        self.corlib_definition_base(ty).is_some_and(|b| b == "System.ValueType" || b == "System.Enum")
    }

    /// The `value__` storage type of an intrinsic enum per the core library.
    pub(crate) fn corlib_enum_storage(&self, ty: &TypeHandle) -> Option<TypeHandle> {
        if self.corlib_definition_base(ty)? != "System.Enum" {
            return None;
        }
        let (corlib, token) = self.corlib_reflection_type_origin(ty)?;
        let assembly = self.assembly(corlib).ok()?;
        let def = assembly.type_def(token).ok()?;
        let storage = def.fields.iter().filter_map(|&f| assembly.field(f).ok()).find(|f| f.name == "value__")?;
        Some(TypeHandle::builtin(match storage.ty {
            TypeSig::I1 => 4, TypeSig::U1 => 5, TypeSig::I2 => 6, TypeSig::U2 => 7,
            TypeSig::I4 => 8, TypeSig::U4 => 9, TypeSig::I8 => 10, TypeSig::U8 => 11,
            TypeSig::Char => 3, TypeSig::Bool => 2,
            _ => return None,
        }))
    }

    fn corlib_definition_base(&self, ty: &TypeHandle) -> Option<String> {
        if !ty.is_builtin() || self.compound_elements.contains_key(ty) {
            return None;
        }
        let (corlib, token) = self.corlib_reflection_type_origin(ty)?;
        let assembly = self.assembly(corlib).ok()?;
        let base = assembly.type_def(token).ok()?.extends?;
        assembly.type_name(base).ok()
    }

    /// (core library, TypeDef) of an intrinsic type, for its custom attributes.
    pub(crate) fn corlib_reflection_type_origin(&self, ty: &TypeHandle) -> Option<(usize, u32)> {
        let corlib = self.corlib_il?;
        let name = self.base_type_name(ty).ok()?;
        let assembly = self.assembly(corlib).ok()?;
        Some((corlib, assembly.type_def_by_name(&name)?))
    }

    /// The base class of an intrinsic type per its core-library definition.
    pub(crate) fn corlib_reflection_base(&mut self, ty: &TypeHandle) -> Option<Result<Option<TypeHandle>>> {
        let corlib = self.corlib_il?;
        let name = self.base_type_name(ty).ok()?;
        let assembly = self.assembly_arc(corlib).ok()?;
        let definition = assembly.type_def(assembly.type_def_by_name(&name)?).ok()?;
        let Some(extends) = definition.extends else { return Some(Ok(None)) };
        let sig = if extends >> 24 == 0x1b {
            assembly.type_specs.get(((extends & 0x00ff_ffff) as usize).checked_sub(1)?)?.clone()
        } else {
            TypeSig::Class(extends)
        };
        let sig = self.corlib_reflection_type(&assembly, &sig)?;
        Some(self.corlib_reflection_handle(&sig, &ty.generic_args).map(Some))
    }

    /// An intrinsic-assembly signature as a type, `!n` bound to `args`.
    fn corlib_reflection_handle(&mut self, sig: &TypeSig, args: &[TypeHandle]) -> Result<TypeHandle> {
        Ok(match sig {
            TypeSig::Class(token) | TypeSig::ValueType(token) => TypeHandle::builtin(*token),
            TypeSig::Object => TypeHandle::builtin(28),
            TypeSig::GenericInst { base, args: inner, .. } => {
                let mut handle = TypeHandle::builtin(*base);
                handle.generic_args = inner.iter().map(|a| self.corlib_reflection_handle(a, args)).collect::<Result<_>>()?;
                handle
            }
            TypeSig::Var(i) => args.get(*i as usize).cloned().ok_or_else(|| invalid("unbound core-library base argument"))?,
            other => self.resolve_sig(usize::MAX, other, args, &[])?,
        })
    }

    fn corlib_reflection_describe(&mut self, owner: &TypeHandle) -> Result<Option<Vec<u32>>> {
        let Some(corlib) = self.corlib_il else { return Ok(None) };
        let name = self.base_type_name(owner)?;
        let assembly = self.assembly_arc(corlib)?;
        let Some(definition) = assembly.type_def_by_name(&name).and_then(|t| assembly.type_def(t).ok()) else {
            return Ok(None);
        };
        let mut tokens = Vec::new();
        for &method in &definition.methods {
            let m = assembly.method(method)?;
            // A member whose signature names a type outside the intrinsic
            // model cannot be described; it is omitted from the listing.
            let Some(signature) = self.corlib_reflection_signature(&assembly, &m.signature) else { continue };
            let index = u32::try_from(self.corlib_reflection.methods.len()).ok()
                .filter(|i| METHOD_BASE + i < METHOD_LIMIT)
                .ok_or_else(|| Error::ResourceLimit("core-library reflection descriptors exhausted".into()))?;
            let token = METHOD_BASE + index;
            self.corlib_reflection.origins.push(method);
            self.corlib_reflection.methods.push(MethodDef {
                token,
                owner: owner.token,
                flags: m.flags,
                impl_flags: m.impl_flags,
                name: m.name.clone(),
                signature,
                body: None,
            });
            tokens.push(token);
        }
        Ok(Some(tokens))
    }

    fn corlib_reflection_signature(&mut self, assembly: &Assembly, sig: &MethodSig) -> Option<MethodSig> {
        let mut out = sig.clone();
        out.return_type = self.corlib_reflection_type(assembly, &sig.return_type)?;
        out.params = sig
            .params
            .iter()
            .map(|p| self.corlib_reflection_type(assembly, p))
            .collect::<Option<_>>()?;
        Some(out)
    }

    fn corlib_reflection_type(&mut self, assembly: &Assembly, sig: &TypeSig) -> Option<TypeSig> {
        Some(match sig {
            TypeSig::Class(token) | TypeSig::ValueType(token) => {
                let name = assembly.type_name(*token).ok()?;
                let primitive = match name.as_str() {
                    "System.Void" => Some(TypeSig::Void),
                    "System.Boolean" => Some(TypeSig::Bool),
                    "System.Char" => Some(TypeSig::Char),
                    "System.SByte" => Some(TypeSig::I1),
                    "System.Byte" => Some(TypeSig::U1),
                    "System.Int16" => Some(TypeSig::I2),
                    "System.UInt16" => Some(TypeSig::U2),
                    "System.Int32" => Some(TypeSig::I4),
                    "System.UInt32" => Some(TypeSig::U4),
                    "System.Int64" => Some(TypeSig::I8),
                    "System.UInt64" => Some(TypeSig::U8),
                    "System.Single" => Some(TypeSig::R4),
                    "System.Double" => Some(TypeSig::R8),
                    "System.String" => Some(TypeSig::String),
                    "System.Object" => Some(TypeSig::Object),
                    "System.IntPtr" => Some(TypeSig::I),
                    "System.UIntPtr" => Some(TypeSig::U),
                    _ => None,
                };
                if let Some(primitive) = primitive {
                    return Some(primitive);
                }
                let token = self.builtin_type(&name).token;
                if matches!(sig, TypeSig::ValueType(_)) { TypeSig::ValueType(token) } else { TypeSig::Class(token) }
            }
            TypeSig::GenericInst { is_value_type, base, args } => TypeSig::GenericInst {
                is_value_type: *is_value_type,
                base: self.builtin_type(&assembly.type_name(*base).ok()?).token,
                args: args.iter().map(|a| self.corlib_reflection_type(assembly, a)).collect::<Option<_>>()?,
            },
            TypeSig::SzArray(e) => TypeSig::SzArray(Box::new(self.corlib_reflection_type(assembly, e)?)),
            TypeSig::Array(e, rank) => TypeSig::Array(Box::new(self.corlib_reflection_type(assembly, e)?), *rank),
            TypeSig::ByRef(e) => TypeSig::ByRef(Box::new(self.corlib_reflection_type(assembly, e)?)),
            TypeSig::Ptr(e) => TypeSig::Ptr(Box::new(self.corlib_reflection_type(assembly, e)?)),
            TypeSig::Modified { ty, .. } => self.corlib_reflection_type(assembly, ty)?,
            TypeSig::FnPtr(_) | TypeSig::Pinned(_) => return None,
            other => other.clone(),
        })
    }
}
