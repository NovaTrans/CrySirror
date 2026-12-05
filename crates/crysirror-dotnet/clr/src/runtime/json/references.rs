//! Per-operation managed reference identities and the System.Text.Json metadata
//! protocol. No guest address or user Equals/GetHashCode defines identity.
use super::*;

pub(super) const HANDLER: &str = "System.Text.Json.Serialization.ReferenceHandler";
pub(super) const GENERIC_HANDLER: &str = "System.Text.Json.Serialization.ReferenceHandler`1";
pub(super) const RESOLVER: &str = "System.Text.Json.Serialization.ReferenceResolver";
const PRESERVE: &str = "System.Text.Json.Serialization.PreserveReferenceHandler";
const IGNORE: &str = "System.Text.Json.Serialization.IgnoreReferenceHandler";
const IGNORE_RESOLVER: &str = "System.Text.Json.Serialization.IgnoreReferenceResolver";

pub(super) fn parent(name: &str) -> Option<&'static str> {
    match name {
        PRESERVE | IGNORE | GENERIC_HANDLER => Some(HANDLER),
        IGNORE_RESOLVER => Some(RESOLVER),
        _ => None,
    }
}

fn failure(message: &str) -> Error {
    managed("System.Text.Json.JsonException", message)
}

fn singleton(vm: &mut Runtime, name: &str, token: u32) -> Result<Value> {
    let ty = vm.builtin_type(HANDLER);
    let key = field(&ty, token);
    if let Some(value) = vm.statics.get(&key) {
        return Ok(value.clone());
    }
    let ty = vm.builtin_type(name);
    let value = Value::Object(vm.new_object(&ty)?);
    vm.statics.insert(key, value.clone());
    Ok(value)
}

fn generic_resolver(vm: &mut Runtime, handler: &TypeHandle) -> VmResult<Value> {
    let ty = handler.generic_args[0].clone();
    if ty.is_builtin() {
        return Err(Error::Unsupported(
            "intrinsic custom JSON ReferenceResolver constructor".into(),
        )
        .into());
    }
    let definition = vm.assembly(ty.assembly)?.type_def(ty.token)?.clone();
    let token = definition
        .methods
        .iter()
        .find_map(|token| {
            let method = vm.assembly(ty.assembly).ok()?.method(*token).ok()?;
            (method.name == ".ctor"
                && method.flags & 7 == 6
                && method.flags & 0x10 == 0
                && method.signature.params.is_empty())
            .then_some(*token)
        })
        .ok_or_else(|| {
            managed(
                "System.MissingMethodException",
                "ReferenceResolver needs a public parameterless constructor",
            )
        })?;
    let value = Value::Object(vm.new_object(&ty)?);
    vm.transient_roots.push(value.clone());
    vm.invoke_managed(
        MethodHandle {
            assembly: ty.assembly,
            token,
            type_args: (ty.generic_args).into(),
            method_args: (vec![]).into(),
        },
        vec![value.clone()],
    )?;
    Ok(value)
}

pub(super) fn call(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    owner: &str,
    params: &[&str],
    result: &str,
) -> VmResult<Option<Value>> {
    if !e.method_args.is_empty() {
        return Err(unsupported(e));
    }
    let ignore_resolver = if matches!(owner, RESOLVER | IGNORE_RESOLVER) && e.signature.has_this {
        let actual = vm.value_type(&args[0])?;
        vm.base_type_name(&actual)? == IGNORE_RESOLVER
    } else {
        false
    };
    if ignore_resolver
        && matches!(
            (e.name.as_str(), params, result),
            (
                "AddReference",
                ["System.String", "System.Object"],
                "System.Void"
            ) | (
                "GetReference",
                ["System.Object", "System.Boolean&"],
                "System.String"
            ) | ("ResolveReference", ["System.String"], "System.Object")
        )
    {
        return Err(managed(
            "System.InvalidOperationException",
            "Cycle detection does not provide a reference-id resolver",
        )
        .into());
    }
    match (owner, e.name.as_str(), e.signature.has_this, params, result) {
        (HANDLER, "get_Preserve", false, [], HANDLER) => {
            Ok(Some(singleton(vm, PRESERVE, 0xfba0_0102)?))
        }
        (HANDLER, "get_IgnoreCycles", false, [], HANDLER) => {
            Ok(Some(singleton(vm, IGNORE, 0xfba0_0103)?))
        }
        (HANDLER | RESOLVER | GENERIC_HANDLER, ".ctor", true, [], "System.Void") => Ok(None),
        (HANDLER | PRESERVE | IGNORE | GENERIC_HANDLER, "CreateResolver", true, [], RESOLVER) => {
            let actual = vm.value_type(&args[0])?;
            match vm.base_type_name(&actual)?.as_str() {
                IGNORE => {
                    let ty = vm.builtin_type(IGNORE_RESOLVER);
                    Ok(Some(Value::Object(vm.new_object(&ty)?)))
                }
                GENERIC_HANDLER if actual.generic_args.len() == 1 => {
                    generic_resolver(vm, &actual).map(Some)
                }
                PRESERVE => Err(managed(
                    "System.InvalidOperationException",
                    "The preserve resolver requires an operation direction",
                )
                .into()),
                _ => Err(Error::Unsupported(format!(
                    "JSON resolver receiver {} with {} type arguments",
                    vm.type_name(&actual)?,
                    actual.generic_args.len()
                ))
                .into()),
            }
        }
        _ => Err(Error::Unsupported(format!(
            "JSON reference API {owner}::{}({}) -> {result}",
            e.name,
            params.join(",")
        ))
        .into()),
    }
}

