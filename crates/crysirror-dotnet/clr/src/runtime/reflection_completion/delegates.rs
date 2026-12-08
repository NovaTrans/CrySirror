use super::*;

#[derive(Clone, Copy)]
enum Binding {
    Open,
    Flexible,
    Closed,
}

impl Runtime {
    pub(crate) fn intrinsic_delegate_definition(&self, token: u32) -> Option<Result<MethodDef>> {
        let &(name, token, flags, impl_flags, returned, parameters) =
            delegate_catalog::RECORDS.iter().find(|record| record.1 == token)?;
        Some((|| {
            let owner = *self.builtins.get(name)
                .ok_or_else(|| invalid("intrinsic delegate owner is not loaded"))?;
            let signature_type = |kind| -> Result<TypeSig> {
                match kind {
                    0 => Ok(TypeSig::Void), 1 => Ok(TypeSig::Bool), 2 => Ok(TypeSig::I4),
                    256..=272 => Ok(TypeSig::Var(kind - 256)),
                    _ => Err(invalid("intrinsic delegate signature record")),
                }
            };
            Ok(MethodDef {
                token, owner, flags, impl_flags, name: "Invoke".into(), body: None,
                signature: MethodSig {
                    has_this: true, explicit_this: false, generic_arity: 0,
                    params: parameters.iter().map(|&value| signature_type(value)).collect::<Result<_>>()?,
                    return_type: signature_type(returned)?, calling_convention: 0, sentinel: None,
                },
            })
        })())
    }

    pub(crate) fn intrinsic_delegate_invoke(&self, ty: &TypeHandle) -> Option<Result<MethodHandle>> {
        if !ty.is_builtin() { return None; }
        let name = self.base_type_name(ty).ok()?;
        let record = delegate_catalog::RECORDS.iter().find(|record| record.0 == name)?;
        Some(Ok(MethodHandle {
            assembly: usize::MAX, token: record.1,
            type_args: (ty.generic_args.clone()).into(), method_args: (Vec::new()).into(),
        }))
    }

    pub(super) fn reflection_dynamic_invoke(
        &mut self, e: &ExternalMethod, args: &[Value], parameters: &[&str], result: &str,
    ) -> VmResult<Option<Value>> {
        if !e.signature.has_this || parameters != ["System.Object[]"] || result != "System.Object" {
            return Err(unsupported(e));
        }
        let ty = self.value_type(&args[0])?;
        self.reflection_delegate_signature(&ty)?;
        let method = if let Some(method) = self.intrinsic_delegate_invoke(&ty) {
            method?
        } else {
            let definition = self.assembly(ty.assembly)?.type_def(ty.token)?;
            let token = definition.methods.iter().copied().find(|&token| {
                self.assembly(ty.assembly).and_then(|image| image.method(token))
                    .is_ok_and(|method| method.name == "Invoke" && method.signature.has_this)
            }).ok_or_else(|| invalid("delegate Invoke metadata is absent"))?;
            MethodHandle { assembly: ty.assembly, token, type_args: (ty.generic_args.clone()).into(), method_args: (Vec::new()).into() }
        };
        let (values, array) = if matches!(args[1], Value::Null) {
            (Vec::new(), None)
        } else {
            (self.array_elements(&args[1])?, Some(args[1].as_object()?))
        };
        self.reflection_invoke(&method, &args[0], &values, array).map(Some)
    }

