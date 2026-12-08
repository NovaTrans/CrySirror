//! Mono's Array implementation delegates flattened operations to internal
//! calls. Its managed wrappers remove the first-dimension lower bound before
//! ClearInternal/GetValueImpl/SetValueImpl, but not before FastCopy.
use super::*;

impl Runtime {
    pub(crate) fn arr_mono_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        key: &MethodKey,
    ) -> Option<VmResult<Option<Value>>> {
        if !e.owner.is_builtin() && Some(e.owner.assembly) != self.corlib_il {
            return None;
        }
        if e.signature.explicit_this
            || e.signature.calling_convention != 0
            || e.signature.sentinel.is_some()
        {
            return None;
        }
        if matches!(
            e.name.as_str(),
            "GetGenericValueImpl" | "SetGenericValueImpl"
        ) {
            return Some(self.array_generic_value(e, args));
        }
        if e.signature.generic_arity != 0 || !e.method_args.is_empty() {
            return None;
        }
        if Some(e.owner.assembly) == self.corlib_il && e.signature.has_this {
            let indexed = matches!(e.signature.params.last(), Some(TypeSig::SzArray(t)) if **t == TypeSig::I4);
            if matches!(e.name.as_str(), "GetLength" | "GetLowerBound" | "Clone")
                || (indexed && matches!(e.name.as_str(), "GetValue" | "SetValue"))
            {
                return Some(self.arr_instance_call(e, args));
            }
        }
        if e.name == "CreateInstanceImpl"
            && !e.signature.has_this
            && key.parameter_types == ["System.Type", "System.Int32[]", "System.Int32[]"]
            && matches!(e.signature.return_type, TypeSig::Class(_))
        {
            // The actual managed lengths-only wrapper passes a null lower-bounds vector.
            return Some(self.array_create_from_dimensions(args, ArrayCreationShape::MonoInternal));
        }
        let int = "System.Int32";
        let array = "System.Array";
        let (parameters, result): (&[&str], TypeSig) = match e.name.as_str() {
            "GetRank" => (&[], TypeSig::I4),
            "GetValueImpl" => (&[int], TypeSig::Object),
            "SetValueImpl" => (&["System.Object", int], TypeSig::Void),
            "ClearInternal" => (&[array, int, int], TypeSig::Void),
            "FastCopy" => (&[array, int, array, int, int], TypeSig::Bool),
            _ => return None,
        };
        if e.signature.return_type != result
            || !key
                .parameter_types
                .iter()
                .map(String::as_str)
                .eq(parameters.iter().copied())
        {
            return None;
        }
        match (e.name.as_str(), e.signature.has_this, args.len()) {
            ("GetRank", true, 1) => Some((|| {
                let info = self.arr_info(&args[0], "array")?;
                Ok(Some(Value::I32(info.lengths.len() as i32)))
            })()),
            ("GetValueImpl", true, 2) | ("SetValueImpl", true, 3) => Some((|| {
                let info = self.arr_info(&args[0], "array")?;
                let pos = args.last().unwrap().as_i32()? as usize;
                if pos >= info.len {
                    return Err(bounds().into());
                }
                self.arr_check_boxable_element(&info.element)?;
                if args.len() == 2 {
                    let value = self.arr_get(info.object, pos, &info.element)?;
                    return Ok(Some(self.box_for_type(value, &info.element)?));
                }
                let value = self.arr_set_boxed(args[1].clone(), &info.element)?;
                self.arr_put(info.object, pos, value)?;
                Ok(None)
            })()),
            ("ClearInternal", false, 3) => Some((|| {
                let info = self.arr_info(&args[0], "array")?;
                let start = args[1].as_i32()? as usize;
                let n = args[2].as_i32()? as usize;
                if start > info.len || n > info.len - start {
                    return Err(bounds().into());
                }
                let value = self.default_value(&info.element)?;
                for i in start..start + n {
                    self.arr_tick()?;
                    self.arr_put(info.object, i, value.clone())?;
                }
                Ok(None)
            })()),
            ("FastCopy", false, 5) => Some((|| {
                let src = self.arr_info(&args[0], "sourceArray")?;
                let dst = self.arr_info(&args[2], "destinationArray")?;
                let si = args[1].as_i32()? as usize;
                let di = args[3].as_i32()? as usize;
                let n = args[4].as_i32()? as usize;
                if src.lengths.len() != dst.lengths.len()
                    || src.lower[0] != 0
                    || dst.lower[0] != 0
                    || si > src.len
                    || n > src.len - si
                    || di > dst.len
                    || n > dst.len - di
                {
                    return Ok(Some(Value::I32(0)));
                }
                if src.element != dst.element
                    && (self.is_value_type(&src.element)?
                        || self.is_value_type(&dst.element)?
                        || !self.type_assignable(&src.element, &dst.element)?)
                {
                    return Ok(Some(Value::I32(0)));
                }
                self.arr_copy_range(&src, si as i64, &dst, di as i64, n as i64, true)?;
                Ok(Some(Value::I32(1)))
            })()),
            _ => None,
        }
    }

    fn array_generic_value(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> VmResult<Option<Value>> {
        let [generic] = e.method_args.as_slice() else {
            return Err(unsupported(e));
        };
        let [array, index, Value::ByRef(slot)] = args else {
            return Err(unsupported(e));
        };
        if !e.signature.has_this
            || e.signature.generic_arity != 1
            || e.signature.return_type != TypeSig::Void
            || !matches!(e.signature.params.as_slice(), [TypeSig::I4, TypeSig::ByRef(t)] if **t == TypeSig::MVar(0))
            || self.address_element_type(slot)? != *generic
        {
            return Err(unsupported(e));
        }
        let info = self.arr_info(array, "array")?;
        let index = index.as_i32()? as usize;
        if index >= info.len {
            return Err(bounds().into());
        }
        if !self.array_reduced_type_match(&info.element, generic)?
            && (self.is_value_type(&info.element)?
                || self.is_value_type(generic)?
                || !self.type_assignable(&info.element, generic)?)
        {
            return Err(mismatch().into());
        }
        if e.name == "GetGenericValueImpl" {
            let value = self.arr_get(info.object, index, generic)?;
            self.write_byref(slot, value)?;
        } else {
            let value = self.read_byref(slot)?;
            self.arr_put(info.object, index, value)?;
        }
        Ok(None)
    }
}
