//! Traced reference tuples, including inherited Object slots and explicit
//! structural interfaces. All component callbacks execute in the interpreter.
use super::*;

const FIRST: u32 = 0xfb44_0100;

fn arity(name: &str) -> Option<usize> {
    name.strip_prefix("System.Tuple`")?.parse::<usize>().ok().filter(|n|
            (1..=8).contains(n))
}
pub(crate) fn is_type_name(name: &str) -> bool { arity(name).is_some() }
fn field(ty: &TypeHandle, n: usize) -> FieldHandle {
    FieldHandle::new(usize::MAX, FIRST + n as u32, ty.clone())
}
fn unsupported(e: &ExternalMethod) -> Trap {
    Error::Unsupported(format!("reference tuple API {} {:?}", e.name,
                e.signature)).into()
}
fn base(vm: &mut Runtime, ty: &TypeHandle) -> Result<Option<TypeHandle>> {
    let mut current = ty.clone();
    let mut seen = HashSet::default();
    loop {
        if current.is_builtin() {
            return Ok((arity(&vm.base_type_name(&current)?) ==
                                Some(current.generic_args.len())).then_some(current));
        }
        if !seen.insert(current.clone()) || seen.len() > 128 {
            return Err(Error::TypeLoad("cyclic reference tuple inheritance".into()));
        }
        let Some(parent) =
            vm.assembly(current.assembly)?.type_def(current.token)?.extends else {
                return Ok(None);
            };
        current =
            vm.resolve_type(current.assembly, parent, &current.generic_args,
                    &[])?;
    }
}
fn parts(vm: &mut Runtime, value: &Value)
    -> Result<Option<(TypeHandle, Vec<Value>)>> {
    let value = vm.deref(value)?;
    let Value::Object(object) = value else { return Ok(None); };
    let actual = vm.value_type(&value)?;
    let Some(ty) = base(vm, &actual)? else { return Ok(None); };
    let ObjectData::Instance { fields, .. } =
        vm.heap.get(object)? else {
            return Err(invalid("reference tuple instance"));
        };
    let values =
        (0..ty.generic_args.len()).map(|n|
                        fields.get(&field(&ty,
                                            n)).cloned().ok_or_else(||
                                invalid("uninitialized reference tuple field"))).collect::<Result<Vec<_>>>()?;
    Ok(Some((ty, values)))
}
fn required(vm: &mut Runtime, value: &Value)
    -> Result<(TypeHandle, Vec<Value>)> {
    parts(vm,
                value)?.ok_or_else(||
            managed("System.NullReferenceException", "tuple receiver"))
}
fn make(vm: &mut Runtime, ty: TypeHandle, values: Vec<Value>)
    -> Result<Value> {
    if arity(&vm.base_type_name(&ty)?) != Some(values.len()) ||
            values.len() != ty.generic_args.len() {
        return Err(invalid("reference tuple construction arity"));
    }
    let fields =
        values.into_iter().enumerate().map(|(n, v)|
                    (field(&ty, n), v)).collect();
    let value =
        Value::Object(vm.heap.allocate(ObjectData::Instance { ty, fields })?);
    vm.transient_roots.push(value.clone());
    Ok(value)
}
fn shape(vm: &mut Runtime, e: &ExternalMethod, args: &[Value], has_this: bool,
    parameters: &[(TypeHandle, bool)], result: &TypeHandle, generic: usize)
    -> bool {
    let s = &e.signature;
    if s.has_this != has_this || s.explicit_this || s.calling_convention != 0
                            || s.sentinel.is_some() ||
                        s.generic_arity as usize != generic ||
                    e.method_args.len() != generic ||
                s.params.len() != parameters.len() ||
            args.len() != parameters.len() + usize::from(has_this) {
        return false;
    }
    for (sig, (expected, byref)) in s.params.iter().zip(parameters) {
        let sig =
            match (sig, byref) {
                (TypeSig::ByRef(inner), true) => &**inner,
                (_, false) if !matches!(sig, TypeSig::ByRef(_)) => sig,
                _ => return false,
            };
        if !vm.linq_signature_type_kind(e, sig, 0) ||
                vm.resolve_sig(e.assembly, sig, &e.owner.generic_args,
                                &e.method_args).ok().as_ref() != Some(expected) {
            return false;
        }
    }
    vm.linq_signature_type_kind(e, &s.return_type, 0) &&
        vm.resolve_sig(e.assembly, &s.return_type, &e.owner.generic_args,
                        &e.method_args).ok().as_ref() == Some(result)
}
fn parameters(types: &[TypeHandle]) -> Vec<(TypeHandle, bool)> {
    types.iter().cloned().map(|t| (t, false)).collect()
}
fn scoped<T>(vm: &mut Runtime, roots: &[Value],
    run: impl FnOnce(&mut Runtime) -> VmResult<T>) -> VmResult<T> {
    let mark = vm.transient_roots.len();
    vm.transient_roots.extend_from_slice(roots);
    let result =
        (||
                    {
                        let scope = vm.comparer_scope_enter()?;
                        let result = run(vm);
                        vm.comparer_scope_exit(scope);
                        result
                    })();
    vm.transient_roots.truncate(mark);
    result
}