    pub(super) fn reflection_delegate_signature(
        &mut self,
        ty: &TypeHandle,
    ) -> VmResult<(Vec<TypeHandle>, TypeHandle)> {
        let name = self.base_type_name(ty)?;
        if !self.delegate_type(ty)?
            || matches!(
                name.as_str(),
                "System.Delegate" | "System.MulticastDelegate"
            )
            || self.reflection_contains_generic_parameters(ty)?
        {
            return Err(argument("type must be a closed delegate type").into());
        }
        self.validate_constructed_type(ty)?;
        if ty.is_builtin() {
            let generic = &ty.generic_args;
            let (parameters, result) = if name == "System.Action"
                || matches!(
                    name.as_str(),
                    "System.Threading.ThreadStart" | "System.Action`0"
                ) {
                (vec![], TypeHandle::builtin(1))
            } else if name.starts_with("System.Action`") {
                (generic.to_vec(), TypeHandle::builtin(1))
            } else if name.starts_with("System.Func`") && !generic.is_empty() {
                (
                    generic[..generic.len() - 1].to_vec(),
                    generic.last().unwrap().clone(),
                )
            } else if name == "System.Predicate`1" && generic.len() == 1 {
                (generic.to_vec(), TypeHandle::builtin(2))
            } else if name == "System.Comparison`1" && generic.len() == 1 {
                (vec![generic[0].clone(); 2], TypeHandle::builtin(8))
            } else if name == "System.Converter`2" && generic.len() == 2 {
                (vec![generic[0].clone()], generic[1].clone())
            } else if matches!(
                name.as_str(),
                "System.Threading.ParameterizedThreadStart"
                    | "System.Threading.WaitCallback"
                    | "System.Threading.TimerCallback"
                    | "System.Threading.ContextCallback"
                    | "System.Threading.SendOrPostCallback"
            ) {
                (vec![TypeHandle::builtin(28)], TypeHandle::builtin(1))
            } else if name
                == "System.Runtime.CompilerServices.ConditionalWeakTable`2+CreateValueCallback"
                && generic.len() == 2
            {
                (vec![generic[0].clone()], generic[1].clone())
            } else {
                return Err(Error::Unsupported(format!(
                    "reflection delegate signature for {name}"
                ))
                .into());
            };
            return Ok((parameters, result));
        }
        let methods = self
            .assembly(ty.assembly)?
            .type_def(ty.token)?
            .methods
            .clone();
        let mut invoke = None;
        for token in methods {
            let definition = self.assembly(ty.assembly)?.method(token)?;
            if definition.name == "Invoke" && definition.signature.has_this {
                if invoke.is_some() {
                    return Err(argument("delegate has multiple Invoke methods").into());
                }
                invoke = Some(definition.signature.clone());
            }
        }
        let sig = invoke.ok_or_else(|| argument("delegate has no Invoke method"))?;
        if sig.generic_arity != 0 || sig.calling_convention != 0 || sig.sentinel.is_some() {
            return Err(argument("invalid delegate Invoke signature").into());
        }
        let parameters = sig
            .params
            .iter()
            .map(|s| self.resolve_sig(ty.assembly, s, &ty.generic_args, &[]))
            .collect::<Result<Vec<_>>>()?;
        let result = self.resolve_sig(ty.assembly, &sig.return_type, &ty.generic_args, &[])?;
        Ok((parameters, result))
    }

    fn reflection_delegate_location(
        &mut self,
        source: &TypeHandle,
        target: &TypeHandle,
        relaxed: bool,
    ) -> Result<bool> {
        if source == target {
            return Ok(true);
        }
        if self
            .compound_elements
            .get(source)
            .is_some_and(|(_, k)| matches!(k, CompoundTypeKind::ByRef | CompoundTypeKind::Pointer))
            || self.compound_elements.get(target).is_some_and(|(_, k)| {
                matches!(k, CompoundTypeKind::ByRef | CompoundTypeKind::Pointer)
            })
        {
            return Ok(false);
        }
        if !relaxed || self.is_value_type(source)? || self.is_value_type(target)? {
            return Ok(false);
        }
        self.type_assignable(source, target)
    }

