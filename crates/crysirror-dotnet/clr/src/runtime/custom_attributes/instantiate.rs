use super::*;

#[derive(Clone, Copy)]
struct Usage {
    inherited: bool,
    multiple: bool,
}

fn construction_decode_error(error: Error) -> Error {
    match error {
        Error::BadImage(message) if message == "negative custom attribute array length" => managed(
            "System.OverflowException",
            "Arithmetic operation resulted in an overflow.",
        ),
        error => decode_error(error),
    }
}

impl Runtime {
    fn ca_base(&mut self, ty: &TypeHandle) -> Result<Option<TypeHandle>> {
        if ty.is_builtin() {
            let name = self.base_type_name(ty)?;
            return Ok(parent(&name).map(|p| self.builtin_type(p)));
        }
        let definition = self.assembly(ty.assembly)?.type_def(ty.token)?.clone();
        let context = self.reflection_type_context(ty)?;
        definition
            .extends
            .map(|token| self.resolve_type(ty.assembly, token, &context, &[]))
            .transpose()
    }

    fn ca_usage(&mut self, ty: &TypeHandle) -> Result<Usage> {
        if ty.is_builtin() {
            let name = self.base_type_name(ty)?;
            if !intrinsic::known_attribute(&name) {
                return Err(Error::Unsupported(format!(
                    "AttributeUsage metadata for intrinsic {name}"
                )));
            }
            return Ok(Usage {
                inherited: matches!(
                    name.as_str(),
                    USAGE
                        | "System.CLSCompliantAttribute"
                        | "System.ParamArrayAttribute"
                        | "System.Reflection.DefaultMemberAttribute"
                        | "System.Runtime.CompilerServices.CompilerGeneratedAttribute"
                        | "System.Runtime.CompilerServices.ExtensionAttribute"
                        | "System.Runtime.CompilerServices.IsByRefLikeAttribute"
                        | "System.Runtime.CompilerServices.ReferenceAssemblyAttribute"
                ),
                multiple: name == "System.Reflection.AssemblyMetadataAttribute",
            });
        }
        let records = self
            .assembly(ty.assembly)?
            .custom_attributes
            .iter()
            .filter(|a| a.parent == ty.token)
            .cloned()
            .collect::<Vec<_>>();
        let mut found = None;
        for record in records {
            let ctor = self.ca_constructor(ty.assembly, record.constructor)?;
            if self.base_type_name(&ctor.owner)? != USAGE {
                continue;
            }
            if found.is_some() {
                return Err(managed(
                    "System.FormatException",
                    "multiple AttributeUsage attributes",
                ));
            }
            let decoded = self.ca_decode(ty.assembly, &record, &ctor)?;
            let mut usage = Usage {
                inherited: true,
                multiple: false,
            };
            for argument in decoded.named_arguments {
                let AttributeValueData::Scalar(Constant::Bool(value)) = argument.value.value else {
                    return Err(format_error("invalid AttributeUsage named value"));
                };
                match argument.name.as_str() {
                    "Inherited" => usage.inherited = value,
                    "AllowMultiple" => usage.multiple = value,
                    _ => return Err(format_error("invalid AttributeUsage named member")),
                }
            }
            found = Some(usage);
        }
        Ok(found.unwrap_or(Usage {
            inherited: true,
            multiple: false,
        }))
    }

    pub(super) fn ca_filter_matches(
        &mut self,
        actual: &TypeHandle,
        filter: &TypeHandle,
    ) -> Result<bool> {
        if self.type_assignable(actual, filter)? {
            return Ok(true);
        }
        if !filter.generic_args.is_empty() || self.reflection_generic_arity(filter)? == 0 {
            return Ok(false);
        }
        let mut current = Some(actual.clone());
        let mut visited = HashSet::default();
        while let Some(ty) = current {
            if !visited.insert(ty.clone()) || visited.len() > 128 {
                return Err(format_error("cyclic attribute hierarchy"));
            }
            if ty.assembly == filter.assembly && ty.token == filter.token {
                return Ok(true);
            }
            current = self.ca_base(&ty)?;
        }
        Ok(false)
    }

