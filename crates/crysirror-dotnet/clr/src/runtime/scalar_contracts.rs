//! Exact scalar virtual slots and the selected object-to-Int32 conversion.
use super::*;

impl Runtime {
    pub(crate) fn scalar_virtual_target(
        &mut self,
        target: &CallTarget,
        actual: &TypeHandle,
    ) -> Result<Option<CallTarget>> {
        let CallTarget::External(external) = target else {
            return Ok(None);
        };
        // A primitive's IComparable.CompareTo(object) (a generic method
        // constrained to IComparable over a primitive type argument).
        if external.owner.is_builtin()
            && external.owner.generic_args.is_empty()
            && actual.is_builtin()
            && matches!(actual.token, 2..=13 | 24 | 25)
            && external.name == "CompareTo"
            && external.signature.has_this
            && external.signature.params == [TypeSig::Object]
            && external.signature.return_type == TypeSig::I4
            && self.base_type_name(&external.owner)? == "System.IComparable"
        {
            let mut forwarded = external.clone();
            std::sync::Arc::make_mut(&mut forwarded).owner = actual.clone();
            return Ok(Some(CallTarget::External(forwarded)));
        }
        if !external.owner.is_builtin()
            || !external.owner.generic_args.is_empty()
            || !matches!(
                self.base_type_name(&external.owner)?.as_str(),
                "System.Object" | "System.ValueType" | "System.Enum"
            )
            || !external.signature.has_this
            || external.signature.explicit_this
            || external.signature.calling_convention != 0
            || external.signature.sentinel.is_some()
            || external.signature.generic_arity != 0
            || !external.method_args.is_empty()
        {
            return Ok(None);
        }
        let scalar = actual.is_builtin() && matches!(actual.token, 2..=13 | 24 | 25);
        let enumeration = if scalar {
            false
        } else {
            self.enum_storage_type(actual)?.is_some()
        };
        if !scalar && !enumeration {
            return Ok(None);
        }
        let matches_slot = match external.name.as_str() {
            "GetHashCode" => {
                external.signature.params.is_empty()
                    && external.signature.return_type == TypeSig::I4
            }
            "ToString" if enumeration => {
                external.signature.params.is_empty()
                    && external.signature.return_type == TypeSig::String
            }
            "Equals" if enumeration => {
                external.signature.params == [TypeSig::Object]
                    && external.signature.return_type == TypeSig::Bool
            }
            _ => false,
        };
        if !matches_slot {
            return Ok(None);
        }
        let mut forwarded = external.clone();
        std::sync::Arc::make_mut(&mut forwarded).owner = if enumeration {
            self.builtin_type("System.Enum")
        } else {
            actual.clone()
        };
        Ok(Some(CallTarget::External(forwarded)))
    }

    pub(crate) fn scalar_contract_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> Option<VmResult<Option<Value>>> {
        if let Some(result) = self.enum_contract_call(e, args) {
            return Some(result);
        }
        let name = self.base_type_name(&e.owner).ok()?;
        if !e.owner.is_builtin() {
            return None;
        }
        if e.name == "GetHashCode"
            && (matches!(e.owner.token, 2..=13 | 24 | 25) || name == "System.Enum")
        {
            return Some((|| {
                if !e.owner.generic_args.is_empty()
                    || !self.async_signature_shape(e, args, true, 0, &[], &TypeHandle::builtin(8))
                {
                    return Err(Error::Unsupported("scalar GetHashCode signature".into()).into());
                }
                let value = self.deref(&args[0])?;
                let (ty, value) = match value {
                    Value::Object(object) => match self.heap.get(object)?.clone() {
                        ObjectData::Boxed { ty, value } => {
                            let exact = if name == "System.Enum" {
                                self.enum_storage_type(&ty)?.is_some()
                            } else {
                                ty == e.owner
                            };
                            if !exact {
                                return Err(invalid(
                                    "scalar hash boxed receiver type differs from declaring type",
                                )
                                .into());
                            }
                            (ty, value)
                        }
                        _ => {
                            return Err(invalid("scalar hash requires its exact boxed value").into())
                        }
                    },
                    value => (e.owner.clone(), value),
                };
                let storage = self.enum_storage_type(&ty)?.unwrap_or(ty);
                if !storage.is_builtin() || !matches!(storage.token, 2..=13 | 24 | 25) {
                    return Err(invalid("scalar hash receiver has no primitive storage").into());
                }
                Ok(Some(Value::I32(numeric::scalar_hash(
                    storage.token,
                    &value,
                )?)))
            })());
        }
        if name != "System.Convert" || e.name != "ToInt32" {
            return None;
        }
        // Other typed Convert overloads retain their existing Decimal route.
        if e.signature.params != [TypeSig::Object] {
            return None;
        }
        Some((|| {
            if !e.owner.generic_args.is_empty()
                || !self.async_signature_shape(
                    e,
                    args,
                    false,
                    0,
                    &[TypeHandle::builtin(28)],
                    &TypeHandle::builtin(8),
                )
            {
                return Err(Error::Unsupported("Convert.ToInt32(Object) signature".into()).into());
            }
            if matches!(args[0], Value::Null) {
                return Ok(Some(Value::I32(0)));
            }
            let actual = self.value_type(&args[0])?;
            if !actual.is_builtin() && self.enum_storage_type(&actual)?.is_none() {
                let interface = self.builtin_type("System.IConvertible");
                if !self.type_assignable(&actual, &interface)? {
                    return Err(managed(
                        "System.InvalidCastException",
                        "object does not implement IConvertible",
                    )
                    .into());
                }
                let provider = self.builtin_type("System.IFormatProvider");
                let external = ExternalMethod {
                    owner: interface,
                    name: "ToInt32".into(),
                    assembly: usize::MAX,
                    method_args: vec![provider],
                    method_token: None,
                    signature: MethodSig {
                        has_this: true,
                        explicit_this: false,
                        generic_arity: 0,
                        params: vec![TypeSig::MVar(0)],
                        return_type: TypeSig::I4,
                        calling_convention: 0,
                        sentinel: None,
                    },
                };
                let mut target = self.virtual_target(CallTarget::External(std::sync::Arc::new(external)), &args[0])?;
                let receiver = if let CallTarget::Managed(method) = &mut target {
                    if self
                        .assembly(method.assembly)?
                        .method(method.token)?
                        .signature
                        .generic_arity
                        != 0
                    {
                        return Err(invalid("IConvertible slot cannot be generic").into());
                    }
                    method.method_args.clear();
                    if self.is_value_type(&actual)? {
                        Value::ByRef(ManagedByRef::Boxed(args[0].as_object()?))
                    } else {
                        args[0].clone()
                    }
                } else {
                    return Err(Error::Unsupported(
                        "custom IConvertible.ToInt32 implementation".into(),
                    )
                    .into());
                };
                let mark = self.transient_roots.len();
                self.transient_roots.push(args[0].clone());
                let result = self.invoke_target(target, vec![receiver, Value::Null]);
                self.transient_roots.truncate(mark);
                return result;
            }
            if actual == TypeHandle::builtin(14)
                && !self.globalization_current_name(false)?.is_empty()
            {
                return Err(Error::Unsupported(
                    "Convert.ToInt32(Object String) requires implemented culture numeric parsing"
                        .into(),
                )
                .into());
            }
            self.formatter_convert_value(&args[0], &TypeHandle::builtin(8))
                .map(Some)
        })())
    }
}