    fn reflection_bind_delegate(
        &mut self,
        delegate: &TypeHandle,
        method: &MethodHandle,
        first: &Value,
        binding: Binding,
        relaxed: bool,
    ) -> VmResult<Option<Value>> {
        let delegate_name = self.base_type_name(delegate)?;
        if !self.delegate_type(delegate)?
            || matches!(
                delegate_name.as_str(),
                "System.Delegate" | "System.MulticastDelegate"
            )
        {
            return Err(argument("type must be a delegate type").into());
        }
        if self.reflection_contains_generic_parameters(delegate)? {
            return Ok(None);
        }
        let (parameters, result) = self.reflection_delegate_signature(delegate)?;
        let definition = self.reflection_method_definition(method)?;
        let sig = &definition.signature;
        let owner = self.reflection_method_owner(method, &definition);
        if sig.generic_arity as usize != method.method_args.len()
            || self.reflection_contains_generic_parameters(&owner)?
        {
            return Err(argument("cannot bind a method with unbound generic parameters").into());
        }
        if matches!(definition.name.as_str(), ".ctor" | ".cctor")
            || sig.calling_convention != 0
            || sig.sentinel.is_some()
        {
            return Ok(None);
        }
        for generic_argument in &method.method_args {
            if self.reflection_contains_generic_parameters(generic_argument)? {
                return Err(
                    argument("cannot bind a method with unbound generic parameters").into(),
                );
            }
        }
        let method_params = sig
            .params
            .iter()
            .map(|s| self.resolve_sig(method.assembly, s, &method.type_args, &method.method_args))
            .collect::<Result<Vec<_>>>()?;
        let method_result = self.resolve_sig(
            method.assembly,
            &sig.return_type,
            &method.type_args,
            &method.method_args,
        )?;
        if !self.reflection_delegate_location(&method_result, &result, relaxed)? {
            return Ok(None);
        }
        let total = method_params.len() + usize::from(sig.has_this);
        let open = !matches!(binding, Binding::Closed)
            && matches!(first, Value::Null)
            && parameters.len() == total;
        let closed = !matches!(binding, Binding::Open) && parameters.len() + 1 == total;
        if !open && !closed {
            return Ok(None);
        }
        let mut expected = method_params;
        if sig.has_this {
            let receiver = if self.is_value_type(&owner)? && open {
                self.compound_type(owner.clone(), CompoundTypeKind::ByRef)?
            } else {
                owner.clone()
            };
            expected.insert(0, receiver);
        }
        if closed {
            let first_type = expected.remove(0);
            if sig.has_this {
                if self.is_value_type(&owner)? && matches!(first, Value::Null) {
                    return Ok(None);
                }
                if !matches!(first, Value::Null) && !self.assignable(first, &owner)? {
                    return Ok(None);
                }
            } else {
                // A closed static delegate stores its first argument in the
                // object target slot; CLR cannot unbox that slot as a value.
                if self.is_value_type(&first_type)?
                    || self
                        .compound_elements
                        .get(&first_type)
                        .is_some_and(|(_, k)| {
                            matches!(k, CompoundTypeKind::ByRef | CompoundTypeKind::Pointer)
                        })
                    || !self.assignable(first, &first_type)?
                {
                    return Ok(None);
                }
            }
        }
        for (source, target) in parameters.iter().zip(&expected) {
            if !self.reflection_delegate_location(source, target, relaxed)? {
                return Ok(None);
            }
        }
        let mut bound = method.clone();
        if closed && sig.has_this && definition.flags & 0x40 != 0 && !matches!(first, Value::Null) {
            let call = self.reflection_call_target(method, &definition);
            if let CallTarget::Managed(actual) = self.virtual_target(call, first)? {
                bound = actual;
            }
        }
        let value = self.heap.allocate(ObjectData::Delegate {
            ty: delegate.clone(),
            invocations: vec![DelegateTarget {
                method: bound,
                target: if closed { first.clone() } else { Value::Null },
            }],
        })?;
        Ok(Some(Value::Object(value)))
    }

    fn reflection_delegate_named(
        &mut self,
        delegate: &TypeHandle,
        owner: &TypeHandle,
        first: &Value,
        name: &str,
        ignore_case: bool,
        is_static: bool,
    ) -> VmResult<Option<Value>> {
        if self.delegate_type(delegate)? && self.reflection_contains_generic_parameters(delegate)? {
            return Ok(None);
        }
        self.reflection_delegate_signature(delegate)?;
        if self.reflection_contains_generic_parameters(owner)? {
            return Err(argument("target type must be closed").into());
        }
        let mut current = Some(owner.clone());
        let mut visited = HashSet::default();
        while let Some(owner) = current {
            if !visited.insert(owner.clone()) || visited.len() > 128 {
                return Err(Error::TypeLoad("cyclic delegate method hierarchy".into()).into());
            }
            if owner.is_builtin() {
                break;
            }
            let definition = self
                .assembly(owner.assembly)?
                .type_def(owner.token)?
                .clone();
            for token in definition.methods {
                let method_def = self.assembly(owner.assembly)?.method(token)?.clone();
                let matches = if ignore_case {
                    if !name.is_ascii() || !method_def.name.is_ascii() {
                        return Err(Error::Unsupported(
                            "reflection name binding requires invariant Unicode member-name casing"
                                .into(),
                        )
                        .into());
                    }
                    method_def.name.eq_ignore_ascii_case(name)
                } else {
                    method_def.name == name
                };
                if !matches
                    || method_def.signature.has_this == is_static
                    || method_def.signature.generic_arity != 0
                {
                    continue;
                }
                let method = MethodHandle {
                    assembly: owner.assembly,
                    token,
                    type_args: (owner.generic_args.clone()).into(),
                    method_args: (vec![]).into(),
                };
                if let Some(value) = self.reflection_bind_delegate(
                    delegate,
                    &method,
                    first,
                    if is_static {
                        Binding::Open
                    } else {
                        Binding::Closed
                    },
                    false,
                )? {
                    return Ok(Some(value));
                }
            }
            current = match definition.extends {
                Some(base) => {
                    Some(self.resolve_type(owner.assembly, base, &owner.generic_args, &[])?)
                }
                None => None,
            };
        }
        Ok(None)
    }