    fn ca_method_parent(&mut self, method: &MethodHandle) -> Result<Option<MethodHandle>> {
        // Intrinsic declarations have no managed base slot chain to inherit from.
        if method.assembly == usize::MAX {
            return Ok(None);
        }
        let definition = self.reflection_method_definition(method)?;
        if definition.flags & 0x40 == 0
            || definition.flags & 0x10 != 0
            || definition.name == ".ctor"
        {
            return Ok(None);
        }
        let owner = self.reflection_method_owner(method, &definition);
        // MethodImpl can override a base slot with a differently named body.
        let explicit = self
            .assembly(method.assembly)?
            .method_impls
            .iter()
            .filter(|m| m.class == owner.token && m.body == method.token)
            .cloned()
            .collect::<Vec<_>>();
        for row in explicit {
            if let CallTarget::Managed(mut base) = self.resolve_method(
                method.assembly,
                row.declaration,
                &method.type_args,
                &method.method_args,
            )? {
                let base_definition = self.assembly(base.assembly)?.method(base.token)?.clone();
                let base_owner = TypeHandle {
                    assembly: base.assembly,
                    token: base_definition.owner,
                    generic_args: (base.type_args.clone()).into(),
                };
                if self
                    .assembly(base.assembly)?
                    .type_def(base_owner.token)?
                    .flags
                    & 0x20
                    == 0
                    && base_owner != owner
                {
                    base.method_args = method.method_args.clone();
                    return Ok(Some(base));
                }
            }
        }
        if definition.flags & 0x100 != 0 {
            return Ok(None);
        }
        let (tc, mc) = self.reflection_method_context(method)?;
        let parameters = definition
            .signature
            .params
            .iter()
            .map(|s| self.resolve_sig(method.assembly, s, &tc, &mc))
            .collect::<Result<Vec<_>>>()?;
        let mut current = self.ca_base(&owner)?;
        let mut visited = HashSet::default();
        while let Some(ty) = current {
            if ty.is_builtin() {
                return Ok(None);
            }
            if visited.len() >= 128 || !visited.insert(ty.clone()) {
                return Err(format_error("cyclic method inheritance"));
            }
            let methods = self
                .assembly(ty.assembly)?
                .type_def(ty.token)?
                .methods
                .clone();
            for token in methods {
                let candidate = self.assembly(ty.assembly)?.method(token)?.clone();
                if candidate.name != definition.name
                    || candidate.flags & 0x40 == 0
                    || candidate.flags & 0x10 != 0
                    || candidate.signature.generic_arity != definition.signature.generic_arity
                    || candidate.signature.params.len() != parameters.len()
                {
                    continue;
                }
                let handle = MethodHandle {
                    assembly: ty.assembly,
                    token,
                    type_args: (ty.generic_args.clone()).into(),
                    method_args: method.method_args.clone(),
                };
                let (bt, bm) = self.reflection_method_context(&handle)?;
                let values = candidate
                    .signature
                    .params
                    .iter()
                    .map(|s| self.resolve_sig(ty.assembly, s, &bt, &bm))
                    .collect::<Result<Vec<_>>>()?;
                if values == parameters {
                    return Ok(Some(handle));
                }
            }
            current = self.ca_base(&ty)?;
        }
        Ok(None)
    }

