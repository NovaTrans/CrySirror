use super::*;

fn failure() -> Error {
    managed(
        "System.Text.Json.JsonException",
        "JSON value cannot be converted to the requested type",
    )
}

pub(super) fn instance_call(
    vm: &mut Runtime,
    owner: &TypeHandle,
    receiver: Value,
    name: &str,
    parameters: Vec<TypeSig>,
    result: TypeSig,
    arguments: Vec<Value>,
) -> VmResult<Option<Value>> {
    let method = ExternalMethod {
        owner: owner.clone(),
        name: name.into(),
        assembly: usize::MAX,
        method_args: vec![],
        method_token: None,
        signature: MethodSig {
            has_this: true,
            explicit_this: false,
            generic_arity: 0,
            calling_convention: 0,
            sentinel: None,
            params: parameters,
            return_type: result,
        },
    };
    let target = vm.virtual_target(CallTarget::External(std::sync::Arc::new(method)), &receiver)?;
    let mut args = vec![receiver];
    args.extend(arguments);
    vm.invoke_target(target, args)
}

fn create(
    vm: &mut Runtime,
    ty: &TypeHandle,
    constructor: &metadata::Constructor,
    args: Vec<Value>,
) -> VmResult<Value> {
    let definition = vm.assembly(ty.assembly)?.type_def(ty.token)?.clone();
    if definition.flags & 0x80 != 0 {
        return Err(managed(
            "System.NotSupportedException",
            "JSON cannot construct an abstract type",
        )
        .into());
    }
    vm.transient_roots.extend_from_slice(&args);
    let is_value = vm.is_value_type(ty)?;
    let object = if is_value {
        let value = vm.default_value(ty)?;
        vm.heap.allocate(ObjectData::Boxed {
            ty: ty.clone(),
            value,
        })?
    } else {
        vm.new_object(ty)?
    };
    let value = Value::Object(object);
    vm.transient_roots.push(value.clone());
    if let Some(method) = &constructor.method {
        let mut arguments = Vec::new();
        reserve(&mut arguments, args.len().saturating_add(1))?;
        arguments.push(if is_value {
            Value::ByRef(ManagedByRef::Boxed(object))
        } else {
            value.clone()
        });
        arguments.extend(args);
        vm.invoke_managed(method.clone(), arguments)?;
    }
    Ok(value)
}

enum Job {
    Value(Value, TypeHandle, options::Options),
    Nullable(TypeHandle),
    Array {
        owner: Value,
        items: Vec<i32>,
        at: usize,
        values: Vec<Value>,
        ty: TypeHandle,
        element: TypeHandle,
        list: bool,
        target: Option<Value>,
        options: options::Options,
    },
    Object {
        owner: Value,
        items: Vec<i32>,
        at: usize,
        target: Value,
        ty: TypeHandle,
        members: Vec<metadata::Member>,
        bound: Vec<usize>,
        options: options::Options,
    },
    Construct {
        owner: Value,
        items: Vec<i32>,
        at: usize,
        ty: TypeHandle,
        members: Vec<metadata::Member>,
        constructor: metadata::Constructor,
        arguments: Vec<Value>,
        pending: Option<usize>,
        id: Option<Vec<u16>>,
        options: options::Options,
    },
    Member(Value, metadata::Member),
    Dictionary {
        owner: Value,
        items: Vec<i32>,
        at: usize,
        target: Value,
        ty: TypeHandle,
        options: options::Options,
    },
    Entry(Value, TypeHandle, Value),
}

fn push(vm: &mut Runtime, out: &mut Vec<Value>, value: Value) -> Result<()> {
    vm.transient_roots.push(value.clone());
    reserve(out, 1)?;
    out.push(value);
    Ok(())
}
fn pop(out: &mut Vec<Value>) -> Result<Value> {
    out.pop()
        .ok_or_else(|| invalid("JSON decode stack underflow"))
}