pub(crate) fn virtual_target(vm: &Runtime, target: &CallTarget,
    actual: &TypeHandle) -> Result<Option<CallTarget>> {
    let CallTarget::External(e) = target else { return Ok(None); };
    if !e.owner.is_builtin() || !actual.is_builtin() ||
                    arity(&vm.base_type_name(actual)?).is_none() ||
                vm.base_type_name(&e.owner)? != "System.Object" ||
            !e.signature.has_this {
        return Ok(None);
    }
    let valid =
        match e.name.as_str() {
            "Equals" =>
                e.signature.params == [TypeSig::Object] &&
                    e.signature.return_type == TypeSig::Bool,
            "GetHashCode" =>
                e.signature.params.is_empty() &&
                    e.signature.return_type == TypeSig::I4,
            "ToString" =>
                e.signature.params.is_empty() &&
                    e.signature.return_type == TypeSig::String,
            _ => false,
        };
    if !valid { return Ok(None); }
    let mut forwarded = e.clone();
    std::sync::Arc::make_mut(&mut forwarded).owner = actual.clone();
    Ok(Some(CallTarget::External(forwarded)))
}

pub(crate) fn call(vm: &mut Runtime, e: &ExternalMethod, args: &[Value])
    -> Option<VmResult<Option<Value>>> {
    if !e.owner.is_builtin() { return None; }
    let owner =
        match vm.base_type_name(&e.owner) {
            Ok(n) => n,
            Err(err) => return Some(Err(err.into())),
        };
    let direct =
        owner == "System.Tuple" || owner == "System.TupleExtensions" ||
            arity(&owner).is_some();
    let interface =
        matches!(owner.as_str(), "System.Collections.IStructuralComparable" |
            "System.Collections.IStructuralEquatable" | "System.IComparable" |
            "System.Runtime.CompilerServices.ITuple" |
            "System.ITupleInternal");
    if !direct && !interface { return None; }
    if arity(&owner).is_none() && !e.owner.generic_args.is_empty() {
        return Some(Err(unsupported(e)));
    }
    if interface {
        let Some(receiver) =
            args.first() else { return Some(Err(unsupported(e))); };
        let actual =
            match vm.value_type(receiver) {
                Ok(t) => t,
                Err(_) => return None,
            };
        match base(vm, &actual) {
            Ok(Some(_)) => {}
            Ok(None) => return None,
            Err(err) => return Some(Err(err.into())),
        }
    }
    Some(scoped(vm, args, |vm| execute(vm, e, args, &owner)))
}

