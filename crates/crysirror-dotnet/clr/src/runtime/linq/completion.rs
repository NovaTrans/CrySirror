//! Enumerable completion: exact overload admission and independently verified
//! numeric, grouped aggregation, ordering and materialization contracts.
use super::*;
mod grouped;
mod materialize;
mod numeric;
mod randomized;
#[cfg(test)]
mod tests;

const COUNT_BY: i32 = 40;
const AGGREGATE_BY: i32 = 41;
const INDEX_PAIRS: i32 = 42;
const SHUFFLE: i32 = 43;
const RESULT_TYPE: u32 = 0xfa10_0301;
const ACCUMULATOR: u32 = 0xfa10_0302;
const SEED_FACTORY: u32 = 0xfa10_0303;
const GROUPED_DATA: u32 = 0xfa10_0304;

pub(super) fn has_finally(op: i32) -> bool {
    matches!(op, COUNT_BY | AGGREGATE_BY | INDEX_PAIRS | SHUFFLE)
}

impl Runtime {
    /// Resolution intentionally normalizes a CLI class/value-type marker. A
    /// builtin entry point must still reject a forged marker before touching
    /// the source; equal resolved handles alone do not validate a signature.
    pub(crate) fn linq_signature_type_kind(
        &mut self,
        e: &ExternalMethod,
        sig: &TypeSig,
        depth: usize,
    ) -> bool {
        if depth > 64 {
            return false;
        }
        match sig {
            TypeSig::Class(_) | TypeSig::ValueType(_) => {
                let Ok(ty) =
                    self.resolve_sig(e.assembly, sig, &e.owner.generic_args, &e.method_args)
                else {
                    return false;
                };
                self.is_value_type(&ty).ok() == Some(matches!(sig, TypeSig::ValueType(_)))
            }
            TypeSig::GenericInst {
                is_value_type,
                args,
                ..
            } => {
                let Ok(ty) =
                    self.resolve_sig(e.assembly, sig, &e.owner.generic_args, &e.method_args)
                else {
                    return false;
                };
                self.is_value_type(&ty).ok() == Some(*is_value_type)
                    && args
                        .iter()
                        .all(|arg| self.linq_signature_type_kind(e, arg, depth + 1))
            }
            TypeSig::ByRef(inner) | TypeSig::Ptr(inner) | TypeSig::SzArray(inner) => {
                self.linq_signature_type_kind(e, inner, depth + 1)
            }
            TypeSig::Array(inner, _) => self.linq_signature_type_kind(e, inner, depth + 1),
            TypeSig::Modified { ty, .. } => self.linq_signature_type_kind(e, ty, depth + 1),
            TypeSig::Pinned(_) | TypeSig::FnPtr(_) => false,
            _ => true,
        }
    }
    fn linq_completion_type(&mut self, name: &str, args: &[TypeHandle]) -> TypeHandle {
        let mut ty = self.builtin_type(name);
        ty.generic_args = (args.to_vec()).into();
        ty
    }
    fn linq_completion_sequence(&mut self, element: &TypeHandle) -> TypeHandle {
        self.linq_completion_type(
            "System.Collections.Generic.IEnumerable`1",
            std::slice::from_ref(element),
        )
    }
    pub(super) fn linq_completion_shape(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> VmResult<(Vec<TypeHandle>, TypeHandle)> {
        if e.signature.has_this
            || !e.owner.is_builtin()
            || e.signature.explicit_this
            || e.signature.calling_convention != 0
            || e.signature.sentinel.is_some()
            || !e.owner.generic_args.is_empty()
            || e.signature.params.len() != args.len()
            || e.signature.generic_arity as usize != e.method_args.len()
            || self.base_type_name(&e.owner)? != "System.Linq.Enumerable"
            || !self.linq_signature_type_kind(e, &e.signature.return_type, 0)
            || !e
                .signature
                .params
                .iter()
                .all(|sig| self.linq_signature_type_kind(e, sig, 0))
        {
            return Err(unsupported(e));
        }
        let parameters = e
            .signature
            .params
            .iter()
            .map(|t| self.resolve_sig(e.assembly, t, &[], &e.method_args))
            .collect::<Result<Vec<_>>>()?;
        let result = self.resolve_sig(e.assembly, &e.signature.return_type, &[], &e.method_args)?;
        Ok((parameters, result))
    }

    pub(super) fn linq_completion_enumerable(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> Option<VmResult<Value>> {
        match e.name.as_str() {
            "Sum" | "Average" | "Min" | "Max" => Some(self.linq_numeric_complete(e, args)),
            "Order"
            | "OrderDescending"
            | "CountBy"
            | "AggregateBy"
            | "Index"
            | "TryGetNonEnumeratedCount" => Some(self.linq_completion_create(e, args)),
            "ToDictionary" => Some(self.linq_dictionary_complete(e, args)),
            "ToArray" | "ToList" => Some(self.linq_materialize_complete(e, args)),
            "Shuffle" | "Reverse" => Some(self.linq_randomized_create(e, args)),
            _ => None,
        }
    }

    pub(super) fn linq_completion_move(
        &mut self,
        cursor: ObjectRef,
        plan: ObjectRef,
        op: i32,
        input: &TypeHandle,
    ) -> Option<VmResult<bool>> {
        if !has_finally(op) {
            return None;
        }
        if op == SHUFFLE {
            return Some(self.linq_shuffle_next(cursor, plan, input));
        }
        Some(self.linq_completion_next(cursor, plan, op, input))
    }
    pub(super) fn linq_completion_dispose(&mut self, cursor: ObjectRef) -> Result<()> {
        self.linq_put(cursor, GROUPED_DATA, Value::Null)
    }
}