pub(super) fn decode(
    vm: &mut Runtime,
    element: Value,
    ty: TypeHandle,
    options: options::Options,
) -> VmResult<Value> {
    let mut references = references::State::new(vm, &options.references, false)?;
    let mut jobs = Vec::new();
    reserve(&mut jobs, 1)?;
    jobs.push(Job::Value(element, ty, options));
    let mut output = Vec::new();
    while let Some(job) = jobs.pop() {
        charge(vm, 1)?;
        reserve(&mut jobs, 3)?;
        match job {
            Job::Value(element, mut ty, options) => {
                validate_value_policy(vm, &ty)?;
                let (owner, _, node) = dom::node(vm, &element)?;
                let kind = int(vm, &node, KIND)?;
                let name = vm.base_type_name(&ty)?;
                if name == ELEMENT && ty.is_builtin() {
                    let copy = dom::clone_document(vm, &element)?;
                    let copy = dom::element(vm, copy, 0);
                    push(vm, &mut output, copy)?;
                    continue;
                }
                if let Some(inner) = vm.nullable_inner(&ty)? {
                    if kind == 7 {
                        let value = vm.nullable_value(&ty, None)?;
                        push(vm, &mut output, value)?;
                    } else {
                        jobs.push(Job::Nullable(ty));
                        jobs.push(Job::Value(element, inner, options));
                    }
                    continue;
                }
                if kind == 7 {
                    if vm.is_value_type(&ty)? {
                        return Err(failure().into());
                    }
                    push(vm, &mut output, Value::Null)?;
                    continue;
                }
                if ty == TypeHandle::builtin(28) {
                    let metadata = references::scan(
                        vm,
                        &element,
                        references.preserving(),
                        references::Shape::Dynamic,
                    )?;
                    if let Some(id) = metadata.reference {
                        let value = references.resolve(vm, &id, &ty)?;
                        push(vm, &mut output, value)?;
                        continue;
                    }
                    let element_type = vm.builtin_type(ELEMENT);
                    let copy = dom::clone_document(vm, &element)?;
                    let copy = dom::element(vm, copy, 0);
                    let boxed = vm.box_for_type(copy, &element_type)?;
                    if let Some(id) = metadata.id {
                        references.add(vm, id, boxed.clone())?;
                    }
                    push(vm, &mut output, boxed)?;
                    continue;
                }
                if ty.is_builtin() && time::is_time_value(&name) {
                    if kind != 3 {
                        return Err(failure().into());
                    }
                    let text = vm.string_value(&get(vm, &node, TEXT)?)?;
                    charge(vm, text.len().saturating_add(1))?;
                    let value = vm.json_time_parse(&name, &text)?.ok_or_else(failure)?;
                    push(vm, &mut output, value)?;
                    continue;
                }
                let enum_storage = vm.enum_storage_type(&ty)?;
                let is_enum = enum_storage.is_some();
                if let Some(storage) = enum_storage {
                    ty = storage;
                }
                if ty.is_builtin() && ty.token == 14 {
                    if kind != 3 {
                        return Err(failure().into());
                    }
                    let value = get(vm, &node, TEXT)?;
                    valid_utf16(&vm.string_value(&value)?)?;
                    push(vm, &mut output, value)?;
                    continue;
                }
                if ty.is_builtin() && ty.token == 3 {
                    if kind != 3 {
                        return Err(failure().into());
                    }
                    let units = vm.string_value(&get(vm, &node, TEXT)?)?;
                    if units.len() != 1 {
                        return Err(failure().into());
                    }
                    push(vm, &mut output, Value::I32(i32::from(units[0])))?;
                    continue;
                }
                if ty.is_builtin() && ty.token == 2 {
                    if kind != 5 && kind != 6 {
                        return Err(failure().into());
                    }
                    push(vm, &mut output, Value::I32(i32::from(kind == 5)))?;
                    continue;
                }
                if ty.is_builtin() && (4..=13).contains(&ty.token) || name == "System.Decimal" {
                    let numeric_name = if name == "System.Decimal" {
                        "Decimal".to_owned()
                    } else {
                        vm.base_type_name(&ty)?
                            .trim_start_matches("System.")
                            .to_owned()
                    };
                    let value = if kind == 4 {
                        dom::numeric(vm, &element, &numeric_name)?
                    } else if kind == 3
                        && !is_enum
                        && (options.numbers & 1 != 0
                            || options.numbers & 4 != 0
                                && matches!(numeric_name.as_str(), "Single" | "Double"))
                    {
                        let text = String::from_utf16(&vm.string_value(&get(vm, &node, TEXT)?)?)
                            .map_err(|_| failure())?;
                        let named = matches!(text.as_str(), "NaN" | "Infinity" | "-Infinity");
                        if options.numbers & 1 == 0 && !named {
                            return Err(failure().into());
                        }
                        if !named
                            && (text.is_empty()
                                || !text.bytes().all(|c| {
                                    c.is_ascii_digit()
                                        || matches!(c, b'+' | b'-' | b'.' | b'e' | b'E')
                                }))
                        {
                            return Err(failure().into());
                        }
                        let parsed = dom::numeric_text(vm, &text, &numeric_name)?;
                        if !named && matches!(&parsed,Some(Value::F32(v))if !v.is_finite())
                            || !named && matches!(&parsed,Some(Value::F64(v))if !v.is_finite())
                        {
                            return Err(failure().into());
                        }
                        parsed
                    } else {
                        return Err(failure().into());
                    };
                    push(vm, &mut output, value.ok_or_else(failure)?)?;
                    continue;
                }
                if name == DOCUMENT && ty.is_builtin() {
                    let copy = dom::clone_document(vm, &element)?;
                    push(vm, &mut output, copy)?;
                    continue;
                }
                if let Some((element_ty, rank)) = vm.array_types.get(&ty).cloned() {
                    if rank != 1 {
                        return Err(
                            Error::Unsupported("JSON multidimensional arrays".into()).into()
                        );
                    }
                    if element_ty == TypeHandle::builtin(5) {
                        if kind != 3 {
                            return Err(failure().into());
                        }
                        let bytes =
                            writer::base64_decode(&vm.string_value(&get(vm, &node, TEXT)?)?)?
                                .ok_or_else(failure)?;
                        let mut values = Vec::new();
                        reserve(&mut values, bytes.len())?;
                        values.extend(bytes.into_iter().map(|b| Value::I32(i32::from(b))));
                        let value = Value::Object(vm.make_array(element_ty, values)?);
                        push(vm, &mut output, value)?;
                        continue;
                    }
                    if kind != 2 {
                        return Err(failure().into());
                    }
                    jobs.push(Job::Array {
                        owner,
                        items: dom::children(vm, &node)?,
                        at: 0,
                        values: Vec::new(),
                        ty,
                        element: element_ty,
                        list: false,
                        target: None,
                        options,
                    });
                    continue;
                }
                if matches!(
                    name.as_str(),
                    "System.Collections.Generic.List`1"
                        | "System.Collections.Generic.IList`1"
                        | "System.Collections.Generic.ICollection`1"
                        | "System.Collections.Generic.IEnumerable`1"
                        | "System.Collections.Generic.IReadOnlyList`1"
                        | "System.Collections.Generic.IReadOnlyCollection`1"
                ) && ty.generic_args.len() == 1
                {
                    if kind != 2 && !(kind == 1 && references.preserving()) {
                        return Err(failure().into());
                    }
                    let metadata = references::scan(
                        vm,
                        &element,
                        references.preserving(),
                        references::Shape::Sequence,
                    )?;
                    if let Some(id) = metadata.reference {
                        let value = references.resolve(vm, &id, &ty)?;
                        push(vm, &mut output, value)?;
                        continue;
                    }
                    let element_ty = ty.generic_args[0].clone();
                    let mut list_ty = vm.builtin_type("System.Collections.Generic.List`1");
                    list_ty.generic_args = ty.generic_args;
                    let target = Value::Object(vm.new_object(&list_ty)?);
                    vm.transient_roots.push(target.clone());
                    instance_call(
                        vm,
                        &list_ty,
                        target.clone(),
                        ".ctor",
                        vec![],
                        TypeSig::Void,
                        vec![],
                    )?;
                    if let Some(id) = metadata.id {
                        references.add(vm, id, target.clone())?;
                    }
                    jobs.push(Job::Array {
                        owner,
                        items: metadata.items,
                        at: 0,
                        values: Vec::new(),
                        ty: list_ty,
                        element: element_ty,
                        list: true,
                        target: Some(target),
                        options,
                    });
                    continue;
                }
                if matches!(
                    name.as_str(),
                    "System.Collections.Generic.Dictionary`2"
                        | "System.Collections.Generic.IDictionary`2"
                        | "System.Collections.Generic.IReadOnlyDictionary`2"
                ) && ty.generic_args.len() == 2
                {
                    if ty.generic_args[0] != TypeHandle::builtin(14) {
                        return Err(Error::Unsupported(
                            "JSON dictionary keys currently require System.String".into(),
                        )
                        .into());
                    }
                    if kind != 1 {
                        return Err(failure().into());
                    }
                    let metadata = references::scan(
                        vm,
                        &element,
                        references.preserving(),
                        references::Shape::Object,
                    )?;
                    if let Some(id) = metadata.reference {
                        let value = references.resolve(vm, &id, &ty)?;
                        push(vm, &mut output, value)?;
                        continue;
                    }
                    let mut dict_ty = vm.builtin_type("System.Collections.Generic.Dictionary`2");
                    dict_ty.generic_args = ty.generic_args;
                    let target = Value::Object(vm.new_object(&dict_ty)?);
                    vm.transient_roots.push(target.clone());
                    instance_call(
                        vm,
                        &dict_ty,
                        target.clone(),
                        ".ctor",
                        vec![],
                        TypeSig::Void,
                        vec![],
                    )?;
                    if let Some(id) = metadata.id {
                        references.add(vm, id, target.clone())?;
                    }
                    jobs.push(Job::Dictionary {
                        owner,
                        items: metadata.items,
                        at: 0,
                        target,
                        ty: dict_ty,
                        options,
                    });
                    continue;
                }
                if ty.is_builtin() {
                    return Err(Error::Unsupported(format!(
                        "JSON deserialization for intrinsic {name}"
                    ))
                    .into());
                }
                let enumerable = vm.builtin_type("System.Collections.IEnumerable");
                if vm.type_assignable(&ty, &enumerable)? {
                    return Err(Error::Unsupported(format!(
                        "JSON concrete collection type {name}"
                    ))
                    .into());
                }
                if kind != 1 {
                    return Err(failure().into());
                }
                let is_value = vm.is_value_type(&ty)?;
                let metadata = references::scan(
                    vm,
                    &element,
                    references.preserving(),
                    if is_value {
                        references::Shape::Value
                    } else {
                        references::Shape::Object
                    },
                )?;
                if let Some(id) = metadata.reference {
                    let value = references.resolve(vm, &id, &ty)?;
                    push(vm, &mut output, value)?;
                    continue;
                }
                let members = metadata::members(vm, &ty, &options)?;
                let constructor = metadata::constructor(vm, &ty, &members)?;
                if !constructor.parameters.is_empty() {
                    if !is_value {
                        if let Some(id) = &metadata.id {
                            references.defer(vm, id)?;
                        }
                    }
                    let mut arguments = Vec::new();
                    reserve(&mut arguments, constructor.parameters.len())?;
                    arguments.extend(constructor.parameters.iter().map(|p| p.default.clone()));
                    jobs.push(Job::Construct {
                        owner,
                        items: metadata.items,
                        at: 0,
                        ty,
                        members,
                        constructor,
                        arguments,
                        pending: None,
                        id: if is_value { None } else { metadata.id },
                        options,
                    });
                    continue;
                }
                let target = create(vm, &ty, &constructor, Vec::new())?;
                vm.transient_roots.push(target.clone());
                if !is_value {
                    if let Some(id) = metadata.id {
                        references.add(vm, id, target.clone())?;
                    }
                }
                jobs.push(Job::Object {
                    owner,
                    items: metadata.items,
                    at: 0,
                    target,
                    ty,
                    members,
                    bound: Vec::new(),
                    options,
                });
            }
            Job::Construct {
                owner,
                items,
                mut at,
                ty,
                members,
                constructor,
                mut arguments,
                pending,
                id,
                options,
            } => {
                if let Some(index) = pending {
                    arguments[index] = pop(&mut output)?;
                }
                let mut selected = None;
                while at < items.len() {
                    let child = dom::element(vm, owner.clone(), items[at]);
                    at += 1;
                    let (_, _, data) = dom::node(vm, &child)?;
                    let name = String::from_utf16(&vm.string_value(&get(vm, &data, NAME)?)?)
                        .map_err(|_| failure())?;
                    charge(vm, name.len().saturating_add(1))?;
                    for (index, parameter) in constructor.parameters.iter().enumerate() {
                        let member = &members[parameter.member];
                        if member.ignore != Some(1)
                            && options::names_equal(vm, &name, &member.name, options.insensitive)?
                        {
                            selected = Some((index, child, parameter.ty.clone(), member.numbers));
                            break;
                        }
                    }
                    if selected.is_some() {
                        break;
                    }
                }
                if let Some((index, child, parameter_type, numbers)) = selected {
                    let mut child_options = options.clone();
                    if let Some(numbers) = numbers {
                        child_options.numbers = numbers;
                    }
                    jobs.push(Job::Construct {
                        owner,
                        items,
                        at,
                        ty,
                        members,
                        constructor,
                        arguments,
                        pending: Some(index),
                        id,
                        options,
                    });
                    jobs.push(Job::Value(child, parameter_type, child_options));
                } else {
                    let target = create(vm, &ty, &constructor, arguments)?;
                    if let Some(id) = id {
                        references.add(vm, id, target.clone())?;
                    }
                    let bound = constructor.parameters.iter().map(|p| p.member).collect();
                    jobs.push(Job::Object {
                        owner,
                        items,
                        at: 0,
                        target,
                        ty,
                        members,
                        bound,
                        options,
                    });
                }
            }
            Job::Nullable(ty) => {
                let value = pop(&mut output)?;
                let value = vm.nullable_value(&ty, Some(value))?;
                push(vm, &mut output, value)?;
            }
            Job::Array {
                owner,
                items,
                at,
                mut values,
                ty,
                element,
                list,
                target,
                options,
            } => {
                if at != 0 {
                    let value = pop(&mut output)?;
                    if let Some(target) = &target {
                        instance_call(
                            vm,
                            &ty,
                            target.clone(),
                            "Add",
                            vec![TypeSig::Var(0)],
                            TypeSig::Void,
                            vec![value],
                        )?;
                    } else {
                        reserve(&mut values, 1)?;
                        values.push(value);
                    }
                }
                if at == items.len() {
                    let value = if let Some(target) = target {
                        target
                    } else {
                        Value::Object(vm.make_array(element, values)?)
                    };
                    push(vm, &mut output, value)?;
                    continue;
                }
                let child = dom::element(vm, owner.clone(), items[at]);
                jobs.push(Job::Array {
                    owner,
                    items,
                    at: at + 1,
                    values,
                    ty,
                    element: element.clone(),
                    list,
                    target,
                    options: options.clone(),
                });
                jobs.push(Job::Value(child, element, options));
            }
            Job::Object {
                owner,
                items,
                mut at,
                target,
                ty,
                members,
                bound,
                options,
            } => {
                let mut found = None;
                while at < items.len() {
                    let child = dom::element(vm, owner.clone(), items[at]);
                    at += 1;
                    let (_, _, data) = dom::node(vm, &child)?;
                    let name = String::from_utf16(&vm.string_value(&get(vm, &data, NAME)?)?)
                        .map_err(|_| failure())?;
                    charge(vm, name.len().saturating_add(1))?;
                    let mut selected = None;
                    for (index, member) in members.iter().enumerate() {
                        if member.deserialize
                            && !bound.contains(&index)
                            && options::names_equal(vm, &name, &member.name, options.insensitive)?
                        {
                            selected = Some(member.clone());
                            break;
                        }
                    }
                    if let Some(member) = selected {
                        found = Some((member, child));
                        break;
                    }
                }
                if let Some((member, child)) = found {
                    let mut child_options = options.clone();
                    if let Some(flags) = member.numbers {
                        child_options.numbers = flags;
                    }
                    let member_type = member.ty.clone();
                    jobs.push(Job::Object {
                        owner,
                        items,
                        at,
                        target: target.clone(),
                        ty,
                        members,
                        bound,
                        options,
                    });
                    jobs.push(Job::Member(target, member));
                    jobs.push(Job::Value(child, member_type, child_options));
                } else {
                    let value = if vm.is_value_type(&ty)? {
                        vm.unbox_for_type(target, &ty)?
                    } else {
                        target
                    };
                    push(vm, &mut output, value)?;
                }
            }
            Job::Member(target, member) => {
                let value = pop(&mut output)?;
                metadata::write_value(vm, &target, &member, value)?;
            }
            Job::Dictionary {
                owner,
                items,
                at,
                target,
                ty,
                options,
            } => {
                if at == items.len() {
                    push(vm, &mut output, target)?;
                    continue;
                }
                let child = dom::element(vm, owner.clone(), items[at]);
                let (_, _, data) = dom::node(vm, &child)?;
                let key = get(vm, &data, NAME)?;
                let value_ty = ty.generic_args[1].clone();
                jobs.push(Job::Dictionary {
                    owner,
                    items,
                    at: at + 1,
                    target: target.clone(),
                    ty: ty.clone(),
                    options: options.clone(),
                });
                jobs.push(Job::Entry(target, ty, key));
                jobs.push(Job::Value(child, value_ty, options));
            }
            Job::Entry(target, ty, key) => {
                let value = pop(&mut output)?;
                instance_call(
                    vm,
                    &ty,
                    target,
                    "set_Item",
                    vec![TypeSig::Var(0), TypeSig::Var(1)],
                    TypeSig::Void,
                    vec![key, value],
                )?;
            }
        }
    }
    if output.len() != 1 {
        return Err(invalid("JSON decoding did not produce one value").into());
    }
    Ok(output.pop().unwrap())
}
