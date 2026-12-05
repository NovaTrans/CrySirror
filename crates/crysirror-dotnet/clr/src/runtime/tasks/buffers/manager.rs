//! MemoryManager views keep the manager, not a snapshot of its last GetSpan.
//! Virtual calls and their guest exceptions use the normal interpreter bridge.
use super::*;

const MANAGER: &str = "System.Buffers.MemoryManager`1";
const OWNER: &str = "System.Buffers.IMemoryOwner`1";
const PINNABLE: &str = "System.Buffers.IPinnable";
const MARSHAL: &str = "System.Runtime.InteropServices.MemoryMarshal";

pub(super) fn parents(name: &str, ty: &TypeHandle) -> Vec<(&'static str, Vec<TypeHandle>)> {
    match name {
        MANAGER if ty.generic_args.len() == 1 => vec![
            (OWNER, (ty.generic_args.clone()).into()),
            (PINNABLE, vec![]),
            ("System.IDisposable", vec![]),
        ],
        OWNER if ty.generic_args.len() == 1 => vec![("System.IDisposable", vec![])],
        _ => vec![],
    }
}

pub(super) fn owner_type(vm: &mut Runtime, value: &Value) -> Result<Option<TypeHandle>> {
    if matches!(value, Value::Null) {
        return Ok(None);
    }
    let mut ty = vm.value_type(value)?;
    let mut visited = std::collections::HashSet::new();
    loop {
        if !visited.insert(ty.clone()) {
            return Err(Error::TypeLoad("cyclic MemoryManager base type".into()));
        }
        if ty.is_builtin() {
            return Ok(
                (vm.base_type_name(&ty)? == MANAGER && ty.generic_args.len() == 1).then_some(ty),
            );
        }
        let definition = vm.assembly(ty.assembly)?.type_def(ty.token)?.clone();
        let Some(base) = definition.extends else {
            return Ok(None);
        };
        ty = vm.resolve_type(ty.assembly, base, &ty.generic_args, &[])?;
    }
}

fn write_out(vm: &mut Runtime, address: &Value, value: Value) -> Result<()> {
    let Value::ByRef(reference) = address else {
        return Err(invalid(
            "MemoryMarshal out parameter requires a managed reference",
        ));
    };
    vm.write_byref(reference, value)
}

fn dispose(vm: &mut Runtime, receiver: &Value, manager: TypeHandle) -> VmResult<Option<Value>> {
    let _root = vm.heap.root(receiver.as_object()?)?;
    vm.async_interface_call(
        receiver.clone(),
        manager,
        "Dispose",
        &[TypeHandle::builtin(2)],
        TypeHandle::builtin(1),
        &[Value::I32(1)],
    )?;
    // Suppression happens only after the user override returns successfully.
    let gc = ExternalMethod {
        owner: vm.builtin_type("System.GC"),
        name: "SuppressFinalize".into(),
        signature: MethodSig {
            has_this: false,
            explicit_this: false,
            calling_convention: 0,
            generic_arity: 0,
            params: vec![TypeSig::Object],
            return_type: TypeSig::Void,
            sentinel: None,
        },
        assembly: usize::MAX,
        method_args: vec![],
        method_token: None,
    };
    vm.gc_call(&gc, &[receiver.clone()])
}

pub(super) fn call(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    name: &str,
) -> Option<VmResult<Option<Value>>> {
    if name == MARSHAL
        && matches!(
            e.name.as_str(),
            "AsMemory" | "TryGetMemoryManager" | "TryGetArray" | "TryGetString"
        )
    {
        return Some(marshal(vm, e, args));
    }
    if name != MANAGER && !matches!(name, OWNER | PINNABLE | "System.IDisposable") {
        return None;
    }
    if !e.signature.has_this || args.is_empty() {
        return None;
    }
    let manager = match owner_type(vm, &args[0]) {
        Ok(Some(ty)) => ty,
        Ok(None) => {
            return if name == MANAGER {
                Some(Err(unsupported(e)))
            } else {
                None
            }
        }
        Err(error) => return Some(Err(error.into())),
    };
    Some(invoke(vm, e, args, name, manager))
}

