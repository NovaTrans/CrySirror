// SPDX-License-Identifier: MPL-2.0
//! Managed startup code protects its caches with object monitors and discovers
//! configuration attributes on the already-loaded assemblies.
use super::*;

pub(super) fn call(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    key: &MethodKey,
) -> Option<VmResult<Option<Value>>> {
    if !e.owner.is_builtin() {
        return None;
    }
    let sig = &e.signature;
    let plain = sig.generic_arity == 0 && e.method_args.is_empty();
    if plain && sig.has_this && let Some((element, CompoundTypeKind::Array(rank))) = vm.compound_elements.get(&e.owner).cloned() {
        return Some((|| {
            vm.validate_intrinsic_modifiers(e)?;
            let params = &sig.params;
            let indices = |types: &[TypeSig]| types.iter().all(|ty| *ty == TypeSig::I4);
            let shape = match e.name.as_str() {
                ".ctor" => (params.len() == rank || params.len() == 2 * rank) && indices(params) && sig.return_type == TypeSig::Void,
                "Get" => params.len() == rank && indices(params) && vm.resolve_sig(e.assembly, &sig.return_type, &[], &[])? == element,
                "Set" => params.len() == rank + 1 && indices(&params[..rank]) && sig.return_type == TypeSig::Void && vm.resolve_sig(e.assembly, &params[rank], &[], &[])? == element,
                "Address" => params.len() == rank && indices(params) && matches!(&sig.return_type, TypeSig::ByRef(ty) if vm.resolve_sig(e.assembly, ty, &[], &[])? == element),
                _ => false,
            };
            if !shape { return Err(unsupported(e)); }
            let receiver = args.first().ok_or_else(|| invalid("array method missing receiver"))?;
            if *receiver == Value::Null { return Err(managed("System.NullReferenceException", "array receiver").into()); }
            if e.name == ".ctor" {
                if !matches!(vm.heap.get(receiver.as_object()?)?, ObjectData::Instance { ty, .. } if *ty == e.owner) {
                    return Err(invalid("array constructor requires a fresh receiver of its declared type").into());
                }
            } else {
                let ty = vm.value_type(receiver)?;
                if e.name == "Address" && ty != e.owner {
                    return Err(managed("System.ArrayTypeMismatchException", "array interior reference must match the exact element type").into());
                }
                if !vm.type_assignable(&ty, &e.owner)? { return Err(invalid("invalid rectangular array receiver").into()); }
            }
            vm.array_call(e, args)
        })());
    }
    if matches!(key.type_name.as_str(),
        "System.Collections.Generic.IList`1" | "System.Collections.Generic.IReadOnlyList`1")
        && plain && sig.has_this && e.name == "get_Item" && sig.params == [TypeSig::I4]
        && let Some(result) = vm.array_completion_call(e, args)
    {
        return Some(result);
    }
    if sig.has_this && sig.params.is_empty() && sig.generic_arity == 0
        && matches!((key.type_name.as_str(), e.name.as_str()),
            ("System.Collections.IEnumerable" | "System.Collections.Generic.IEnumerable`1", "GetEnumerator")
            | ("System.Collections.IEnumerator", "MoveNext" | "get_Current")
            | ("System.Collections.Generic.IEnumerator`1", "get_Current")
            | ("System.IDisposable", "Dispose"))
    {
        if let Some(result) = vm.array_completion_call(e, args) {
            return Some(result);
        }
        if plain && let Some(result) = vm.linq_call(e, args) {
            return Some(result);
        }
    }
    if key.type_name == "System.Collections.Generic.ICollection`1"
        && e.name == "get_Count"
        && plain
        && sig.has_this
        && sig.params.is_empty()
        && sig.return_type == TypeSig::I4
        && e.owner.generic_args.len() == 1
        && let Some(Value::Object(object)) = args.first()
        && matches!(vm.heap.get(*object), Ok(ObjectData::Array { .. }))
    {
        return Some(vm.array_readonly_interface_call(e, args));
    }
    if plain && sig.has_this && e.owner.generic_args.len() == 2
        && matches!(key.type_name.as_str(), "System.Linq.ILookup`2" | "System.Linq.IGrouping`2")
    {
        let key_ty = &e.owner.generic_args[0];
        let (parameters, result) = match (key.type_name.as_str(), e.name.as_str()) {
            ("System.Linq.IGrouping`2", "get_Key") => (vec![], key_ty.clone()),
            ("System.Linq.ILookup`2", "get_Count") => (vec![], TypeHandle::builtin(8)),
            ("System.Linq.ILookup`2", "Contains") => (vec![key_ty.clone()], TypeHandle::builtin(2)),
            ("System.Linq.ILookup`2", "get_Item") => {
                let mut values = vm.builtin_type("System.Collections.Generic.IEnumerable`1");
                values.generic_args.push(e.owner.generic_args[1].clone());
                (vec![key_ty.clone()], values)
            }
            _ => return None,
        };
        if !vm.async_signature_shape(e, args, true, 0, &parameters, &result) {
            return Some(Err(unsupported(e)));
        }
        return vm.linq_call(e, args);
    }
    if plain && sig.has_this && e.owner.generic_args.len() == 1
        && matches!(key.type_name.as_str(), "System.Collections.Generic.ICollection`1" | "System.Collections.Generic.IList`1")
        && let Some(receiver) = args.first()
        && let Ok(actual) = vm.value_type(receiver)
        && actual.is_builtin()
        && vm.base_type_name(&actual).ok().as_deref() == Some("UnityClr.LinqGrouping`2")
        && actual.generic_args.get(1) == e.owner.generic_args.first()
    {
        let t = &e.owner.generic_args[0];
        let int = TypeHandle::builtin(8);
        let boolean = TypeHandle::builtin(2);
        let void = TypeHandle::builtin(1);
        let (params, result) = match e.name.as_str() {
            "get_Count" => (vec![], int),
            "get_IsReadOnly" => (vec![], boolean),
            "Contains" | "Remove" => (vec![t.clone()], boolean),
            "IndexOf" => (vec![t.clone()], int),
            "get_Item" => (vec![int], t.clone()),
            "Insert" | "set_Item" => (vec![int, t.clone()], void),
            "RemoveAt" => (vec![int], void),
            "Add" => (vec![t.clone()], void),
            "Clear" => (vec![], void),
            "CopyTo" => {
                let array = match vm.compound_type(t.clone(), CompoundTypeKind::Vector) {
                    Ok(ty) => ty, Err(err) => return Some(Err(err.into())),
                };
                (vec![array, int], void)
            }
            _ => return None,
        };
        if !vm.async_signature_shape(e, args, true, 0, &params, &result) {
            return Some(Err(unsupported(e)));
        }
        return vm.linq_call(e, args);
    }
    if !e.owner.generic_args.is_empty() {
        return None;
    }
    match (key.type_name.as_str(), e.name.as_str()) {
        // Managed lock statements use the same per-domain owner and recursion state.
        ("System.Threading.Monitor", "Enter" | "Exit" | "TryEnter" | "IsEntered") if plain => Some(
            vm.validate_intrinsic_modifiers(e)
                .map_err(Trap::from)
                .and_then(|()| vm.monitor_call(e, args)),
        ),
        ("System.Reflection.MemberInfo" | "System.Type", "GetCustomAttributes" | "IsDefined")
            if plain
                && sig.has_this
                && key.parameter_types == ["System.Type", "System.Boolean"] =>
        {
            vm.custom_attributes_call(e, args)
        }
        ("System.Attribute", ".ctor") if plain && sig.has_this && sig.params.is_empty() => {
            vm.custom_attributes_call(e, args)
        }
        ("System.Array", "IndexOf" | "LastIndexOf")
            if !sig.has_this && sig.return_type == TypeSig::I4 && (2..=4).contains(&sig.params.len()) =>
        {
            vm.array_completion_call(e, args)
        }
        ("System.Activator", "CreateInstance")
            if plain && !sig.has_this && sig.return_type == TypeSig::Object
                && (key.parameter_types == ["System.Type"]
                    || key.parameter_types == ["System.Type", "System.Boolean"]) =>
        {
            Some(vm.validate_intrinsic_modifiers(e).map_err(Trap::from)
                .and_then(|()| vm.activator_call(e, args)))
        }
        ("System.Array", "Empty")
            if !sig.has_this && sig.generic_arity == 1 && e.method_args.len() == 1
                && sig.params.is_empty()
                && matches!(&sig.return_type, TypeSig::SzArray(t) if **t == TypeSig::MVar(0)) =>
        {
            vm.array_completion_call(e, args)
        }
        ("System.Linq.Enumerable", _) if !sig.has_this => Some((|| {
            vm.validate_intrinsic_modifiers(e)?;
            vm.linq_call(e, args).unwrap_or_else(|| Err(unsupported(e)))
        })()),
        (
            "System.Type",
            "get_IsNested"
            | "get_IsGenericParameter"
            | "get_IsGenericType"
            | "get_IsGenericTypeDefinition"
            | "get_IsByRef"
            | "get_IsPointer",
        ) if plain && sig.has_this && sig.params.is_empty() && sig.return_type == TypeSig::Bool => {
            Some(vm.reflection_call(e, args, key))
        }
        ("System.Type", "GetGenericTypeDefinition" | "GetElementType" | "MakePointerType")
        | ("System.Reflection.MemberInfo", "get_DeclaringType" | "get_ReflectedType")
            if plain
                && sig.has_this
                && sig.params.is_empty()
                && matches!(sig.return_type, TypeSig::Class(_))
                // Property/event/constructor objects answer through their own members.
                && (key.type_name != "System.Reflection.MemberInfo" || vm.reflected_token(&args[0]).is_ok()) =>
        {
            Some(vm.reflection_call(e, args, key))
        }
        ("System.Type", "get_IsAbstract" | "GetInterfaces") if plain && sig.has_this && sig.params.is_empty() => {
            vm.reflection_type_details_call(e, args, key)
        }
        ("System.Type", "GetGenericArguments" | "get_GenericParameterPosition" | "GetGenericParameterConstraints"
            | "get_GenericParameterAttributes" | "get_ContainsGenericParameters" | "MakeGenericType")
            if plain && sig.has_this => vm.generic_reflection_call(e, args, key),
        ("System.Type", "Equals") if plain && sig.has_this && sig.return_type == TypeSig::Bool
            && (key.parameter_types == ["System.Type"] || sig.params == [TypeSig::Object]) => {
            Some(vm.reflection_call(e, args, key))
        }
        ("System.Type", "GetConstructor") if plain && sig.has_this && key.parameter_types == ["System.Type[]"] => {
            vm.reflection_completion_call(e, args)
        }
        ("System.String", "IndexOf" | "LastIndexOf" | "IndexOfAny" | "LastIndexOfAny")
            if plain && sig.has_this && sig.return_type == TypeSig::I4 =>
        {
            vm.text_primitives_call(e, args)
        }
        ("System.String", "Trim" | "TrimEnd" | "TrimStart")
            if plain
                && sig.has_this
                && (sig.params.is_empty() && e.name == "Trim"
                    || key.parameter_types == ["System.Char[]"]
                        && matches!(e.name.as_str(), "TrimStart" | "TrimEnd")) =>
        {
            vm.text_primitives_call(e, args)
        }
        ("System.String", "Replace")
            if plain
                && sig.has_this
                && sig.params == [TypeSig::Char, TypeSig::Char]
                && sig.return_type == TypeSig::String =>
        {
            Some(vm.string_call(e, args, key))
        }
        _ => None,
    }
}