fn execute(vm: &mut Runtime, e: &ExternalMethod, args: &[Value], owner: &str)
    -> VmResult<Option<Value>> {
    vm.comparer_work()?;
    if owner == "System.TupleExtensions" { return extensions(vm, e, args); }
    if owner == "System.Tuple" {
        let count = e.method_args.len();
        if e.name != "Create" || !(1..=8).contains(&count) {
            return Err(unsupported(e));
        }
        let ty = chain_type(vm, "System.Tuple", &e.method_args)?;
        if !shape(vm, e, args, false, &parameters(&e.method_args), &ty, count)
            {
            return Err(unsupported(e));
        }
        return Ok(Some(build_chain(vm, &ty, args, false)?));
    }
    if !e.signature.has_this || args.is_empty() ||
            arity(owner).is_some_and(|n| n != e.owner.generic_args.len()) {
        return Err(unsupported(e));
    }
    if e.name == ".ctor" && arity(owner).is_some() {
        if !shape(vm, e, args, true, &parameters(&e.owner.generic_args),
                    &TypeHandle::builtin(1), 0) {
            return Err(unsupported(e));
        }
        if e.owner.generic_args.len() == 8 {
            let rest = vm.deref(&args[8])?;
            let valid =
                if matches!(rest, Value::Null) {
                    false
                } else {
                    let actual = vm.value_type(&rest)?;
                    base(vm, &actual)?.is_some()
                };
            if !valid {
                return Err(vm.reflection_instantiation_error("System.ArgumentException",
                            "The last element of an eight element tuple must be a Tuple.",
                            None));
            }
        }
        let object = vm.deref(&args[0])?.as_object()?;
        let mut data = vm.heap.get(object)?.clone();
        let ObjectData::Instance { fields, .. } =
            &mut data else {
                return Err(invalid("tuple constructor receiver").into());
            };
        for (n, value) in args[1..].iter().enumerate() {
            fields.insert(field(&e.owner, n), value.clone());
        }
        vm.heap.replace_data(object, data)?;
        return Ok(None);
    }
    let (ty, values) = required(vm, &args[0])?;
    if arity(owner).is_some() && ty != e.owner { return Err(unsupported(e)); }
    let structural =
        owner == "System.Collections.IStructuralComparable" ||
            owner == "System.Collections.IStructuralEquatable";
    let object = TypeHandle::builtin(28);
    let int = TypeHandle::builtin(8);
    let boolean = TypeHandle::builtin(2);
    if let Some(index) =
            e.name.strip_prefix("get_Item").and_then(|s|
                    s.parse::<usize>().ok()) {
        if arity(owner).is_some() &&
                    (1..=values.len().min(7)).contains(&index) &&
                shape(vm, e, args, true, &[], &ty.generic_args[index - 1], 0)
            {
            return Ok(Some(values[index - 1].clone()));
        }
        return Err(unsupported(e));
    }
    match e.name.as_str() {
        "get_Rest" if arity(owner) == Some(8) => {
            if !shape(vm, e, args, true, &[], &ty.generic_args[7], 0) {
                return Err(unsupported(e));
            }
            Ok(Some(values[7].clone()))
        }
        "get_Length" if owner == "System.Runtime.CompilerServices.ITuple" => {
            if !shape(vm, e, args, true, &[], &int, 0) {
                return Err(unsupported(e));
            }
            Ok(Some(Value::I32(length(vm, &args[0])? as i32)))
        }
        "get_Item" if owner == "System.Runtime.CompilerServices.ITuple" => {
            if !shape(vm, e, args, true, &[(int.clone(), false)], &object, 0)
                {
                return Err(unsupported(e));
            }
            let index = args[1].as_i32()?;
            if index < 0 {
                return Err(managed("System.IndexOutOfRangeException",
                                "tuple index").into());
            }
            Ok(Some(item(vm, &args[0], index as usize)?))
        }
        "Equals" if
            arity(owner).is_some() ||
                owner == "System.Collections.IStructuralEquatable" => {
            let mut ps = vec![(object, false)];
            if structural {
                ps.push((vm.builtin_type("System.Collections.IEqualityComparer"),
                        false));
            }
            if !shape(vm, e, args, true, &ps, &boolean, 0) {
                return Err(unsupported(e));
            }
            let comparer = if structural { Some(&args[2]) } else { None };
            Ok(Some(Value::I32(compare(vm, &args[0], &args[1], comparer,
                                false)?)))
        }
        "CompareTo" if
            owner == "System.IComparable" ||
                owner == "System.Collections.IStructuralComparable" => {
            let mut ps = vec![(object, false)];
            if structural {
                ps.push((vm.builtin_type("System.Collections.IComparer"),
                        false));
            }
            if !shape(vm, e, args, true, &ps, &int, 0) {
                return Err(unsupported(e));
            }
            let comparer = if structural { Some(&args[2]) } else { None };
            Ok(Some(Value::I32(compare(vm, &args[0], &args[1], comparer,
                                true)?)))
        }
        "GetHashCode" if
            arity(owner).is_some() ||
                    owner == "System.Collections.IStructuralEquatable" ||
                owner == "System.ITupleInternal" => {
            let supplied = structural || owner == "System.ITupleInternal";
            let ps =
                if supplied {
                    vec![(vm.builtin_type("System.Collections.IEqualityComparer"),
                        false)]
                } else { vec![] };
            if !shape(vm, e, args, true, &ps, &int, 0) {
                return Err(unsupported(e));
            }
            Ok(Some(Value::I32(hash_inner(vm, &args[0],
                                if supplied { Some(&args[1]) } else { None })?)))
        }
        "ToString" if arity(owner).is_some() => {
            if !shape(vm, e, args, true, &[], &TypeHandle::builtin(14), 0) {
                return Err(unsupported(e));
            }
            let result = text_inner(vm, &args[0])?;
            Ok(Some(Value::Object(vm.string_utf16(result)?)))
        }
        _ => Err(unsupported(e)),
    }
}