fn invoke(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    name: &str,
    manager: TypeHandle,
) -> VmResult<Option<Value>> {
    if !e.owner.is_builtin() {
        return Err(unsupported(e));
    }
    let int = TypeHandle::builtin(8);
    let void = TypeHandle::builtin(1);
    let memory = vm.async_named_type(MEMORY, &manager.generic_args);
    if name == "System.IDisposable" {
        if e.name != "Dispose" || !shape(vm, e, args, true, 0, &[], &void) {
            return Err(unsupported(e));
        }
        return dispose(vm, &args[0], manager);
    }
    if name == OWNER {
        if e.owner.generic_args != manager.generic_args
            || e.name != "get_Memory"
            || !shape(vm, e, args, true, 0, &[], &memory)
        {
            return Err(unsupported(e));
        }
        return vm.async_interface_call(args[0].clone(), manager, "get_Memory", &[], memory, &[]);
    }
    if name == PINNABLE {
        let returned = vm.builtin_type("System.Buffers.MemoryHandle");
        return match e.name.as_str() {
            "Pin" if shape(vm, e, args, true, 0, &[int.clone()], &returned) => vm
                .async_interface_call(
                    args[0].clone(),
                    manager,
                    "Pin",
                    &[int],
                    returned,
                    &args[1..],
                ),
            "Unpin" if shape(vm, e, args, true, 0, &[], &void) => {
                vm.async_interface_call(args[0].clone(), manager, "Unpin", &[], void, &[])
            }
            _ => Err(unsupported(e)),
        };
    }
    if e.owner != manager {
        return Err(unsupported(e));
    }
    match e.name.as_str() {
        ".ctor" if shape(vm, e, args, true, 0, &[], &void) => Ok(None),
        "get_Memory" if shape(vm, e, args, true, 0, &[], &memory) => {
            let _root = vm.heap.root(args[0].as_object()?)?;
            let span_type = vm.async_named_type("System.Span`1", &manager.generic_args);
            let span = vm
                .async_interface_call(
                    args[0].clone(),
                    manager,
                    "GetSpan",
                    &[],
                    span_type.clone(),
                    &[],
                )?
                .ok_or_else(|| invalid("MemoryManager.GetSpan returned void"))?;
            let (actual, _, _, length) = vm.span_parts(&span)?;
            if actual != span_type {
                return Err(invalid("MemoryManager.GetSpan result type").into());
            }
            Ok(Some(view(vm, &memory, args[0].clone(), 0, length)))
        }
        "CreateMemory" => {
            let parameters = vec![int; args.len().saturating_sub(1)];
            if !matches!(parameters.len(), 1 | 2)
                || !shape(vm, e, args, true, 0, &parameters, &memory)
            {
                return Err(unsupported(e));
            }
            let (start, length) = if args.len() == 2 {
                (0, args[1].as_i32()?)
            } else {
                (args[1].as_i32()?, args[2].as_i32()?)
            };
            if start < 0 || length < 0 {
                return Err(managed(
                    "System.ArgumentOutOfRangeException",
                    "negative memory bounds",
                )
                .into());
            }
            // Do not call GetSpan here. Bounds are checked against the current
            // buffer when Span is requested; managers may change that buffer.
            Ok(Some(view(vm, &memory, args[0].clone(), start, length)))
        }
        "TryGetArray" => {
            let segment = vm.async_named_type(array_segment::SEGMENT, &manager.generic_args);
            let byref = vm.compound_type(segment.clone(), CompoundTypeKind::ByRef)?;
            if !shape(vm, e, args, true, 0, &[byref], &TypeHandle::builtin(2)) {
                return Err(unsupported(e));
            }
            let default = vm.default_value(&segment)?;
            write_out(vm, &args[1], default)?;
            Ok(Some(Value::I32(0)))
        }
        // GetSpan, Pin, Unpin and Dispose(bool) are abstract. Never synthesize
        // success if a malformed type lacks the required managed override.
        _ => Err(unsupported(e)),
    }
}