    fn ca_parent_target(
        &mut self,
        target: &AttributeTarget,
        extended: bool,
    ) -> Result<Option<AttributeTarget>> {
        if let Some(sequence) = target.sequence {
            if !extended {
                return Ok(None);
            }
            let Some(method) = &target.method else {
                return Ok(None);
            };
            let Some(base) = self.ca_method_parent(method)? else {
                return Ok(None);
            };
            let definition = self.assembly(base.assembly)?.method(base.token)?.clone();
            let owner = self.reflection_method_owner(&base, &definition);
            let token = self
                .assembly(base.assembly)?
                .params
                .iter()
                .find(|p| p.method == base.token && p.sequence == sequence)
                .map(|p| p.token)
                .unwrap_or(0);
            return Ok(Some(AttributeTarget {
                assembly: base.assembly,
                token,
                owner: Some(owner),
                method: Some(base),
                sequence: Some(sequence),
            }));
        }
        match target.token >> 24 {
            2 => {
                let Some(owner) = &target.owner else {
                    return Ok(None);
                };
                Ok(self.ca_base(owner)?.map(|ty| AttributeTarget {
                    assembly: ty.assembly,
                    token: ty.token,
                    owner: Some(ty),
                    method: None,
                    sequence: None,
                }))
            }
            6 => {
                let method = target.method.clone().unwrap_or(MethodHandle {
                    assembly: target.assembly,
                    token: target.token,
                    type_args: (target
                        .owner
                        .as_ref()
                        .map(|t| t.generic_args.clone())
                        .unwrap_or_default()).into(),
                    method_args: (vec![]).into(),
                });
                let Some(base) = self.ca_method_parent(&method)? else {
                    return Ok(None);
                };
                let definition = self.assembly(base.assembly)?.method(base.token)?.clone();
                let owner = self.reflection_method_owner(&base, &definition);
                Ok(Some(AttributeTarget {
                    assembly: base.assembly,
                    token: base.token,
                    owner: Some(owner),
                    method: Some(base),
                    sequence: None,
                }))
            }
            20 | 23 if extended => {
                let event = target.token >> 24 == 20;
                let accessor = if event {
                    let d = self.assembly(target.assembly)?.event(target.token)?;
                    d.add.or(d.remove)
                } else {
                    let d = self.assembly(target.assembly)?.property(target.token)?;
                    d.getter.or(d.setter)
                };
                let Some(token) = accessor else {
                    return Ok(None);
                };
                let method = MethodHandle {
                    assembly: target.assembly,
                    token,
                    type_args: (target
                        .owner
                        .as_ref()
                        .map(|t| t.generic_args.clone())
                        .unwrap_or_default()).into(),
                    method_args: (vec![]).into(),
                };
                let Some(base) = self.ca_method_parent(&method)? else {
                    return Ok(None);
                };
                let definition = self.assembly(base.assembly)?.method(base.token)?.clone();
                let owner = self.reflection_method_owner(&base, &definition);
                let token = if event {
                    self.assembly(base.assembly)?
                        .events
                        .iter()
                        .find(|e| {
                            e.owner == owner.token
                                && (e.add == Some(base.token) || e.remove == Some(base.token))
                        })
                        .map(|e| e.token)
                } else {
                    self.assembly(base.assembly)?
                        .properties
                        .iter()
                        .find(|p| {
                            p.owner == owner.token
                                && (p.getter == Some(base.token) || p.setter == Some(base.token))
                        })
                        .map(|p| p.token)
                };
                Ok(token.map(|token| AttributeTarget {
                    assembly: base.assembly,
                    token,
                    owner: Some(owner),
                    method: None,
                    sequence: None,
                }))
            }
            _ => Ok(None),
        }
    }

    fn ca_named_failure(&mut self, error: Trap) -> Trap {
        match self.normalize_trap(error) {
            Trap::Exception(inner) => {
                let ty = self.builtin_type("System.Reflection.CustomAttributeFormatException");
                match self.heap.allocate(ObjectData::Exception {
                    ty,
                    message: "Invalid custom attribute named argument.".into(),
                    inner: Some(inner),
                    stack_trace: vec![],
                }) {
                    Ok(object) => Trap::Exception(object),
                    Err(error) => Trap::Error(error),
                }
            }
            error => error,
        }
    }

