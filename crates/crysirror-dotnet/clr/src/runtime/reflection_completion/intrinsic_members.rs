//! Metadata for existing intrinsic collection kernels. Internal row identities
//! are disjoint from ECMA MethodDef tokens: System.Collections and CoreLib use
//! separate token spaces, while the runtime uses one intrinsic assembly domain.
use super::*;
use super::intrinsic_members_catalog::{Parameter, Record, Sig, RECORDS};

const FIRST_COLLECTION: usize = 37;
const COLLECTION_TOKEN_BASE: u32 = 0x06ef_2600;

impl Runtime {
    fn intrinsic_register_signature(&mut self, signature: &Sig) {
        match signature {
            Sig::Named(name) => { self.builtin_type(name); }
            Sig::Var(_) => {}
            Sig::Generic(name, args, _) => {
                self.builtin_type(name);
                for argument in *args { self.intrinsic_register_signature(argument); }
            }
        }
    }

    fn intrinsic_signature(&self, signature: &Sig) -> Result<TypeSig> {
        Ok(match signature {
            Sig::Var(index) => TypeSig::Var(*index),
            Sig::Named(name) => match *name {
                "System.Void" => TypeSig::Void,
                "System.Boolean" => TypeSig::Bool,
                "System.Int32" => TypeSig::I4,
                "System.Object" => TypeSig::Object,
                "System.String" => TypeSig::String,
                "System.Runtime.Serialization.StreamingContext" => TypeSig::ValueType(*self.builtins.get(*name)
                    .ok_or_else(|| invalid("StreamingContext is not registered"))?),
                name => TypeSig::Class(*self.builtins.get(name).ok_or_else(|| invalid("intrinsic signature type is not registered"))?),
            },
            Sig::Generic(name, args, value_type) => TypeSig::GenericInst {
                is_value_type: *value_type,
                base: *self.builtins.get(*name).ok_or_else(|| invalid("intrinsic generic signature is not registered"))?,
                args: args.iter().map(|arg| self.intrinsic_signature(arg)).collect::<Result<_>>()?,
            },
        })
    }

    pub(crate) fn intrinsic_collection_members(&mut self, owner: &TypeHandle) -> Option<Result<Vec<MethodHandle>>> {
        if !owner.is_builtin() { return None; }
        let name = self.base_type_name(owner).ok()?;
        let indexes: Vec<_> = RECORDS.iter().enumerate().skip(FIRST_COLLECTION)
            .filter(|(_, record)| record.owner == name).map(|(index, _)| index).collect();
        if indexes.is_empty() { return None; }
        let context = match self.reflection_type_context(owner) {
            Ok(context) => context,
            Err(error) => return Some(Err(error)),
        };
        for &index in &indexes {
            let record = &RECORDS[index];
            self.intrinsic_register_signature(&record.returned);
            for parameter in record.parameters { self.intrinsic_register_signature(&parameter.ty); }
        }
        Some(Ok(indexes.into_iter().map(|index| MethodHandle {
            assembly: usize::MAX,
            token: COLLECTION_TOKEN_BASE + (index - FIRST_COLLECTION) as u32,
            type_args: (context.clone()).into(), method_args: (Vec::new()).into(),
        }).collect()))
    }

    fn intrinsic_collection_record(&self, token: u32) -> Option<&'static Record> {
        let index = token.checked_sub(COLLECTION_TOKEN_BASE)? as usize;
        RECORDS.get(FIRST_COLLECTION.checked_add(index)?)
    }

    pub(crate) fn intrinsic_collection_definition(&self, token: u32) -> Option<Result<MethodDef>> {
        let record = self.intrinsic_collection_record(token)?;
        Some((|| Ok(MethodDef {
            token,
            owner: *self.builtins.get(record.owner).ok_or_else(|| invalid("intrinsic collection owner is not loaded"))?,
            flags: record.flags, impl_flags: record.impl_flags, name: record.name.into(), body: None,
            signature: MethodSig {
                has_this: true, explicit_this: false, generic_arity: 0,
                params: record.parameters.iter().map(|parameter| self.intrinsic_signature(&parameter.ty)).collect::<Result<_>>()?,
                return_type: self.intrinsic_signature(&record.returned)?,
                calling_convention: 0, sentinel: None,
            },
        }))())
    }

    fn intrinsic_member_record(&self, method: &MethodHandle) -> Option<&'static Record> {
        if method.assembly != usize::MAX { return None; }
        self.intrinsic_collection_record(method.token).or_else(||
            RECORDS[..FIRST_COLLECTION].iter().find(|record| record.token == method.token))
    }

    pub(crate) fn intrinsic_member_metadata_token(&self, method: &MethodHandle) -> Option<u32> {
        if let Some(token) = self.bcl_reflection_metadata_token(method) { return Some(token); }
        if let Some(token) = self.initialization_reflection_metadata_token(method) { return Some(token); }
        if let Some(token) = self.gc_reflection_metadata_token(method) { return Some(token); }
        self.intrinsic_member_record(method).map(|record| record.token)
    }

    pub(crate) fn intrinsic_parameter_metadata(&self, method: &MethodHandle, sequence: u16) -> Option<(u32, Option<&'static str>, u16)> {
        if let Some(metadata) = self.bcl_reflection_parameter_metadata(method, sequence) { return Some(metadata); }
        if let Some(metadata) = self.initialization_reflection_parameter_metadata(method, sequence) { return Some(metadata); }
        if let Some(metadata) = self.gc_reflection_parameter_metadata(method, sequence) { return Some(metadata); }
        let record = self.intrinsic_member_record(method)?;
        let parameter: &Parameter = if sequence == 0 { record.return_parameter.as_ref()? }
            else { record.parameters.get(sequence as usize - 1)? };
        Some((parameter.token, parameter.name, parameter.flags))
    }
}