    pub(super) fn reflection_create_delegate(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        owner: &str,
        params: &[&str],
        result: &str,
    ) -> VmResult<Option<Value>> {
        let mut throw_failure = true;
        let value = if owner == "System.Reflection.MethodInfo" {
            if !e.signature.has_this {
                return Err(unsupported(e));
            }
            let method = self.reflection_member_method(&args[0])?;
            let (delegate, first, binding) = if e.signature.generic_arity == 1 {
                if e.method_args.len() != 1
                    || self.resolve_sig(
                        e.assembly,
                        &e.signature.return_type,
                        &[],
                        &e.method_args,
                    )? != e.method_args[0]
                {
                    return Err(unsupported(e));
                }
                match params {
                    [] => (e.method_args[0].clone(), Value::Null, Binding::Open),
                    ["System.Object"] => {
                        (e.method_args[0].clone(), args[1].clone(), Binding::Flexible)
                    }
                    _ => return Err(unsupported(e)),
                }
            } else {
                if result != "System.Delegate" {
                    return Err(unsupported(e));
                }
                match params {
                    ["System.Type"] => {
                        if matches!(args[1], Value::Null) {
                            return Err(null("delegateType").into());
                        }
                        (self.reflected_type(&args[1])?, Value::Null, Binding::Open)
                    }
                    ["System.Type", "System.Object"] => {
                        if matches!(args[1], Value::Null) {
                            return Err(null("delegateType").into());
                        }
                        (
                            self.reflected_type(&args[1])?,
                            args[2].clone(),
                            Binding::Flexible,
                        )
                    }
                    _ => return Err(unsupported(e)),
                }
            };
            self.reflection_bind_delegate(&delegate, &method, &first, binding, true)?
        } else {
            if e.signature.has_this
                || result != "System.Delegate"
                || params.first() != Some(&"System.Type")
            {
                return Err(unsupported(e));
            }
            let recognized = matches!(
                params,
                ["System.Type", "System.Reflection.MethodInfo"]
                    | [
                        "System.Type",
                        "System.Reflection.MethodInfo",
                        "System.Boolean"
                    ]
                    | [
                        "System.Type",
                        "System.Object",
                        "System.Reflection.MethodInfo"
                    ]
                    | [
                        "System.Type",
                        "System.Object",
                        "System.Reflection.MethodInfo",
                        "System.Boolean"
                    ]
                    | ["System.Type", "System.Object", "System.String"]
                    | [
                        "System.Type",
                        "System.Object",
                        "System.String",
                        "System.Boolean"
                    ]
                    | [
                        "System.Type",
                        "System.Object",
                        "System.String",
                        "System.Boolean",
                        "System.Boolean"
                    ]
                    | ["System.Type", "System.Type", "System.String"]
                    | [
                        "System.Type",
                        "System.Type",
                        "System.String",
                        "System.Boolean"
                    ]
                    | [
                        "System.Type",
                        "System.Type",
                        "System.String",
                        "System.Boolean",
                        "System.Boolean"
                    ]
            );
            if !recognized {
                return Err(unsupported(e));
            }
            if matches!(args[0], Value::Null) {
                return Err(null("type").into());
            }
            let delegate = self.reflected_type(&args[0])?;
            if params[1] == "System.Reflection.MethodInfo" {
                if matches!(args[1], Value::Null) {
                    return Err(null("method").into());
                }
                if params.len() == 3 {
                    throw_failure = args[2].as_i32()? != 0;
                }
                let method = self.reflection_member_method(&args[1])?;
                self.reflection_bind_delegate(
                    &delegate,
                    &method,
                    &Value::Null,
                    Binding::Open,
                    true,
                )?
            } else if params[2] == "System.Reflection.MethodInfo" {
                if matches!(args[2], Value::Null) {
                    return Err(null("method").into());
                }
                if params.len() == 4 {
                    throw_failure = args[3].as_i32()? != 0;
                }
                let method = self.reflection_member_method(&args[2])?;
                self.reflection_bind_delegate(
                    &delegate,
                    &method,
                    &args[1],
                    Binding::Flexible,
                    true,
                )?
            } else {
                if matches!(args[1], Value::Null) {
                    return Err(null("target").into());
                }
                if matches!(args[2], Value::Null) {
                    return Err(null("method").into());
                }
                let ignore_case = params.len() >= 4 && args[3].as_i32()? != 0;
                if params.len() == 5 {
                    throw_failure = args[4].as_i32()? != 0;
                }
                let is_static = params[1] == "System.Type";
                let target = if is_static {
                    self.reflected_type(&args[1])?
                } else {
                    self.value_type(&args[1])?
                };
                let units = self.string_value(&args[2])?;
                let name = String::from_utf16(&units)
                    .map_err(|_| argument("method name is not valid Unicode"))?;
                self.reflection_delegate_named(
                    &delegate,
                    &target,
                    if is_static { &Value::Null } else { &args[1] },
                    &name,
                    ignore_case,
                    is_static,
                )?
            }
        };
        match value { Some(value) => Ok(Some(value)), None if !throw_failure => Ok(Some(Value::Null)), None => Err(argument("cannot bind to the target method because its signature is not compatible with the delegate type").into()) }
    }