enum Mode {
    None,
    Ignore,
    Preserve,
    Custom(Value),
}

pub(super) enum Begin {
    Cycle,
    Existing(Option<Vec<u16>>),
    New {
        id: Option<Vec<u16>>,
        path: Option<ObjectRef>,
    },
}

pub(super) struct State {
    mode: Mode,
    written: HashMap<ObjectRef, Vec<u16>>,
    read: HashMap<Vec<u16>, Value>,
    active: HashSet<ObjectRef>,
    pending: HashSet<Vec<u16>>,
}

impl State {
    pub(super) fn new(vm: &mut Runtime, handler: &Value, writing: bool) -> VmResult<Self> {
        let mode = if matches!(handler, Value::Null) {
            Mode::None
        } else {
            let ty = vm.value_type(handler)?;
            match vm.base_type_name(&ty)?.as_str() {
                PRESERVE if ty.is_builtin() => Mode::Preserve,
                IGNORE if ty.is_builtin() => {
                    if writing {
                        Mode::Ignore
                    } else {
                        Mode::None
                    }
                }
                GENERIC_HANDLER if ty.is_builtin() && ty.generic_args.len() == 1 => {
                    Mode::Custom(generic_resolver(vm, &ty)?)
                }
                _ => {
                    let owner = vm.builtin_type(HANDLER);
                    let resolver_ty = vm.builtin_type(RESOLVER);
                    let resolver = reader::instance_call(
                        vm,
                        &owner,
                        handler.clone(),
                        "CreateResolver",
                        vec![],
                        TypeSig::Class(resolver_ty.token),
                        vec![],
                    )?
                    .ok_or_else(|| invalid("ReferenceHandler.CreateResolver returned void"))?;
                    if matches!(resolver, Value::Null) {
                        return Err(managed(
                            "System.NullReferenceException",
                            "ReferenceHandler returned a null resolver",
                        )
                        .into());
                    }
                    vm.transient_roots.push(resolver.clone());
                    Mode::Custom(resolver)
                }
            }
        };
        Ok(Self {
            mode,
            written: HashMap::default(),
            read: HashMap::default(),
            active: HashSet::default(),
            pending: HashSet::default(),
        })
    }

    pub(super) fn preserving(&self) -> bool {
        matches!(self.mode, Mode::Preserve | Mode::Custom(_))
    }

    pub(super) fn cycle(&self, value: &Value) -> bool {
        matches!(self.mode, Mode::Ignore)
            && matches!(value, Value::Object(object) if self.active.contains(object))
    }