    fn ca_write_named(
        &mut self,
        object: &Value,
        ctor: &AttributeConstructor,
        argument: &NamedAttributeArgument,
        assembly: usize,
    ) -> VmResult<()> {
        let member = self.ca_find_named(&ctor.owner, argument, false)?;
        let value = self.ca_argument_value(assembly, &argument.value)?;
        self.transient_roots.push(value.clone());
        match member {
            NamedMember::Field(field, ty) => {
                // reflection_set_field_value is the storage helper: its caller
                // has already performed the public SetValue conversion.
                let value = if ty == TypeHandle::builtin(28)
                    && argument.value.ty != AttributeType::Object
                {
                    let actual = self.ca_value_type(assembly, &argument.value.ty)?;
                    self.box_for_type(value, &actual)?
                } else {
                    value
                };
                self.transient_roots.push(value.clone());
                self.reflection_set_field_value(&field, object, value)
            }
            NamedMember::Property(owner, token, ty) => {
                let definition = self.assembly(owner.assembly)?.property(token)?.clone();
                let setter = definition
                    .setter
                    .ok_or_else(|| format_error("attribute property has no setter"))?;
                let method = self.assembly(owner.assembly)?.method(setter)?;
                if method.flags & 7 != 6 {
                    return Ok(());
                }
                let method = MethodHandle {
                    assembly: owner.assembly,
                    token: setter,
                    type_args: (owner.generic_args.clone()).into(),
                    method_args: (vec![]).into(),
                };
                let boxed = self.box_for_type(value, &ty)?;
                self.transient_roots.push(boxed.clone());
                self.reflection_invoke(&method, object, &[boxed], None)?;
                Ok(())
            }
            NamedMember::Intrinsic(owner, name, _, _) => {
                let owner_name = self.base_type_name(&owner)?;
                let properties = intrinsic::properties(&owner_name);
                let index = properties
                    .iter()
                    .position(|(n, _, _, _)| *n == name)
                    .ok_or_else(|| format_error("unknown intrinsic named argument"))?;
                self.ca_put(object, INTRINSIC_FIRST + index as u32, value)?;
                Ok(())
            }
        }
    }

    pub(super) fn ca_construct(
        &mut self,
        assembly: usize,
        attribute: &CustomAttribute,
        ctor: &AttributeConstructor,
    ) -> VmResult<Value> {
        let mark = self.transient_roots.len();
        let result = (|| {
            if !ctor.owner.is_builtin()
                && self
                    .assembly(ctor.owner.assembly)?
                    .type_def(ctor.owner.token)?
                    .flags
                    & 0x80
                    != 0
            {
                return Err(managed(
                    "System.MemberAccessException",
                    "cannot construct an abstract attribute",
                )
                .into());
            }
            let mut prefix = None;
            let mut arguments = Vec::new();
            if !ctor.shapes.is_empty() {
                let parsed = crate::metadata::decode_attribute_constructor(
                    &attribute.value,
                    &ctor.shapes,
                    |name| {
                        let ty = self.ca_resolve_serialized(assembly, name)?;
                        self.ca_shape(&ty)
                    },
                )
                .map_err(construction_decode_error)?;
                if parsed.named_count == 0 && parsed.named_offset != attribute.value.len() {
                    return Err(format_error("trailing data before attribute constructor").into());
                }
                for argument in &parsed.arguments {
                    let value = self.ca_argument_value(assembly, argument)?;
                    self.transient_roots.push(value.clone());
                    arguments.push(value);
                }
                prefix = Some(parsed);
            }
            self.ensure_initialized(&ctor.owner)?;
            let object = Value::Object(self.new_object(&ctor.owner)?);
            self.transient_roots.push(object.clone());
            let mut call_args = vec![object.clone()];
            call_args.extend(arguments);
            // The CLR does not wrap attribute-constructor exceptions.
            self.invoke_target(ctor.target.clone(), call_args)?;
            let parsed = match prefix {
                Some(parsed) => parsed,
                None => crate::metadata::decode_attribute_constructor(
                    &attribute.value,
                    &ctor.shapes,
                    |name| {
                        let ty = self.ca_resolve_serialized(assembly, name)?;
                        self.ca_shape(&ty)
                    },
                )
                .map_err(decode_error)?,
            };
            let mut position = parsed.named_offset;
            let named_count = if ctor.shapes.is_empty() {
                (parsed.named_count as i16).max(0) as u16
            } else {
                parsed.named_count
            };
            for _ in 0..named_count {
                let (argument, next) =
                    crate::metadata::decode_attribute_named(&attribute.value, position, |name| {
                        let ty = self.ca_resolve_serialized(assembly, name)?;
                        self.ca_shape(&ty)
                    })
                    .map_err(construction_decode_error)?;
                position = next;
                if let Err(error) = self.ca_write_named(&object, ctor, &argument, assembly) {
                    return Err(self.ca_named_failure(error));
                }
            }
            if position != attribute.value.len() {
                return Err(format_error("trailing custom attribute data").into());
            }
            Ok(object)
        })();
        self.transient_roots.truncate(mark);
        result
    }