fn component(vm: &mut Runtime, value: &Value, ty: &TypeHandle)
    -> Result<Value> {
    let value = vm.box_for_type(value.clone(), ty)?;
    vm.transient_roots.push(value.clone());
    Ok(value)
}
fn comparison_callback(vm: &mut Runtime, left: &Value, right: &Value,
    comparer: Option<&Value>, order: bool) -> VmResult<i32> {
    if let Some(comparer) = comparer {
        if matches!(comparer, Value::Null) {
            return Err(managed("System.NullReferenceException",
                            "tuple comparer").into());
        }
        return Ok(vm.linq_interface(comparer.clone(),
                                        if order {
                                            "System.Collections.IComparer"
                                        } else { "System.Collections.IEqualityComparer" }, vec![],
                                        if order { "Compare" } else { "Equals" },
                                        vec![TypeSig::Object, TypeSig::Object],
                                        if order { TypeSig::I4 } else { TypeSig::Bool },
                                        &[left.clone(),
                                                    right.clone()])?.ok_or_else(||
                                    invalid("tuple comparer returned void"))?.as_i32()?);
    }
    if order {
        vm.linq_compare(&TypeHandle::builtin(28), left, right, &Value::Null)
    } else { vm.comparer_object_equal(left, right).map(i32::from) }
}
fn compare(vm: &mut Runtime, left: &Value, right: &Value,
    comparer: Option<&Value>, order: bool) -> VmResult<i32> {
    if matches!(right, Value::Null) { return Ok(i32::from(order)); }
    let (ty, _) = required(vm, left)?;
    if parts(vm, right)?.is_none_or(|(other, _)| other != ty) {
        return if order {
                Err(vm.completion_parameter_error("System.ArgumentException",
                        "other"))
            } else { Ok(0) };
    }
    for n in 0..ty.generic_args.len() {
        vm.comparer_work()?;
        // Both reference objects remain live; each component is read in order.
        let (_, a) = required(vm, left)?;
        let (_, b) = required(vm, right)?;
        let mark = vm.transient_roots.len();
        vm.transient_roots.extend([a[n].clone(), b[n].clone()]);
        let result =
            (||
                        {
                            let a = component(vm, &a[n], &ty.generic_args[n])?;
                            let b = component(vm, &b[n], &ty.generic_args[n])?;
                            comparison_callback(vm, &a, &b, comparer, order)
                        })();
        vm.transient_roots.truncate(mark);
        let result = result?;
        if order && result != 0 || !order && result == 0 {
            return Ok(result);
        }
    }
    Ok(i32::from(!order))
}
fn length(vm: &mut Runtime, value: &Value) -> VmResult<usize> {
    let mut current = value.clone();
    let mut seen = HashSet::default();
    let mut count = 0usize;
    loop {
        vm.comparer_work()?;
        if !seen.insert(current.as_object()?) {
            return Err(Error::ResourceLimit("cyclic reference tuple Rest".into()).into());
        }
        let (_, values) = required(vm, &current)?;
        count =
            count.checked_add(values.len().min(7)).filter(|n|
                            *n <=
                                i32::MAX as
                                    usize).ok_or_else(||
                        Error::ResourceLimit("reference tuple length overflow".into()))?;
        if values.len() != 8 { return Ok(count); }
        current = values[7].clone();
    }
}
fn item(vm: &mut Runtime, value: &Value, mut index: usize)
    -> VmResult<Value> {
    let mut current = value.clone();
    let mut seen = HashSet::default();
    loop {
        vm.comparer_work()?;
        if !seen.insert(current.as_object()?) {
            return Err(Error::ResourceLimit("cyclic reference tuple Rest".into()).into());
        }
        let (ty, values) = required(vm, &current)?;
        if index < values.len().min(7) {
            return Ok(component(vm, &values[index],
                            &ty.generic_args[index])?);
        }
        if values.len() != 8 {
            return Err(managed("System.IndexOutOfRangeException",
                            "tuple index").into());
        }
        index -= 7;
        current = values[7].clone();
    }
}
fn combine(h: &[i32]) -> i32 {
    let mix = |a: i32, b: i32| a.wrapping_mul(33) ^ b;
    match h.len() {
        1 => h[0],
        2 => mix(h[0], h[1]),
        3 => mix(combine(&h[..2]), h[2]),
        4 => mix(combine(&h[..2]), combine(&h[2..])),
        5..=8 => mix(combine(&h[..4]), combine(&h[4..])),
        _ =>
            unreachable!("a reference tuple hashes one through eight values"),
    }
}
fn hash_component(vm: &mut Runtime, value: &Value, ty: &TypeHandle,
    comparer: Option<&Value>) -> VmResult<i32> {
    let value = component(vm, value, ty)?;
    if let Some(comparer) = comparer {
        if matches!(comparer, Value::Null) {
            return Err(managed("System.NullReferenceException",
                            "tuple comparer").into());
        }
        return Ok(vm.linq_interface(comparer.clone(),
                                        "System.Collections.IEqualityComparer", vec![],
                                        "GetHashCode", vec![TypeSig::Object], TypeSig::I4,
                                        &[value])?.ok_or_else(||
                                    invalid("tuple hash returned void"))?.as_i32()?);
    }
    vm.modern_hash(&value, &TypeHandle::builtin(28))
}
fn hash_inner(vm: &mut Runtime, value: &Value, comparer: Option<&Value>)
    -> VmResult<i32> {
    let mut current = value.clone();
    let mut seen = HashSet::default();
    loop {
        vm.comparer_work()?;
        if !seen.insert(current.as_object()?) {
            return Err(Error::ResourceLimit("cyclic reference tuple hash".into()).into());
        }
        let (ty, values) = required(vm, &current)?;
        let rest =
            if values.len() == 8 { Some(values[7].clone()) } else { None };
        let rest_length =
            rest.as_ref().map(|r| length(vm, r)).transpose()?.unwrap_or(0);
        if rest_length >= 8 { current = rest.unwrap(); continue; }
        let start = if rest.is_some() { rest_length - 1 } else { 0 };
        let mut hashes = Vec::with_capacity(8);
        if let Some(rest) = &rest { vm.transient_roots.push(rest.clone()); }
        for n in start..values.len().min(7) {
            vm.comparer_work()?;
            let (_, live) = required(vm, &current)?;
            hashes.push(hash_component(vm, &live[n], &ty.generic_args[n],
                        comparer)?);
        }
        if let Some(rest) = rest {
            // A Rest with fewer than eight logical elements is terminal.
            let (rty, rvalues) = required(vm, &rest)?;
            let mut rh = Vec::with_capacity(rvalues.len());
            for n in 0..rvalues.len() {
                let (_, live) = required(vm, &rest)?;
                rh.push(hash_component(vm, &live[n], &rty.generic_args[n],
                            comparer)?);
            }
            hashes.push(combine(&rh));
        }
        return Ok(combine(&hashes));
    }
}
fn append(vm: &mut Runtime, out: &mut Vec<u16>, text: &[u16])
    -> VmResult<()> {
    let total =
        out.len().checked_add(text.len()).ok_or_else(||
                    Error::ResourceLimit("tuple text length overflow".into()))?;
    vm.heap.check_string_allocation(total)?;
    out.try_reserve(text.len()).map_err(|_|
                managed("System.OutOfMemoryException",
                    "tuple text allocation"))?;
    out.extend_from_slice(text);
    Ok(())
}
fn text_inner(vm: &mut Runtime, value: &Value) -> VmResult<Vec<u16>> {
    let mut output = Vec::new();
    append(vm, &mut output, &[b'(' as u16])?;
    let mut current = value.clone();
    let mut first = true;
    let mut seen = HashSet::default();
    loop {
        vm.comparer_work()?;
        if !seen.insert(current.as_object()?) {
            return Err(Error::ResourceLimit("cyclic reference tuple text".into()).into());
        }
        let (ty, values) = required(vm, &current)?;
        for n in 0..values.len().min(7) {
            if !first { append(vm, &mut output, &[44, 32])?; }
            first = false;
            let (_, live) = required(vm, &current)?;
            let value = component(vm, &live[n], &ty.generic_args[n])?;
            let text = vm.intrinsic_text(&value, true)?;
            append(vm, &mut output, &text)?;
        }
        if values.len() != 8 { break; }
        current = required(vm, &current)?.1[7].clone();
    }
    append(vm, &mut output, &[b')' as u16])?;
    Ok(output)
}
pub(crate) fn hash(vm: &mut Runtime, value: &Value) -> VmResult<Option<i32>> {
    let Ok(actual) = vm.value_type(value) else { return Ok(None); };
    if !actual.is_builtin() || arity(&vm.base_type_name(&actual)?).is_none() {
        return Ok(None);
    }
    scoped(vm, std::slice::from_ref(value),
            |vm| hash_inner(vm, value, None)).map(Some)
}
pub(crate) fn equal(vm: &mut Runtime, left: &Value, right: &Value)
    -> VmResult<Option<bool>> {
    let Ok(actual) = vm.value_type(left) else { return Ok(None); };
    if !actual.is_builtin() || arity(&vm.base_type_name(&actual)?).is_none() {
        return Ok(None);
    }
    scoped(vm, &[left.clone(), right.clone()],
            |vm| compare(vm, left, right, None, false)).map(|v| Some(v != 0))
}
pub(crate) fn text(vm: &mut Runtime, value: &Value)
    -> VmResult<Option<Vec<u16>>> {
    let Ok(actual) = vm.value_type(value) else { return Ok(None); };
    if !actual.is_builtin() || arity(&vm.base_type_name(&actual)?).is_none() {
        return Ok(None);
    }
    scoped(vm, std::slice::from_ref(value),
            |vm| text_inner(vm, value)).map(Some)
}