    pub(super) fn begin(
        &mut self,
        vm: &mut Runtime,
        identity: Option<ObjectRef>,
        value: &Value,
        can_preserve: bool,
    ) -> VmResult<Begin> {
        let Some(identity) = identity else {
            return Ok(Begin::New {
                id: None,
                path: None,
            });
        };
        charge(vm, 1)?;
        match &self.mode {
            Mode::Ignore => {
                if self.active.contains(&identity) {
                    return Ok(Begin::Cycle);
                }
                self.active
                    .try_reserve(1)
                    .map_err(|_| managed("System.OutOfMemoryException", "JSON cycle identities"))?;
                self.active.insert(identity);
                vm.transient_roots.push(Value::Object(identity));
                Ok(Begin::New {
                    id: None,
                    path: Some(identity),
                })
            }
            Mode::Preserve if can_preserve => {
                if let Some(id) = self.written.get(&identity) {
                    return Ok(Begin::Existing(Some(id.clone())));
                }
                self.written.try_reserve(1).map_err(|_| {
                    managed("System.OutOfMemoryException", "JSON reference identities")
                })?;
                let index =
                    self.written.len().checked_add(1).ok_or_else(|| {
                        Error::ResourceLimit("JSON reference id exhausted".into())
                    })?;
                let id: Vec<u16> = index.to_string().encode_utf16().collect();
                self.written.insert(identity, id.clone());
                vm.transient_roots.push(Value::Object(identity));
                Ok(Begin::New {
                    id: Some(id),
                    path: None,
                })
            }
            Mode::Custom(resolver) if can_preserve => {
                let resolver = resolver.clone();
                let flag = vm.heap.allocate(ObjectData::Boxed {
                    ty: TypeHandle::builtin(2),
                    value: Value::I32(0),
                })?;
                vm.transient_roots.push(Value::Object(flag));
                let byref = ManagedByRef::Boxed(flag);
                let owner = vm.builtin_type(RESOLVER);
                let id = reader::instance_call(
                    vm,
                    &owner,
                    resolver,
                    "GetReference",
                    vec![TypeSig::Object, TypeSig::ByRef(Box::new(TypeSig::Bool))],
                    TypeSig::String,
                    vec![value.clone(), Value::ByRef(byref.clone())],
                )?
                .ok_or_else(|| invalid("ReferenceResolver.GetReference returned void"))?;
                let id = if matches!(id, Value::Null) {
                    None
                } else {
                    Some(vm.string_value(&id)?)
                };
                if vm.read_byref(&byref)?.as_i32()? != 0 {
                    Ok(Begin::Existing(id))
                } else {
                    Ok(Begin::New { id, path: None })
                }
            }
            _ => Ok(Begin::New {
                id: None,
                path: None,
            }),
        }
    }

    pub(super) fn leave(&mut self, identity: ObjectRef) {
        self.active.remove(&identity);
    }

    pub(super) fn defer(&mut self, vm: &mut Runtime, id: &[u16]) -> Result<()> {
        charge(vm, id.len().saturating_add(1))?;
        self.pending
            .try_reserve(1)
            .map_err(|_| managed("System.OutOfMemoryException", "JSON constructor references"))?;
        if !self.pending.insert(id.to_vec()) {
            return Err(failure("duplicate pending JSON reference id"));
        }
        Ok(())
    }

    pub(super) fn add(&mut self, vm: &mut Runtime, id: Vec<u16>, value: Value) -> VmResult<()> {
        charge(vm, id.len().saturating_add(1))?;
        self.pending.remove(&id);
        vm.transient_roots.push(value.clone());
        match &self.mode {
            Mode::Custom(resolver) => {
                let resolver = resolver.clone();
                let key = string(vm, &id)?;
                vm.transient_roots.push(key.clone());
                let owner = vm.builtin_type(RESOLVER);
                reader::instance_call(
                    vm,
                    &owner,
                    resolver,
                    "AddReference",
                    vec![TypeSig::String, TypeSig::Object],
                    TypeSig::Void,
                    vec![key, value],
                )?;
            }
            Mode::Preserve => {
                if self.read.contains_key(&id) {
                    return Err(failure("duplicate JSON reference id").into());
                }
                self.read
                    .try_reserve(1)
                    .map_err(|_| managed("System.OutOfMemoryException", "JSON read references"))?;
                self.read.insert(id, value);
            }
            _ => return Err(invalid("reference metadata without preserving options").into()),
        }
        Ok(())
    }