    /// Both ordinary delegate calls and Task callbacks use this same binding
    /// preparation. Closed-over-null delegates are distinguished by arity,
    /// keeping the original Method/Target identities and multicast equality.
    pub(crate) fn reflection_delegate_target(
        &mut self,
        invocation: &DelegateTarget,
        arguments: &[Value],
    ) -> VmResult<(CallTarget, Vec<Value>)> {
        if let Some(result) = self.emitted_delegate_target(invocation, arguments) {
            return result;
        }
        if let Some(result) = self.expression_delegate_target(invocation, arguments) {
            return result;
        }
        if let Some(result) = self.native_function_delegate_target(invocation, arguments) {
            return result;
        }
        let mut call =
            if invocation.method.assembly == usize::MAX && invocation.method.token >> 24 == 6 {
                let definition = self.reflection_method_definition(&invocation.method)?;
                self.reflection_call_target(&invocation.method, &definition)
            } else if invocation.method.token >> 24 == 6 {
                CallTarget::Managed(invocation.method.clone())
            } else {
                self.resolve_method(
                    invocation.method.assembly,
                    invocation.method.token,
                    &invocation.method.type_args,
                    &invocation.method.method_args,
                )?
            };
        let signature = self.target_signature(&call)?;
        let required = signature.params.len() + usize::from(signature.has_this);
        let closed = !matches!(invocation.target, Value::Null) || arguments.len() + 1 == required;
        let mut values = Vec::new();
        if closed {
            values.push(invocation.target.clone());
        }
        values.extend_from_slice(arguments);
        if values.len() != required {
            return Err(argument("delegate target signature mismatch").into());
        }
        if signature.has_this {
            let receiver = values[0].clone();
            if !closed {
                call = self.virtual_target(call, &receiver)?;
            }
            let owner = self.target_owner(&call)?;
            if self.is_value_type(&owner)? {
                if let Value::Object(object) = receiver {
                    if matches!(self.heap.get(object)?, ObjectData::Boxed { ty, .. } if ty == &owner)
                    {
                        values[0] = Value::ByRef(ManagedByRef::Boxed(object));
                    }
                }
            }
        }
        Ok((call, values))
    }
}