fn marshal(vm: &mut Runtime, e: &ExternalMethod, args: &[Value]) -> VmResult<Option<Value>> {
    if !e.owner.is_builtin() || !e.owner.generic_args.is_empty() {
        return Err(unsupported(e));
    }
    let element = if e.name == "TryGetString" {
        TypeHandle::builtin(3)
    } else {
        e.method_args
            .first()
            .cloned()
            .ok_or_else(|| unsupported(e))?
    };
    let readonly = vm.async_named_type(READ_ONLY, std::slice::from_ref(&element));
    let boolean = TypeHandle::builtin(2);
    let int_ref = vm.compound_type(TypeHandle::builtin(8), CompoundTypeKind::ByRef)?;
    match e.name.as_str() {
        "AsMemory" => {
            let memory = vm.async_named_type(MEMORY, std::slice::from_ref(&element));
            if !shape(vm, e, args, false, 1, &[readonly.clone()], &memory) {
                return Err(unsupported(e));
            }
            let (actual, owner, start, length) = vm.memory_parts(&args[0])?;
            if actual != readonly {
                return Err(unsupported(e));
            }
            Ok(Some(view(vm, &memory, owner, start, length)))
        }
        "TryGetMemoryManager" => {
            if e.method_args.len() != 2 || !matches!(args.len(), 2 | 4) {
                return Err(unsupported(e));
            }
            let requested = e.method_args[1].clone();
            let manager_ref = vm.compound_type(requested.clone(), CompoundTypeKind::ByRef)?;
            let mut params = vec![readonly.clone(), manager_ref];
            if args.len() == 4 {
                params.extend([int_ref.clone(), int_ref]);
            }
            if !shape(vm, e, args, false, 2, &params, &boolean) {
                return Err(unsupported(e));
            }
            let (actual, owner, start, length) = vm.memory_parts(&args[0])?;
            if actual != readonly {
                return Err(unsupported(e));
            }
            let base = vm.async_named_type(MANAGER, std::slice::from_ref(&element));
            if !vm.type_assignable(&requested, &base)? {
                return Err(unsupported(e));
            }
            let matched = if matches!(owner, Value::Null) {
                false
            } else {
                let actual = vm.value_type(&owner)?;
                vm.type_assignable(&actual, &requested)?
            };
            // Preserve aliasing of out arguments by assigning in declaration order.
            write_out(vm, &args[1], if matched { owner } else { Value::Null })?;
            if args.len() == 4 {
                write_out(vm, &args[2], Value::I32(if matched { start } else { 0 }))?;
                write_out(vm, &args[3], Value::I32(if matched { length } else { 0 }))?;
            }
            Ok(Some(Value::I32(i32::from(matched))))
        }
        "TryGetString" => {
            let string_ref = vm.compound_type(TypeHandle::builtin(14), CompoundTypeKind::ByRef)?;
            if !shape(
                vm,
                e,
                args,
                false,
                0,
                &[readonly.clone(), string_ref, int_ref.clone(), int_ref],
                &boolean,
            ) {
                return Err(unsupported(e));
            }
            let (actual, owner, start, length) = vm.memory_parts(&args[0])?;
            if actual != readonly {
                return Err(unsupported(e));
            }
            let matched = matches!(&owner,Value::Object(object) if matches!(vm.heap.get(*object)?,ObjectData::String(_)));
            write_out(vm, &args[1], if matched { owner } else { Value::Null })?;
            write_out(vm, &args[2], Value::I32(if matched { start } else { 0 }))?;
            write_out(vm, &args[3], Value::I32(if matched { length } else { 0 }))?;
            Ok(Some(Value::I32(i32::from(matched))))
        }
        "TryGetArray" => {
            let segment_type =
                vm.async_named_type(array_segment::SEGMENT, std::slice::from_ref(&element));
            let segment_ref = vm.compound_type(segment_type.clone(), CompoundTypeKind::ByRef)?;
            if !shape(
                vm,
                e,
                args,
                false,
                1,
                &[readonly.clone(), segment_ref.clone()],
                &boolean,
            ) {
                return Err(unsupported(e));
            }
            let (actual, _, _, _) = vm.memory_parts(&args[0])?;
            if actual != readonly {
                return Err(unsupported(e));
            }
            let found = vm.memory_try_get_array(&args[0])?;
            let success = found.is_some();
            let value = match found {
                Some((array, offset, count)) => view(vm, &segment_type, array, offset, count),
                None => vm.default_value(&segment_type)?,
            };
            write_out(vm, &args[1], value)?;
            Ok(Some(Value::I32(i32::from(success))))
        }
        _ => Err(unsupported(e)),
    }
}

