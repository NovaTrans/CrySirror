use super::*;

const MODIFIER: &str = "System.Reflection.ParameterModifier";
const MODIFIER_BITS: u32 = 0xfb81_0005;

fn primitive(ty: &TypeHandle) -> bool {
    ty.is_builtin() && matches!(ty.token, 2..=13 | 24 | 25)
}

impl Runtime {
    pub(crate) fn reflection_completion_default_value(
        &mut self,
        ty: &TypeHandle,
    ) -> Option<Result<Value>> {
        if let Some(value) = self.emit_default_value(ty) {
            return Some(value);
        }
        if let Some(storage) = self.reflection_supplemental_enum_storage(ty) {
            return Some(self.default_value(&storage));
        }
        if !ty.is_builtin()
            || !ty.generic_args.is_empty()
            || self.base_type_name(ty).ok()?.as_str() != MODIFIER
        {
            return None;
        }
        Some(Ok(Value::Struct(Box::new(StructValue {
            ty: ty.clone(),
            fields: crate::value::FieldMap::from_iter([(field(ty, MODIFIER_BITS), Value::Null)]),
        }))))
    }

    pub(super) fn reflection_parameter_modifier(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        params: &[&str],
        result: &str,
    ) -> VmResult<Option<Value>> {
        if !e.signature.has_this {
            return Err(unsupported(e));
        }
        match (e.name.as_str(), params, result) {
            (".ctor", ["System.Int32"], "System.Void") => {
                let count = args[1].as_i32()?;
                if count <= 0 {
                    return Err(argument("parameterCount must be positive").into());
                }
                let element = TypeHandle::builtin(2);
                self.heap.check_array_allocation_for_type(
                    &element,
                    count as usize,
                    1,
                    &Value::I32(0),
                )?;
                let mut values = Vec::new();
                values.try_reserve_exact(count as usize).map_err(|_| {
                    managed("System.OutOfMemoryException", "parameter modifier storage")
                })?;
                values.resize(count as usize, Value::I32(0));
                let bits = Value::Object(self.make_array(element, values)?);
                let value = Value::Struct(Box::new(StructValue {
                    ty: e.owner.clone(),
                    fields: crate::value::FieldMap::from_iter([(field(&e.owner, MODIFIER_BITS), bits)]),
                }));
                match &args[0] {
                    Value::ByRef(reference) => self.write_byref(reference, value)?,
                    Value::Object(object) => match self.heap.get_mut(*object)? {
                        ObjectData::Boxed { value: stored, .. } => *stored = value,
                        _ => {
                            return Err(
                                invalid("ParameterModifier requires a value receiver").into()
                            )
                        }
                    },
                    _ => return Err(invalid("ParameterModifier requires a value receiver").into()),
                }
                Ok(None)
            }
            ("get_Item", ["System.Int32"], "System.Boolean")
            | ("set_Item", ["System.Int32", "System.Boolean"], "System.Void") => {
                let raw = self.deref(&args[0])?;
                let raw = self.unbox_for_type(raw, &e.owner)?;
                let record = match raw {
                    Value::Struct(record) => record,
                    _ => return Err(invalid("ParameterModifier requires value storage").into()),
                };
                let bits = record
                    .fields
                    .get(&field(&e.owner, MODIFIER_BITS))
                    .cloned()
                    .unwrap_or(Value::Null);
                if matches!(bits, Value::Null) {
                    return Err(managed(
                        "System.NullReferenceException",
                        "uninitialized ParameterModifier",
                    )
                    .into());
                }
                let index = args[1].as_i32()?;
                let array = bits.as_object()?;
                let value = match self.heap.get(array)? {
                    ObjectData::Array { elements, .. } => usize::try_from(index)
                        .ok()
                        .and_then(|i| elements.get(i))
                        
                        .ok_or_else(|| {
                            managed(
                                "System.IndexOutOfRangeException",
                                "parameter modifier index",
                            )
                        })?,
                    _ => return Err(invalid("ParameterModifier backing storage").into()),
                };
                if e.name == "get_Item" {
                    return Ok(Some(value));
                }
                if let ObjectData::Array { elements, .. } = self.heap.get_mut(array)? {
                    elements.set(index as usize, Value::I32(i32::from(args[2].as_i32()? != 0)))?;
                }
                Ok(None)
            }
            _ => Err(unsupported(e)),
        }
    }