    pub(super) fn resolve(
        &mut self,
        vm: &mut Runtime,
        id: &[u16],
        ty: &TypeHandle,
    ) -> VmResult<Value> {
        charge(vm, id.len().saturating_add(1))?;
        if self.pending.contains(id) {
            return Err(managed(
                "System.NotSupportedException",
                "Reference to an object with a pending parameterized constructor",
            )
            .into());
        }
        let value = match &self.mode {
            Mode::Custom(resolver) => {
                let resolver = resolver.clone();
                let key = string(vm, id)?;
                vm.transient_roots.push(key.clone());
                let owner = vm.builtin_type(RESOLVER);
                reader::instance_call(
                    vm,
                    &owner,
                    resolver,
                    "ResolveReference",
                    vec![TypeSig::String],
                    TypeSig::Object,
                    vec![key],
                )?
                .ok_or_else(|| invalid("ReferenceResolver.ResolveReference returned void"))?
            }
            Mode::Preserve => self
                .read
                .get(id)
                .cloned()
                .ok_or_else(|| failure("JSON reference id not found"))?,
            _ => return Err(invalid("JSON reference lookup without preserving options").into()),
        };
        vm.transient_roots.push(value.clone());
        if !vm.value_fits(&value, ty)? {
            return Err(managed(
                "System.InvalidOperationException",
                "JSON reference is not compatible with the requested type",
            )
            .into());
        }
        Ok(value)
    }
}

pub(super) struct Metadata {
    pub id: Option<Vec<u16>>,
    pub reference: Option<Vec<u16>>,
    pub items: Vec<i32>,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Shape {
    Object,
    Sequence,
    Array,
    Value,
    Dynamic,
}

/// Validate metadata ordering before creating the target. DOM's dynamic-object
/// converter only interprets the leading reference property and preserves its
/// raw JSON, whereas a typed object rejects misplaced/reserved metadata.
pub(super) fn scan(
    vm: &mut Runtime,
    element: &Value,
    preserving: bool,
    shape: Shape,
) -> VmResult<Metadata> {
    let (owner, _, node) = dom::node(vm, element)?;
    let kind = int(vm, &node, KIND)?;
    let mut items = if kind == 1 || kind == 2 {
        dom::children(vm, &node)?
    } else {
        Vec::new()
    };
    let mut result = Metadata {
        id: None,
        reference: None,
        items: Vec::new(),
    };
    if !preserving || kind != 1 {
        result.items = items;
        return Ok(result);
    }
    let mut first = 0;
    if let Some(index) = items.first() {
        let child = dom::element(vm, owner.clone(), *index);
        let (_, _, data) = dom::node(vm, &child)?;
        let name = vm.string_value(&get(vm, &data, NAME)?)?;
        if name == "$id".encode_utf16().collect::<Vec<_>>()
            || name == "$ref".encode_utf16().collect::<Vec<_>>()
        {
            if int(vm, &data, KIND)? != 3 {
                return Err(failure("reference metadata must be a string").into());
            }
            let id = vm.string_value(&get(vm, &data, TEXT)?)?;
            if name[1] == u16::from(b'r') {
                if items.len() != 1 || matches!(shape, Shape::Array | Shape::Value) {
                    return Err(failure("invalid reference object").into());
                }
                result.reference = Some(id);
                return Ok(result);
            }
            if shape == Shape::Array {
                return Err(failure("arrays do not support reference metadata").into());
            }
            result.id = Some(id);
            first = 1;
        }
    }
    if shape == Shape::Dynamic {
        result.items = items;
        return Ok(result);
    }
    if shape == Shape::Sequence {
        if result.id.is_none() || items.len() != 2 {
            return Err(failure("preserved collection needs ordered $id and $values").into());
        }
        let child = dom::element(vm, owner, items[1]);
        let (_, _, data) = dom::node(vm, &child)?;
        let name = vm.string_value(&get(vm, &data, NAME)?)?;
        if name != "$values".encode_utf16().collect::<Vec<_>>() || int(vm, &data, KIND)? != 2 {
            return Err(failure("preserved collection has invalid $values").into());
        }
        result.items = dom::children(vm, &data)?;
        return Ok(result);
    }
    for index in &items[first..] {
        charge(vm, 1)?;
        let child = dom::element(vm, owner.clone(), *index);
        let (_, _, data) = dom::node(vm, &child)?;
        let name = vm.string_value(&get(vm, &data, NAME)?)?;
        if name.first() == Some(&u16::from(b'$')) {
            return Err(failure("invalid or misplaced JSON reference metadata").into());
        }
    }
    if first != 0 {
        items.remove(0);
    }
    result.items = items;
    Ok(result)
}