fn chain_type(vm: &mut Runtime, family: &str, flat: &[TypeHandle])
    -> Result<TypeHandle> {
    if flat.is_empty() || flat.len() > 21 {
        return Err(invalid("tuple extension arity"));
    }
    let mut ty = vm.builtin_type(&format!("{family}`{}", flat.len().min(8)));
    ty.generic_args = (flat[..flat.len().min(7)].to_vec()).into();
    if flat.len() > 7 {
        ty.generic_args.push(chain_type(vm, family, &flat[7..])?);
    }
    Ok(ty)
}
fn build_chain(vm: &mut Runtime, ty: &TypeHandle, flat: &[Value],
    value_type: bool) -> Result<Value> {
    let mut values = flat[..flat.len().min(7)].to_vec();
    if flat.len() > 7 {
        values.push(build_chain(vm, &ty.generic_args[7], &flat[7..],
                    value_type)?);
    }
    if value_type {
        vm.tuple_value(ty, &values)
    } else { make(vm, ty.clone(), values) }
}
fn flatten(vm: &mut Runtime, value: &Value, value_type: bool, count: usize)
    -> VmResult<Vec<Value>> {
    let mut current = value.clone();
    let mut result = Vec::with_capacity(count);
    while result.len() < count {
        vm.comparer_work()?;
        let values =
            if value_type {
                vm.tuple_values(&current)?
            } else { required(vm, &current)?.1 };
        let direct = values.len().min(7);
        if result.len() + direct > count {
            return Err(invalid("tuple extension input shape").into());
        }
        result.extend_from_slice(&values[..direct]);
        if values.len() == 8 {
            current = values[7].clone();
        } else if result.len() != count {
            return Err(invalid("tuple extension input length").into());
        }
    }
    Ok(result)
}
fn extensions(vm: &mut Runtime, e: &ExternalMethod, args: &[Value])
    -> VmResult<Option<Value>> {
    let count = e.method_args.len();
    if !(1..=21).contains(&count) { return Err(unsupported(e)); }
    let reference = chain_type(vm, "System.Tuple", &e.method_args)?;
    let value_type = chain_type(vm, "System.ValueTuple", &e.method_args)?;
    match e.name.as_str() {
        "ToTuple" | "ToValueTuple" => {
            let to_reference = e.name == "ToTuple";
            let (input, output) =
                if to_reference {
                    (&value_type, &reference)
                } else { (&reference, &value_type) };
            if !shape(vm, e, args, false, &[(input.clone(), false)], output,
                        count) {
                return Err(unsupported(e));
            }
            let flat = flatten(vm, &args[0], to_reference, count)?;
            vm.transient_roots.extend_from_slice(&flat);
            Ok(Some(build_chain(vm, output, &flat, !to_reference)?))
        }
        "Deconstruct" => {
            let mut ps = vec![(reference, false)];
            ps.extend(e.method_args.iter().cloned().map(|ty| (ty, true)));
            if !shape(vm, e, args, false, &ps, &TypeHandle::builtin(1), count)
                {
                return Err(unsupported(e));
            }
            let flat = flatten(vm, &args[0], false, count)?;
            for (out, value) in args[1..].iter().zip(flat) {
                let Value::ByRef(out) =
                    out else {
                        return Err(invalid("tuple deconstruction destination").into());
                    };
                vm.write_byref(out, value)?;
            }
            Ok(None)
        }
        _ => Err(unsupported(e)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn static_spoofs_and_open_tuple_constructors_reject_without_heap_publication() {
        let mut vm = Runtime::new();
        let mut tuple = vm.builtin_type("System.Tuple`1");
        tuple.generic_args = vec![TypeHandle::builtin(8)];
        let method =
            ExternalMethod {
                owner: tuple,
                name: "get_Item1".into(),
                signature: MethodSig {
                    has_this: false,
                    explicit_this: false,
                    generic_arity: 0,
                    params: vec![],
                    return_type: TypeSig::I4,
                    calling_convention: 0,
                    sentinel: None,
                },
                assembly: usize::MAX,
                method_args: vec![],
                method_token: None,
            };
        let mark = vm.transient_roots.len();
        let allocated = vm.heap.stats().allocated_objects;
        assert!(matches!(call(&mut vm, &method, &[]),
        Some(Err(Trap::Error(Error::Unsupported(_))))));
        assert_eq!(vm.transient_roots.len(), mark);
        assert_eq!(vm.heap.stats().allocated_objects, allocated);
        let mut malformed = method;
        malformed.owner.generic_args.clear();
        malformed.name = ".ctor".into();
        malformed.signature.has_this = true;
        malformed.signature.return_type = TypeSig::Void;
        assert!(matches!(call(&mut vm, &malformed, &[Value::Null]),
        Some(Err(Trap::Error(Error::Unsupported(_))))));
        assert_eq!(vm.transient_roots.len(), mark);
        assert_eq!(vm.heap.stats().allocated_objects, allocated);
    }

    #[test]
    fn nongeneric_tuple_owners_reject_type_arguments_without_heap_publication() {
        let mut vm = Runtime::new();
        let tuple_type = vm.builtin_type("System.Tuple`1");
        let value_tuple_type = vm.builtin_type("System.ValueTuple`1");
        let tuple_signature = TypeSig::GenericInst {
            is_value_type: false,
            base: tuple_type.token,
            args: vec![TypeSig::MVar(0)],
        };
        let factory = ExternalMethod {
            owner: vm.builtin_type("System.Tuple"),
            name: "Create".into(),
            signature: MethodSig {
                has_this: false,
                explicit_this: false,
                generic_arity: 1,
                params: vec![TypeSig::MVar(0)],
                return_type: tuple_signature.clone(),
                calling_convention: 0,
                sentinel: None,
            },
            assembly: usize::MAX,
            method_args: vec![TypeHandle::builtin(8)],
            method_token: None,
        };
        let tuple = call(&mut vm, &factory, &[Value::I32(7)]).unwrap().unwrap().unwrap();
        let _root = vm.heap.root(tuple.as_object().unwrap()).unwrap();
        let mut extension = factory.clone();
        extension.owner = vm.builtin_type("System.TupleExtensions");
        extension.name = "ToValueTuple".into();
        extension.signature.params = vec![tuple_signature];
        extension.signature.return_type = TypeSig::GenericInst {
            is_value_type: true,
            base: value_tuple_type.token,
            args: vec![TypeSig::MVar(0)],
        };
        let mut methods = vec![(factory, vec![Value::I32(7)]), (extension, vec![tuple.clone()])];
        for (owner, name, returned, extra) in [
            ("System.Collections.IStructuralComparable", "CompareTo", TypeSig::I4, Some("System.Collections.IComparer")),
            ("System.Collections.IStructuralEquatable", "Equals", TypeSig::Bool, Some("System.Collections.IEqualityComparer")),
            ("System.IComparable", "CompareTo", TypeSig::I4, None),
            ("System.Runtime.CompilerServices.ITuple", "get_Length", TypeSig::I4, None),
            ("System.ITupleInternal", "GetHashCode", TypeSig::I4, Some("System.Collections.IEqualityComparer")),
        ] {
            let mut params = Vec::new();
            let mut arguments = vec![tuple.clone()];
            if name == "CompareTo" || name == "Equals" {
                params.push(TypeSig::Object);
                arguments.push(Value::Null);
            }
            if let Some(extra) = extra {
                params.push(TypeSig::Class(vm.builtin_type(extra).token));
                arguments.push(Value::Null);
            }
            methods.push((ExternalMethod {
                owner: vm.builtin_type(owner),
                name: name.into(),
                signature: MethodSig {
                    has_this: true,
                    explicit_this: false,
                    generic_arity: 0,
                    params,
                    return_type: returned,
                    calling_convention: 0,
                    sentinel: None,
                },
                assembly: usize::MAX,
                method_args: vec![],
                method_token: None,
            }, arguments));
        }
        for (mut method, arguments) in methods {
            method.owner.generic_args.push(TypeHandle::builtin(8));
            let allocated = vm.heap.stats().allocated_objects;
            let roots = vm.transient_roots.clone();
            let thread_statics = vm.thread_statics.clone();
            let result = call(&mut vm, &method, &arguments).unwrap();
            assert!(matches!(result, Err(Trap::Error(Error::Unsupported(_)))), "{}: {result:?}", method.name);
            assert_eq!(allocated, vm.heap.stats().allocated_objects);
            assert_eq!(roots, vm.transient_roots);
            assert_eq!(thread_statics, vm.thread_statics);
        }
        assert_eq!(required(&mut vm, &tuple).unwrap().1, vec![Value::I32(7)]);
    }
}