    fn ca_visible(
        &mut self,
        ctor: &AttributeConstructor,
        target: &AttributeTarget,
    ) -> Result<bool> {
        let CallTarget::Managed(method) = &ctor.target else {
            return Ok(true);
        };
        let definition = self.assembly(method.assembly)?.method(method.token)?;
        let access = definition.flags & 7;
        if access == 6 {
            return Ok(true);
        }
        if matches!(access, 3 | 5) && method.assembly == target.assembly {
            return Ok(true);
        }
        if matches!(access, 1 | 2 | 4 | 5) {
            if let Some(decorated) = &target.owner {
                if decorated == &ctor.owner {
                    return Ok(true);
                }
                if matches!(access, 2 | 4 | 5)
                    && self.type_assignable(decorated, &ctor.owner)?
                    && (access != 2 || method.assembly == target.assembly)
                {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    fn ca_collect(
        &mut self,
        target: AttributeTarget,
        filter: TypeHandle,
        inherit: bool,
        extended: bool,
        data: bool,
        defined: bool,
    ) -> VmResult<Vec<Value>> {
        let mark = self.transient_roots.len();
        let result = (|| {
            let mut values = Vec::new();
            let mut seen_types = HashSet::default();
            let mut visited = HashSet::default();
            let mut current = Some(target.clone());
            let mut level = 0;
            let pseudo = self.ca_pseudo(&target, &filter, data, defined)?;
            self.transient_roots.extend_from_slice(&pseudo);
            let pseudo_first = data || inherit && matches!(target.token >> 24, 2 | 6);
            if pseudo_first {
                for value in &pseudo {
                    self.transient_roots.push(value.clone());
                    values.push(value.clone());
                }
            }
            while let Some(element) = current {
                if !visited.insert(element.clone()) || visited.len() > 128 {
                    return Err(format_error("cyclic custom attribute inheritance").into());
                }
                let records = if element.assembly == usize::MAX || element.token == 0 {
                    vec![]
                } else {
                    self.assembly(element.assembly)?
                        .custom_attributes
                        .iter()
                        .filter(|a| a.parent == element.token)
                        .cloned()
                        .collect::<Vec<_>>()
                };
                let prior = seen_types.clone();
                for attribute in records {
                    self.ca_work()?;
                    // A typed query must ignore unrelated attributes before
                    // decoding their constructor parameter kinds or values.
                    // Roslyn's DebuggableAttribute, for example, must not stop
                    // a TargetFrameworkAttribute-only assembly query.
                    let owner = match self.resolve_method(element.assembly, attribute.constructor, &[], &[])? {
                        CallTarget::Managed(method) => TypeHandle {
                            assembly: method.assembly,
                            token: self.assembly(method.assembly)?.method(method.token)?.owner,
                            generic_args: (method.type_args).into(),
                        },
                        CallTarget::External(external) => external.owner.clone(),
                    };
                    if !self.ca_filter_matches(&owner, &filter)? {
                        continue;
                    }
                    let ctor = self.ca_constructor(element.assembly, attribute.constructor)?;
                    if !data && !self.ca_visible(&ctor, &element)? {
                        continue;
                    }
                    if level > 0 {
                        let usage = self.ca_usage(&ctor.owner)?;
                        if !usage.inherited || !usage.multiple && prior.contains(&ctor.owner) {
                            continue;
                        }
                    }
                    if defined {
                        return Ok(vec![Value::I32(1)]);
                    }
                    let value = if data {
                        self.ca_data_object(element.assembly, &attribute)?
                    } else {
                        self.ca_construct(element.assembly, &attribute, &ctor)?
                    };
                    self.transient_roots.push(value.clone());
                    values.push(value);
                    seen_types.insert(ctor.owner);
                }
                if !inherit || data {
                    break;
                }
                current = self.ca_parent_target(&element, extended)?;
                level += 1;
            }
            if !pseudo_first {
                for value in pseudo {
                    self.transient_roots.push(value.clone());
                    values.push(value);
                }
            }
            Ok(values)
        })();
        self.transient_roots.truncate(mark);
        result
    }

    pub(super) fn ca_query_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        owner: &str,
    ) -> VmResult<Option<Value>> {
        let static_api = owner == ATTRIBUTE
            || owner == "System.Reflection.CustomAttributeExtensions"
            || owner == CAD;
        let data = owner == CAD
            || matches!(
                e.name.as_str(),
                "GetCustomAttributesData" | "get_CustomAttributes"
            );
        let defined = e.name == "IsDefined";
        let single = e.name == "GetCustomAttribute";
        if owner == "System.Reflection.ICustomAttributeProvider" && (data || single) {
            return Err(unsupported(e));
        }
        if !matches!(
            e.name.as_str(),
            "GetCustomAttributes"
                | "GetCustomAttribute"
                | "GetCustomAttributesData"
                | "get_CustomAttributes"
                | "IsDefined"
        ) {
            return Err(unsupported(e));
        }
        let boolean = TypeHandle::builtin(2);
        let object = TypeHandle::builtin(28);
        let type_type = self.builtin_type("System.Type");
        let attribute_type = self.builtin_type(ATTRIBUTE);
        let data_type = self.builtin_type(CAD);
        let generic = e.signature.generic_arity as usize;
        if generic > 1
            || generic == 1
                && (owner != "System.Reflection.CustomAttributeExtensions" || defined || data)
        {
            return Err(unsupported(e));
        }
        let parameters = e
            .signature
            .params
            .iter()
            .map(|p| self.resolve_sig(e.assembly, p, &[], &e.method_args))
            .collect::<Result<Vec<_>>>()?;
        let mut result_type = if defined {
            boolean.clone()
        } else if data {
            self.ca_type(
                if e.name == "get_CustomAttributes" {
                    "System.Collections.Generic.IEnumerable`1"
                } else {
                    "System.Collections.Generic.IList`1"
                },
                &[data_type.clone()],
            )
        } else if single {
            if generic == 1 {
                e.method_args
                    .first()
                    .cloned()
                    .ok_or_else(|| unsupported(e))?
            } else {
                attribute_type.clone()
            }
        } else if owner == "System.Reflection.CustomAttributeExtensions" {
            let item = if generic == 1 {
                e.method_args
                    .first()
                    .cloned()
                    .ok_or_else(|| unsupported(e))?
            } else {
                attribute_type.clone()
            };
            self.ca_type("System.Collections.Generic.IEnumerable`1", &[item])
        } else {
            self.compound_type(
                if static_api {
                    attribute_type.clone()
                } else {
                    object.clone()
                },
                CompoundTypeKind::Vector,
            )?
        };
        // CustomAttributeData's static overload is also named GetCustomAttributes.
        if owner == CAD {
            result_type = self.ca_type("System.Collections.Generic.IList`1", &[data_type.clone()]);
        }
        if !self.ca_match(e, args, !static_api, &parameters, &result_type, generic) {
            return Err(unsupported(e));
        }
        let mut index = 0usize;
        if static_api {
            let Some(first) = parameters.first() else {
                return Err(unsupported(e));
            };
            let name = self.base_type_name(first)?;
            if !matches!(
                name.as_str(),
                "System.Reflection.MemberInfo"
                    | "System.Reflection.ParameterInfo"
                    | "System.Reflection.Assembly"
                    | "System.Reflection.Module"
            ) {
                return Err(unsupported(e));
            }
            index = 1;
        }
        let suffix = &parameters[index..];
        let none = suffix.is_empty();
        let flag = suffix == [boolean.clone()];
        let typed = suffix == [type_type.clone()];
        let typed_flag = suffix == [type_type.clone(), boolean.clone()];
        let valid_suffix = if data {
            none
        } else if defined {
            typed_flag || static_api && typed
        } else if generic == 1 {
            none || flag
        } else if single {
            typed || typed_flag
        } else if static_api {
            none || flag || typed || typed_flag
        } else {
            flag || typed_flag
        };
        if !valid_suffix {
            return Err(unsupported(e));
        }
        let element = args.first().ok_or_else(|| unsupported(e))?;
        if matches!(element, Value::Null) {
            return Err(null("element").into());
        }
        let target = self.ca_target(element)?;
        if target.assembly == usize::MAX
            && !target
                .owner
                .as_ref()
                .is_some_and(|ty| self.compound_elements.contains_key(ty))
        {
            let owner = target.owner.as_ref().and_then(|t| self.type_name(t).ok()).unwrap_or_default();
            return Err(Error::Unsupported(format!(
                "custom attributes of intrinsic metadata declarations are not available (token {:08x} of {owner})",
                target.token
            ))
            .into());
        }
        let mut filter = if generic == 1 {
            e.method_args[0].clone()
        } else if static_api {
            attribute_type.clone()
        } else {
            object.clone()
        };
        let mut inherit = static_api && !data;
        let mut cursor = index;
        let arg_offset = usize::from(!static_api);
        if parameters.get(cursor) == Some(&type_type) {
            if generic != 0 {
                return Err(unsupported(e));
            }
            let value = &args[cursor + arg_offset];
            if matches!(value, Value::Null) {
                return Err(null("attributeType").into());
            }
            filter = self.reflected_type(value)?;
            cursor += 1;
        } else if defined || single && generic == 0 {
            return Err(unsupported(e));
        }
        if parameters.get(cursor) == Some(&boolean) {
            inherit = args[cursor + arg_offset].as_i32()? != 0;
            cursor += 1;
        } else if !static_api && !data {
            return Err(unsupported(e));
        }
        if cursor != parameters.len() || data && (cursor != index) || single && !static_api {
            return Err(unsupported(e));
        }
        if static_api && !data && !self.ca_filter_matches(&filter, &attribute_type)? {
            return Err(argument("attributeType must derive from System.Attribute").into());
        }
        // Assembly/module overloads do not accept a boolean on the extension type.
        if owner == "System.Reflection.CustomAttributeExtensions"
            && matches!(
                parameters
                    .first()
                    .map(|t| self.base_type_name(t))
                    .transpose()?
                    .as_deref(),
                Some("System.Reflection.Assembly" | "System.Reflection.Module")
            )
            && parameters.last() == Some(&boolean)
        {
            return Err(unsupported(e));
        }
        let values = self.ca_collect(target, filter.clone(), inherit, static_api, data, defined)?;
        if defined {
            return Ok(Some(Value::I32(i32::from(!values.is_empty()))));
        }
        if single {
            return match values.as_slice() {
                [] => Ok(Some(Value::Null)),
                [value] => Ok(Some(value.clone())),
                _ => Err(managed(
                    "System.Reflection.AmbiguousMatchException",
                    "multiple matching custom attributes",
                )
                .into()),
            };
        }
        let mark = self.transient_roots.len();
        self.transient_roots.extend_from_slice(&values);
        let result = (|| {
            if data {
                return self.ca_readonly(data_type, values).map(Some);
            }
            let element = if self.is_value_type(&filter)? {
                object
            } else if self.reflection_contains_generic_parameters(&filter)? {
                if self.ca_filter_matches(&filter, &attribute_type)? {
                    attribute_type
                } else {
                    object
                }
            } else {
                filter
            };
            Ok(Some(Value::Object(self.make_array(element, values)?)))
        })();
        self.transient_roots.truncate(mark);
        result
    }
}

#[cfg(test)]
mod usage_tests {
    use super::*;
    #[test]
    fn supported_intrinsic_usage_matches_independent_coreclr_metadata() {
        let oracle =
            include_str!("../../../tests/fixtures/custom-attribute-reference-results.json");
        let start = oracle.find("\"intrinsic_usage\": {").unwrap();
        let output = oracle[start..]
            .split_once("\"stdout\": \"")
            .unwrap()
            .1
            .split_once('"')
            .unwrap()
            .0;
        let output = output.replace("\\n", "\n");
        assert!(!output.contains('\\'));
        let mut runtime = Runtime::new();
        let mut count = 0;
        for line in output.lines() {
            let fields = line.split('|').collect::<Vec<_>>();
            assert_eq!(fields.len(), 4);
            let ty = runtime.builtin_type(fields[0]);
            let usage = runtime.ca_usage(&ty).unwrap();
            assert_eq!(
                usage.inherited,
                fields[1] == "True",
                "{} Inherited",
                fields[0]
            );
            assert_eq!(
                usage.multiple,
                fields[2] == "True",
                "{} AllowMultiple",
                fields[0]
            );
            count += 1;
        }
        assert_eq!(count, 35);
    }
}
