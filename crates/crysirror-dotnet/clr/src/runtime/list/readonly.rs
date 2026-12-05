use super::*;
impl Runtime {
    pub(super) fn list_readonly_empty(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> VmResult<Option<Value>> {
        let sig = &e.signature;
        if !e.owner.is_builtin()
            || e.owner.generic_args.len() != 1
            || sig.has_this || sig.explicit_this || sig.generic_arity != 0
            || sig.calling_convention != 0 || sig.sentinel.is_some()
            || !sig.params.is_empty() || !args.is_empty() || !e.method_args.is_empty()
            || !self.linq_signature_type_kind(e, &sig.return_type, 0)
            || self.resolve_sig(e.assembly, &sig.return_type, &e.owner.generic_args, &[])
                .ok().as_ref() != Some(&e.owner)
        {
            return Err(unsupported(e));
        }
        let key = field(&e.owner, EMPTY_READONLY);
        if let Some(value) = self.statics.get(&key) {
            return Ok(Some(value.clone()));
        }
        let element = e.owner.generic_args[0].clone();
        // Share the actual Array.Empty<T> identity, including ICollection.SyncRoot.
        // Both cache keys contain the closed generic owner and are traced statics.
        let source = self.arr_empty(&element)?.as_object()?;
        let _root = self.heap.root(source)?;
        let value = self.array_readonly_wrapper(source, &element)?;
        self.statics.insert(key, value.clone());
        Ok(Some(value))
    }

    pub(in crate::runtime) fn list_readonly_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        ty: &TypeHandle,
    ) -> VmResult<Option<Value>> {
        let owner = self.base_type_name(&e.owner)?;
        let own = e.owner == *ty;
        let element = &ty.generic_args[0];
        let typed = e.owner.generic_args == [element.clone()];
        let gl = typed && owner == "System.Collections.Generic.IList`1";
        let gc = typed && owner == "System.Collections.Generic.ICollection`1";
        let rl = typed && owner == "System.Collections.Generic.IReadOnlyList`1";
        let rc = typed && owner == "System.Collections.Generic.IReadOnlyCollection`1";
        let ge = typed && owner == "System.Collections.Generic.IEnumerable`1";
        let nl = owner == "System.Collections.IList" && e.owner.generic_args.is_empty();
        let nc = owner == "System.Collections.ICollection" && e.owner.generic_args.is_empty();
        let ne = owner == "System.Collections.IEnumerable" && e.owner.generic_args.is_empty();
        if !(own || gl || gc || rl || rc || ge || nl || nc || ne) {
            return Err(unsupported(e));
        }
        let object = args.first().ok_or_else(|| unsupported(e))?.as_object()?;
        let void = TypeHandle::builtin(1);
        let bool_type = TypeHandle::builtin(2);
        let int = TypeHandle::builtin(8);
        let object_type = TypeHandle::builtin(28);
        if e.name == ".ctor" && own {
            let list = self.list_type(
                "System.Collections.Generic.IList`1",
                std::slice::from_ref(element),
            );
            if !self.list_signature(e, args, &[list], &void, 0) {
                return Err(unsupported(e));
            }
            if matches!(args[1], Value::Null) {
                return Err(self.completion_parameter_error("System.ArgumentNullException", "list"));
            }
            self.list_put(object, OWNER, args[1].clone())?;
            return Ok(None);
        }
        // AggregateException's existing producer stores its managed array in
        // the task module's ERRORS slot. That array is already an IList<T>;
        // use it directly so historical exception views share these validated
        // read-only interface paths without a detached or differently mutable
        // List wrapper. Normal constructors always use OWNER.
        let source = self
            .list_get(object, OWNER)
            .or_else(|original| self.list_get(object, 0xfe01_0012).map_err(|_| original))?;
        let source_is_array = matches!(&source,Value::Object(object) if matches!(self.heap.get(*object)?,ObjectData::Array{..}));
        let arg = if nl {
            object_type.clone()
        } else {
            element.clone()
        };
        match e.name.as_str() {
            "get_Items" if own => {
                let list = self.list_type(
                    "System.Collections.Generic.IList`1",
                    std::slice::from_ref(element),
                );
                if !self.list_signature(e, args, &[], &list, 0) {
                    return Err(unsupported(e));
                }
                Ok(Some(source))
            }
            "get_Count" if own || gc || rc || nc => {
                if !self.list_signature(e, args, &[], &int, 0) {
                    return Err(unsupported(e));
                }
                self.linq_interface(
                    source,
                    "System.Collections.Generic.ICollection`1",
                    vec![element.clone()],
                    "get_Count",
                    vec![],
                    TypeSig::I4,
                    &[],
                )
            }
            "get_Item" if own || gl || rl || nl => {
                if !self.list_signature(e, args, &[int], &arg, 0) {
                    return Err(unsupported(e));
                }
                let value = self
                    .linq_interface(
                        source,
                        "System.Collections.Generic.IList`1",
                        vec![element.clone()],
                        "get_Item",
                        vec![TypeSig::I4],
                        TypeSig::Var(0),
                        &[args[1].clone()],
                    )?
                    .ok_or_else(|| invalid("List indexer returned void"))?;
                Ok(Some(if nl {
                    self.box_for_type(value, element)?
                } else {
                    value
                }))
            }
            "Contains" | "IndexOf"
                if own || gc && e.name == "Contains" || gl && e.name == "IndexOf" || nl =>
            {
                let result = if e.name == "Contains" {
                    &bool_type
                } else {
                    &int
                };
                if !self.list_signature(e, args, &[arg], result, 0) {
                    return Err(unsupported(e));
                }
                let value = if nl {
                    self.list_object_value(&args[1], element, false)?
                } else {
                    Some(args[1].clone())
                };
                let Some(value) = value else {
                    return Ok(Some(Value::I32(if e.name == "Contains" { 0 } else { -1 })));
                };
                if source_is_array {
                    let array = source.as_object()?;
                    let length = match self.heap.get(array)? {
                        ObjectData::Array { elements, .. } => elements.len(),
                        _ => unreachable!(),
                    };
                    let index = self.list_index_of(array, element, &value, 0, length, false)?;
                    return Ok(if e.name == "Contains" {
                        boolean(index >= 0)
                    } else {
                        Some(Value::I32(index))
                    });
                }
                self.linq_interface(
                    source,
                    if e.name == "Contains" {
                        "System.Collections.Generic.ICollection`1"
                    } else {
                        "System.Collections.Generic.IList`1"
                    },
                    vec![element.clone()],
                    &e.name,
                    vec![TypeSig::Var(0)],
                    if e.name == "Contains" {
                        TypeSig::Bool
                    } else {
                        TypeSig::I4
                    },
                    &[value],
                )
            }
            "get_IsReadOnly" if gc || nl => {
                if !self.list_signature(e, args, &[], &bool_type, 0) {
                    return Err(unsupported(e));
                }
                Ok(boolean(true))
            }
            "get_IsFixedSize" if nl => {
                if !self.list_signature(e, args, &[], &bool_type, 0) {
                    return Err(unsupported(e));
                }
                Ok(boolean(true))
            }
            "get_IsSynchronized" if nc => {
                if !self.list_signature(e, args, &[], &bool_type, 0) {
                    return Err(unsupported(e));
                }
                Ok(boolean(false))
            }
            "get_SyncRoot" if nc => {
                if !self.list_signature(e, args, &[], &object_type, 0) {
                    return Err(unsupported(e));
                }
                if source_is_array {
                    return Ok(Some(source));
                }
                let collection = self.builtin_type("System.Collections.ICollection");
                if self.assignable(&source, &collection)? {
                    self.linq_interface(
                        source,
                        "System.Collections.ICollection",
                        vec![],
                        "get_SyncRoot",
                        vec![],
                        TypeSig::Object,
                        &[],
                    )
                } else {
                    Ok(Some(Value::Object(object)))
                }
            }
            "GetEnumerator" if own || ge || ne => {
                let result = if ne {
                    self.builtin_type("System.Collections.IEnumerator")
                } else {
                    self.list_type(
                        "System.Collections.Generic.IEnumerator`1",
                        std::slice::from_ref(element),
                    )
                };
                let internal = e.assembly == usize::MAX
                    && matches!(e.signature.return_type, TypeSig::Object)
                    && (ge || ne);
                if !self.list_signature(
                    e,
                    args,
                    &[],
                    if internal { &object_type } else { &result },
                    0,
                ) {
                    return Err(unsupported(e));
                }
                if ne {
                    self.linq_interface(
                        source,
                        "System.Collections.IEnumerable",
                        vec![],
                        "GetEnumerator",
                        vec![],
                        TypeSig::Object,
                        &[],
                    )
                } else {
                    self.linq_enumerator(source, element).map(Some)
                }
            }
            "CopyTo" if own || gc || nc => {
                let array = if nc {
                    self.builtin_type("System.Array")
                } else {
                    self.compound_type(element.clone(), CompoundTypeKind::Vector)?
                };
                if !self.list_signature(e, args, &[array, int], &void, 0) {
                    return Err(unsupported(e));
                }
                if !nc && !source_is_array {
                    return self.linq_interface(
                        source,
                        "System.Collections.Generic.ICollection`1",
                        vec![element.clone()],
                        "CopyTo",
                        vec![TypeSig::SzArray(Box::new(TypeSig::Var(0))), TypeSig::I4],
                        TypeSig::Void,
                        &args[1..],
                    );
                }
                // IList<T> need not implement the non-generic ICollection.
                // ReadOnlyCollection performs rank/type validation then reads
                // Count and its typed indexer; it never enumerates the source.
                self.list_readonly_copy(source, ty, &args[1], args[2].as_i32()?, nc)?;
                Ok(None)
            }
            "set_Item" if gl || nl => {
                if !self.list_signature(e, args, &[int, arg], &void, 0) {
                    return Err(unsupported(e));
                }
                Err(managed("System.NotSupportedException", "Collection is read-only.").into())
            }
            "Add" if gc || nl => {
                if !self.list_signature(e, args, &[arg], if nl { &int } else { &void }, 0) {
                    return Err(unsupported(e));
                }
                Err(managed("System.NotSupportedException", "Collection is read-only.").into())
            }
            "Insert" if gl || nl => {
                if !self.list_signature(e, args, &[int, arg], &void, 0) {
                    return Err(unsupported(e));
                }
                Err(managed("System.NotSupportedException", "Collection is read-only.").into())
            }
            "Remove" if gc || nl => {
                if !self.list_signature(e, args, &[arg], if nl { &void } else { &bool_type }, 0) {
                    return Err(unsupported(e));
                }
                Err(managed("System.NotSupportedException", "Collection is read-only.").into())
            }
            "RemoveAt" if gl || nl => {
                if !self.list_signature(e, args, &[int], &void, 0) {
                    return Err(unsupported(e));
                }
                Err(managed("System.NotSupportedException", "Collection is read-only.").into())
            }
            "Clear" if gc || nl => {
                if !self.list_signature(e, args, &[], &void, 0) {
                    return Err(unsupported(e));
                }
                Err(managed("System.NotSupportedException", "Collection is read-only.").into())
            }
            _ => Err(unsupported(e)),
        }
    }
    pub(in crate::runtime) fn list_readonly_copy(
        &mut self,
        source: Value,
        ty: &TypeHandle,
        array: &Value,
        index: i32,
        nongeneric: bool,
    ) -> VmResult<()> {
        if matches!(array, Value::Null) {
            return Err(self.completion_parameter_error("System.ArgumentNullException", "array"));
        }
        let target = array.as_object()?;
        let (element, total, rank, lower) = match self.heap.get(target)? {
            ObjectData::Array {
                element_type,
                elements,
                lengths,
                lower_bounds,
            } => (
                element_type.clone(),
                elements.len(),
                lengths.len(),
                lower_bounds.clone(),
            ),
            _ => return Err(argument("array").into()),
        };
        if rank != 1 || lower != [0] {
            return Err(argument("Only zero-based one-dimensional arrays are supported.").into());
        }
        if index < 0 {
            return Err(self.completion_parameter_error("System.ArgumentOutOfRangeException", "index"));
        }
        let size = self
            .linq_interface(
                source.clone(),
                "System.Collections.Generic.ICollection`1",
                (ty.generic_args.clone()).into(),
                "get_Count",
                vec![],
                TypeSig::I4,
                &[],
            )?
            .ok_or_else(|| invalid("Count returned void"))?
            .as_i32()? as usize;
        if index as usize > total || size > total - index as usize {
            return Err(argument("Destination array is not long enough.").into());
        }
        if element != ty.generic_args[0] && self.is_value_type(&element)? {
            return Err(managed(
                if nongeneric {
                    "System.ArgumentException"
                } else {
                    "System.ArrayTypeMismatchException"
                },
                "Invalid array type",
            )
            .into());
        }
        for at in 0..size {
            let value = self
                .linq_interface(
                    source.clone(),
                    "System.Collections.Generic.IList`1",
                    (ty.generic_args.clone()).into(),
                    "get_Item",
                    vec![TypeSig::I4],
                    TypeSig::Var(0),
                    &[Value::I32(at as i32)],
                )?
                .ok_or_else(|| invalid("List indexer returned void"))?;
            let value = if element == ty.generic_args[0] {
                value
            } else {
                self.box_for_type(value, &ty.generic_args[0])?
            };
            if !self.value_fits(&value, &element)? {
                return Err(managed(
                    if nongeneric {
                        "System.ArgumentException"
                    } else {
                        "System.ArrayTypeMismatchException"
                    },
                    "Invalid array type",
                )
                .into());
            }
            self.list_set(target, index as usize + at, value)?;
        }
        Ok(())
    }
}