impl Runtime {
    /// The real MemoryMarshal extraction protocol, shared with Stream adapters.
    /// A manager is queried before the zero-length fallback, without GetSpan.
    pub(crate) fn memory_try_get_array(
        &mut self,
        memory: &Value,
    ) -> VmResult<Option<(Value, i32, i32)>> {
        let (memory_type, owner, start, length) = self.memory_parts(memory)?;
        let element = memory_type.generic_args[0].clone();
        let segment_type =
            self.async_named_type(array_segment::SEGMENT, std::slice::from_ref(&element));
        let mark = self.transient_roots.len();
        self.transient_roots.push(memory.clone());
        let result = (|| {
            let found = if let Value::Object(object) = &owner {
                if matches!(self.heap.get(*object)?, ObjectData::Array { .. }) {
                    let start = (start as u32 & 0x7fff_ffff) as i32;
                    Some(array_segment::construct(
                        self,
                        &segment_type,
                        owner.clone(),
                        start,
                        length,
                    )?)
                } else if let Some(manager) = owner_type(self, &owner)? {
                    if manager.generic_args != [element.clone()] {
                        return Err(invalid("manager element type").into());
                    }
                    let default = self.default_value(&segment_type)?;
                    let temp = self.heap.allocate(ObjectData::Boxed {
                        ty: segment_type.clone(),
                        value: default,
                    })?;
                    let _temp = self.heap.root(temp)?;
                    let segment_ref =
                        self.compound_type(segment_type.clone(), CompoundTypeKind::ByRef)?;
                    let returned = self
                        .async_interface_call(
                            owner,
                            manager,
                            "TryGetArray",
                            &[segment_ref],
                            TypeHandle::builtin(2),
                            &[Value::ByRef(ManagedByRef::Boxed(temp))],
                        )?
                        .ok_or_else(|| invalid("MemoryManager.TryGetArray returned void"))?
                        .as_i32()?;
                    if returned != 0 {
                        let value = self.read_byref(&ManagedByRef::Boxed(temp))?;
                        let (_, array, offset, _) = array_segment::parts(self, &value)?;
                        Some(array_segment::construct(
                            self,
                            &segment_type,
                            array,
                            offset.wrapping_add(start),
                            length,
                        )?)
                    } else {
                        None
                    }
                } else {
                    None
                }
            } else {
                None
            };
            let found = if found.is_none() && length == 0 {
                Some(array_segment::empty_value(self, &segment_type)?)
            } else {
                found
            };
            match found {
                Some(value) => {
                    let (_, array, offset, count) = array_segment::parts(self, &value)?;
                    Ok(Some((array, offset, count)))
                }
                None => Ok(None),
            }
        })();
        self.transient_roots.truncate(mark);
        result
    }
}