    pub(super) fn reflection_bind_primitive_type(
        &mut self,
        from: &TypeHandle,
        to: &TypeHandle,
    ) -> Result<bool> {
        let from = self
            .enum_storage_type(from)?
            .unwrap_or_else(|| from.clone());
        if from == *to {
            return Ok(true);
        }
        // DefaultBinder's UInt16 row omits Char, unlike Invoke's native table.
        const WIDE: [u16; 14] = [
            0, 0, 0x0004, 0x3f88, 0x3550, 0x3fe8, 0x3540, 0x3f80, 0x3500, 0x3e00, 0x3400, 0x3800,
            0x3000, 0x2000,
        ];
        Ok(from.is_builtin()
            && to.is_builtin()
            && (2..=13).contains(&from.token)
            && (2..=13).contains(&to.token)
            && WIDE[from.token as usize] & (1 << to.token) != 0)
    }

    pub(super) fn reflection_constructor_accepts(
        &mut self,
        actual: &[TypeHandle],
        requested: &[TypeHandle],
        exact: bool,
    ) -> Result<bool> {
        if actual.len() != requested.len() {
            return Ok(false);
        }
        for (target, source) in actual.iter().zip(requested) {
            if target == source {
                continue;
            }
            if exact {
                return Ok(false);
            }
            if target == &TypeHandle::builtin(28) {
                continue;
            }
            if primitive(target) {
                if !self.reflection_bind_primitive_type(source, target)? {
                    return Ok(false);
                }
            } else if !self.type_assignable(source, target)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    pub(super) fn reflection_constructor_candidate(
        &mut self,
        assembly: usize,
        definition: &MethodDef,
        actual: &[TypeHandle],
        requested: &[TypeHandle],
        flags: u32,
    ) -> Result<bool> {
        if actual.len() == requested.len() {
            return if flags & EXACT_BINDING as u32 != 0 && flags & 0x100 == 0 {
                Ok(actual == requested)
            } else {
                Ok(true)
            };
        }
        // The independently recorded intrinsic rows have no optional or params
        // parameters. Their metadata does not live in a guest assembly table.
        if assembly == usize::MAX {
            return Ok(false);
        }
        // GetConstructor passes the entire BindingFlags value to the runtime's
        // common method filter. Dynamic flags can expose an optional/params
        // candidate to a custom Binder, even though DefaultBinder.SelectMethod
        // later requires an exact argument count.
        if flags & (0x100 | 0x200 | 0x1000 | 0x2000) == 0 {
            return Ok(false);
        }
        if requested.len() > actual.len() && definition.signature.calling_convention == 5 {
            return Ok(true);
        }
        if requested.len() < actual.len() && flags & 0x40000 != 0 {
            if self.assembly(assembly)?.params.iter().any(|p| {
                p.method == definition.token
                    && p.sequence as usize == requested.len() + 1
                    && p.flags & 0x10 != 0
            }) {
                return Ok(true);
            }
        }
        if actual.is_empty() || requested.len() < actual.len() - 1 {
            return Ok(false);
        }
        if !matches!(
            self.compound_elements.get(actual.last().unwrap()),
            Some((_, CompoundTypeKind::Vector | CompoundTypeKind::Array(..)))
        ) {
            return Ok(false);
        }
        let parameter = self
            .assembly(assembly)?
            .params
            .iter()
            .find(|p| p.method == definition.token && p.sequence as usize == actual.len())
            .map(|p| p.token);
        match parameter {
            Some(parameter) => self.reflection_parameter_has_attribute(
                assembly,
                parameter,
                "System.ParamArrayAttribute",
            ),
            None => Ok(false),
        }
    }

    pub(super) fn reflection_constructor_more_specific(
        &mut self,
        left: &[TypeHandle],
        right: &[TypeHandle],
        requested: &[TypeHandle],
    ) -> Result<i32> {
        let mut left_better = false;
        let mut right_better = false;
        for ((left, right), wanted) in left.iter().zip(right).zip(requested) {
            if left == right {
                continue;
            }
            let result = if left == wanted {
                1
            } else if right == wanted {
                2
            } else {
                let left_ref = match self.compound_elements.get(left) {
                    Some((element, CompoundTypeKind::ByRef)) => Some(element.clone()),
                    _ => None,
                };
                let right_ref = match self.compound_elements.get(right) {
                    Some((element, CompoundTypeKind::ByRef)) => Some(element.clone()),
                    _ => None,
                };
                if left_ref.as_ref() == Some(right) && right_ref.is_none() {
                    right_better = true;
                    continue;
                }
                if right_ref.as_ref() == Some(left) && left_ref.is_none() {
                    left_better = true;
                    continue;
                }
                let left = left_ref.as_ref().unwrap_or(left);
                let right = right_ref.as_ref().unwrap_or(right);
                let l_from_r;
                let r_from_l;
                if primitive(left) && primitive(right) {
                    l_from_r = self.reflection_bind_primitive_type(right, left)?;
                    r_from_l = self.reflection_bind_primitive_type(left, right)?;
                } else {
                    l_from_r = self.type_assignable(right, left)?;
                    r_from_l = self.type_assignable(left, right)?;
                }
                if l_from_r == r_from_l {
                    0
                } else if l_from_r {
                    2
                } else {
                    1
                }
            };
            if result == 0 {
                return Ok(0);
            }
            left_better |= result == 1;
            right_better |= result == 2;
        }
        Ok(if left_better == right_better {
            0
        } else if left_better {
            1
        } else {
            2
        })
    }

    pub(crate) fn reflection_constructor_discovery(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        params: &[&str],
        result: &str,
    ) -> VmResult<Option<Value>> {
        if !e.signature.has_this {
            return Err(unsupported(e));
        }
        let many = e.name == "GetConstructors";
        let (flags, binder, types, modifiers) = match (many, params, result) {
            (true, [], "System.Reflection.ConstructorInfo[]") => {
                (20u32, Value::Null, Value::Null, Value::Null)
            }
            (true, ["System.Reflection.BindingFlags"], "System.Reflection.ConstructorInfo[]") => (
                args[1].as_i32()? as u32,
                Value::Null,
                Value::Null,
                Value::Null,
            ),
            (false, ["System.Type[]"], "System.Reflection.ConstructorInfo") => {
                (20, Value::Null, args[1].clone(), Value::Null)
            }
            (
                false,
                ["System.Reflection.BindingFlags", "System.Type[]"],
                "System.Reflection.ConstructorInfo",
            ) => (
                args[1].as_i32()? as u32,
                Value::Null,
                args[2].clone(),
                Value::Null,
            ),
            (
                false,
                ["System.Reflection.BindingFlags", "System.Reflection.Binder", "System.Type[]", "System.Reflection.ParameterModifier[]"],
                "System.Reflection.ConstructorInfo",
            ) => (
                args[1].as_i32()? as u32,
                args[2].clone(),
                args[3].clone(),
                args[4].clone(),
            ),
            (
                false,
                ["System.Reflection.BindingFlags", "System.Reflection.Binder", "System.Reflection.CallingConventions", "System.Type[]", "System.Reflection.ParameterModifier[]"],
                "System.Reflection.ConstructorInfo",
            ) => (
                args[1].as_i32()? as u32,
                args[2].clone(),
                args[4].clone(),
                args[5].clone(),
            ),
            _ => return Err(unsupported(e)),
        };
        // RuntimeType.GetConstructorImpl intentionally asks for Any and does
        // not use the explicit callConvention argument when gathering rows.
        let requested = if many {
            Vec::new()
        } else {
            if matches!(types, Value::Null) {
                return Err(null("types").into());
            }
            let values = self.array_elements(&types)?;
            let mut types = Vec::new();
            for value in values {
                if matches!(value, Value::Null) {
                    return Err(null("types").into());
                }
                types.push(self.reflected_type(&value)?);
            }
            types
        };
        let owner = self.reflected_type(&args[0])?;
        let context = self.reflection_type_context(&owner)?;
        let definitions = if owner.is_builtin() {
            // Recorded descriptors cover public constructors; otherwise the
            // installed core library's own rows describe them.
            let recorded = if flags & 32 != 0 {
                // Prefer the selected player's private rows. The standalone
                // catalog also records both enum-comparer constructors.
                self.corlib_reflection_members(&owner).or_else(|| {
                    if self.base_type_name(&owner).ok()?.as_str() == "System.Collections.Generic.EnumEqualityComparer`1" {
                        self.intrinsic_collection_members(&owner)
                    } else { None }
                })
            } else {
                self.initialization_reflection_members(&owner)
                    .or_else(|| self.bcl_reflection_members(&owner))
                    .or_else(|| self.intrinsic_collection_members(&owner))
            };
            let methods = recorded
                .or_else(|| self.corlib_reflection_members(&owner))
                .ok_or_else(|| Error::Unsupported("intrinsic constructor metadata is not recorded".into()))??;
            methods.iter().map(|method| self.reflection_method_definition(method))
                .collect::<Result<Vec<_>>>()?
        } else {
            let image = self.assembly(owner.assembly)?;
            image.type_def(owner.token)?.methods.iter()
                .map(|&token| image.method(token).cloned()).collect::<Result<Vec<_>>>()?
        };
        let mut candidates = Vec::new();
        for definition in definitions {
            let token = definition.token;
            if !matches!(definition.name.as_str(), ".ctor" | ".cctor") {
                continue;
            }
            let public = definition.flags & 7 == 6;
            let is_static = !definition.signature.has_this;
            if flags & if public { 16 } else { 32 } == 0
                || flags & if is_static { 8 } else { 4 } == 0
            {
                continue;
            }
            let parameters = definition
                .signature
                .params
                .iter()
                .map(|sig| self.resolve_sig(owner.assembly, sig, &context, &[]))
                .collect::<Result<Vec<_>>>()?;
            if !many
                && !self.reflection_constructor_candidate(
                    owner.assembly,
                    &definition,
                    &parameters,
                    &requested,
                    flags,
                )?
            {
                continue;
            }
            let value =
                self.ca_member_object("System.Reflection.ConstructorInfo", &owner, token)?;
            self.transient_roots.push(value.clone());
            candidates.push((value, parameters));
        }
        if many {
            let ty = self.builtin_type("System.Reflection.ConstructorInfo");
            return Ok(Some(Value::Object(self.make_array(
                ty,
                candidates.into_iter().map(|(value, _)| value).collect(),
            )?)));
        }
        if candidates.is_empty() {
            return Ok(Some(Value::Null));
        }
        if requested.is_empty() && candidates.len() == 1 && candidates[0].1.is_empty() {
            return Ok(Some(candidates.remove(0).0));
        }
        if flags & EXACT_BINDING as u32 == 0
            && !matches!(binder, Value::Null)
            && !self.reflection_is_sentinel(&binder, "System.DefaultBinder")?
        {
            let base = self.builtin_type("System.Reflection.MethodBase");
            let array_type = self.compound_type(base.clone(), CompoundTypeKind::Vector)?;
            let array = Value::Object(self.make_array(
                base.clone(),
                candidates.into_iter().map(|(value, _)| value).collect(),
            )?);
            self.transient_roots.push(array.clone());
            let flags_type = self.builtin_type("System.Reflection.BindingFlags");
            let type_type = self.builtin_type("System.Type");
            let type_array = self.compound_type(type_type, CompoundTypeKind::Vector)?;
            let modifier = self.builtin_type(MODIFIER);
            let modifier_array = self.compound_type(modifier, CompoundTypeKind::Vector)?;
            let value = self.reflection_private_callback(
                binder,
                "System.Reflection.Binder",
                "SelectMethod",
                vec![flags_type, array_type, type_array, modifier_array],
                base,
                &[Value::I32(flags as i32), array, types, modifiers],
            )?;
            if matches!(value, Value::Null) {
                return Ok(Some(value));
            }
            let method = self.reflection_member_method(&value)?;
            let definition = self.reflection_method_definition(&method)?;
            return Ok(Some(
                if matches!(definition.name.as_str(), ".ctor" | ".cctor") {
                    value
                } else {
                    Value::Null
                },
            ));
        }
        let mut matching = Vec::new();
        for (value, actual) in candidates {
            // DefaultBinder.ExactBinding deliberately skips zero-parameter
            // methods; the sole candidate shortcut above precedes this test.
            if flags & EXACT_BINDING as u32 != 0 && actual.is_empty() {
                continue;
            }
            if self.reflection_constructor_accepts(
                &actual,
                &requested,
                flags & EXACT_BINDING as u32 != 0,
            )? {
                matching.push((value, actual));
            }
        }
        if matching.is_empty() {
            return Ok(Some(Value::Null));
        }
        let mut best = 0;
        let mut ambiguous = false;
        for index in 1..matching.len() {
            match self.reflection_constructor_more_specific(
                &matching[best].1,
                &matching[index].1,
                &requested,
            )? {
                0 => ambiguous = true,
                2 => {
                    best = index;
                    ambiguous = false;
                }
                _ => {}
            }
        }
        if ambiguous {
            return Err(managed(
                "System.Reflection.AmbiguousMatchException",
                "ambiguous constructor overloads",
            )
            .into());
        }
        Ok(Some(matching.swap_remove(best).0))
    }

    pub(super) fn reflection_event_handler_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        params: &[&str],
        result: &str,
    ) -> VmResult<Option<Value>> {
        if !e.signature.has_this
            || params != ["System.Object", "System.Delegate"]
            || result != "System.Void"
        {
            return Err(unsupported(e));
        }
        let method = self.reflection_event_accessor(&args[0], e.name == "AddEventHandler")?;
        self.reflection_invoke(&method, &args[1], &[args[2].clone()], None)?;
        Ok(None)
    }
}
