//! Selected `Queue<T>`, `Stack<T>` and `HashSet<T>` contracts. All stored values,
//! comparers and cursor state live in traced managed fields/arrays.
use super::*;
mod hash_set;
mod object_model;
mod array_list;
mod legacy;

const DATA: u32 = 0xf930_0001;
const COUNT: u32 = 0xf930_0002;
const CAPACITY: u32 = 0xf930_0003;
const VERSION: u32 = 0xf930_0004;
const HEAD: u32 = 0xf930_0005;
const OWNER: u32 = 0xf930_0010;
const POSITION: u32 = 0xf930_0011;
const CURRENT: u32 = 0xf930_0012;
const COMPARER: u32 = 0xf930_0020;
const HASHES: u32 = 0xf930_0021;
const NEXT: u32 = 0xf930_0022;
const BUCKETS: u32 = 0xf930_0023;
const ACTIVE: u32 = 0xf930_0024;
const USED: u32 = 0xf930_0025;
const FREE: u32 = 0xf930_0026;

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Queue,
    Stack,
    Set,
}

fn kind(name: &str) -> Option<Kind> {
    match name {
        "System.Collections.Generic.Queue`1" => Some(Kind::Queue),
        "System.Collections.Generic.Stack`1" => Some(Kind::Stack),
        "System.Collections.Generic.HashSet`1" => Some(Kind::Set),
        _ => None,
    }
}

pub(super) fn is_collection_value_type(name: &str) -> bool {
    name.strip_suffix("+Enumerator").and_then(kind).is_some()
}

fn field(ty: &TypeHandle, token: u32) -> FieldHandle {
    FieldHandle::new(usize::MAX, token, ty.clone())
}

fn unsupported(e: &ExternalMethod) -> Trap {
    Error::Unsupported(format!("collection overload {} {:?}", e.name, e.signature)).into()
}

fn null(name: &str) -> Error {
    managed("System.ArgumentNullException", name)
}

fn range(name: &str) -> Error {
    managed("System.ArgumentOutOfRangeException", name)
}

fn count(value: usize) -> Result<i32> {
    i32::try_from(value).map_err(|_| managed("System.OutOfMemoryException", "collection capacity"))
}

#[derive(Clone, Copy)]
enum Sig {
    Void,
    Bool,
    Int,
    Object,
    Element,
    Array,
    ByRef,
    Named(&'static str),
    Generic(&'static str),
    Enumerator,
}

impl Runtime {
    pub(crate) fn collections_extra_default_value(
        &mut self,
        ty: &TypeHandle,
    ) -> Result<Option<Value>> {
        if !ty.is_builtin()
            || !is_collection_value_type(&self.base_type_name(ty)?)
            || ty.generic_args.len() != 1
        {
            return Ok(None);
        }
        let current = self.default_value(&ty.generic_args[0])?;
        Ok(Some(Value::Struct(Box::new(StructValue {
            ty: ty.clone(),
            fields: crate::value::FieldMap::from_iter([
                (field(ty, OWNER), Value::Null),
                (field(ty, POSITION), Value::I32(0)),
                (field(ty, VERSION), Value::I32(0)),
                (field(ty, CURRENT), current),
            ]),
        }))))
    }

    pub(crate) fn collections_extra_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> Option<VmResult<Option<Value>>> {
        if let Some(result) = object_model::call(self, e, args) { return Some(result); }
        if let Some(result) = array_list::call(self, e, args) { return Some(result); }
        if let Some(result) = legacy::call(self, e, args) { return Some(result); }
        let declared = self.base_type_name(&e.owner).ok()?;
        let actual = if e.signature.has_this {
            self.value_type(&self.deref(args.first()?).ok()?).ok()?
        } else {
            e.owner.clone()
        };
        if !actual.is_builtin() {
            return None;
        }
        let actual_name = self.base_type_name(&actual).ok()?;
        let is_enum = is_collection_value_type(&actual_name);
        let collection_kind =
            kind(&actual_name).or_else(|| actual_name.strip_suffix("+Enumerator").and_then(kind));
        let collection_kind = collection_kind?;
        if matches!(declared.as_str(), "System.Object" | "System.ValueType") {
            return None;
        }
        let valid_owner = declared == actual_name
            || if is_enum {
                matches!(
                    declared.as_str(),
                    "System.Collections.IEnumerator"
                        | "System.Collections.Generic.IEnumerator`1"
                        | "System.IDisposable"
                )
            } else {
                matches!(
                    declared.as_str(),
                    "System.Collections.IEnumerable"
                        | "System.Collections.Generic.IEnumerable`1"
                        | "System.Collections.Generic.IReadOnlyCollection`1"
                ) || (collection_kind == Kind::Set
                    && matches!(
                        declared.as_str(),
                        "System.Collections.Generic.ICollection`1"
                            | "System.Collections.Generic.ISet`1"
                            | "System.Collections.Generic.IReadOnlySet`1"
                    ))
                    || (collection_kind != Kind::Set
                        && declared == "System.Collections.ICollection")
            };
        let owner_compatible = if declared == actual_name {
            e.owner == actual
        } else {
            self.type_assignable(&actual, &e.owner).unwrap_or(false)
        };
        let valid_slot = declared == actual_name
            || match declared.as_str() {
                "System.Collections.IEnumerable" | "System.Collections.Generic.IEnumerable`1" => {
                    e.name == "GetEnumerator"
                }
                "System.Collections.ICollection" => matches!(
                    e.name.as_str(),
                    "get_Count"
                        | "get_IsSynchronized"
                        | "get_SyncRoot"
                        | "CopyTo"
                        | "GetEnumerator"
                ),
                "System.Collections.Generic.IReadOnlyCollection`1" => {
                    matches!(e.name.as_str(), "get_Count" | "GetEnumerator")
                }
                "System.Collections.Generic.ICollection`1" => matches!(
                    e.name.as_str(),
                    "get_Count"
                        | "get_IsReadOnly"
                        | "Add"
                        | "Clear"
                        | "Contains"
                        | "CopyTo"
                        | "Remove"
                        | "GetEnumerator"
                ),
                "System.Collections.Generic.ISet`1" => matches!(
                    e.name.as_str(),
                    "get_Count"
                        | "get_IsReadOnly"
                        | "Add"
                        | "Clear"
                        | "Contains"
                        | "CopyTo"
                        | "Remove"
                        | "GetEnumerator"
                        | "UnionWith"
                        | "IntersectWith"
                        | "ExceptWith"
                        | "SymmetricExceptWith"
                        | "IsSubsetOf"
                        | "IsProperSubsetOf"
                        | "IsSupersetOf"
                        | "IsProperSupersetOf"
                        | "Overlaps"
                        | "SetEquals"
                ),
                "System.Collections.Generic.IReadOnlySet`1" => matches!(
                    e.name.as_str(),
                    "get_Count"
                        | "Contains"
                        | "GetEnumerator"
                        | "IsSubsetOf"
                        | "IsProperSubsetOf"
                        | "IsSupersetOf"
                        | "IsProperSupersetOf"
                        | "Overlaps"
                        | "SetEquals"
                ),
                "System.Collections.IEnumerator" => {
                    matches!(e.name.as_str(), "get_Current" | "MoveNext" | "Reset")
                }
                "System.Collections.Generic.IEnumerator`1" => matches!(
                    e.name.as_str(),
                    "get_Current" | "MoveNext" | "Reset" | "Dispose"
                ),
                "System.IDisposable" => e.name == "Dispose",
                _ => false,
            };
        if !valid_owner || !owner_compatible || !valid_slot || actual.generic_args.len() != 1 {
            return Some(Err(unsupported(e)));
        }
        let mark = self.transient_roots.len();
        self.transient_roots.extend_from_slice(args);
        let inherited_object = !is_enum
            && match e.name.as_str() {
                "GetType" => {
                    self.collections_signature(e, args, &actual, &[], Sig::Named("System.Type"))
                }
                "ToString" => {
                    self.collections_signature(e, args, &actual, &[], Sig::Named("System.String"))
                }
                "GetHashCode" => self.collections_signature(e, args, &actual, &[], Sig::Int),
                "Equals" => self.collections_signature(e, args, &actual, &[Sig::Object], Sig::Bool),
                _ => false,
            };
        let result = if inherited_object {
            self.object_call(e, args)
        } else if is_enum {
            self.collections_enum_call(e, args, &actual, collection_kind)
        } else if collection_kind == Kind::Set {
            self.collections_set_call(e, args, &actual)
        } else {
            self.collections_linear_call(e, args, &actual, collection_kind)
        };
        self.transient_roots.truncate(mark);
        Some(result)
    }

    fn collections_sig_type(
        &mut self,
        e: &ExternalMethod,
        actual: &TypeSig,
        wanted: Sig,
        ty: &TypeHandle,
    ) -> bool {
        let element = &ty.generic_args[0];
        let nested = match wanted {
            Sig::Array => match actual {
                TypeSig::SzArray(inner) => Some(&**inner),
                _ => return false,
            },
            Sig::ByRef => match actual {
                TypeSig::ByRef(inner) => Some(&**inner),
                _ => return false,
            },
            _ => None,
        };
        let resolved = self.resolve_sig(
            e.assembly,
            nested.unwrap_or(actual),
            &e.owner.generic_args,
            &e.method_args,
        );
        let Ok(resolved) = resolved else { return false };
        match wanted {
            Sig::Void => resolved == TypeHandle::builtin(1),
            Sig::Bool => resolved == TypeHandle::builtin(2),
            Sig::Int => resolved == TypeHandle::builtin(8),
            Sig::Object => resolved == TypeHandle::builtin(28),
            Sig::Element | Sig::Array | Sig::ByRef => resolved == *element,
            Sig::Named(name) => resolved == self.builtin_type(name),
            Sig::Generic(name) => {
                let mut expected = self.builtin_type(name);
                expected.generic_args = (vec![element.clone()]).into();
                resolved == expected
            }
            Sig::Enumerator => {
                let owner_name = self.base_type_name(&e.owner).unwrap_or_default();
                if e.assembly == usize::MAX && *actual == TypeSig::Object {
                    // Runtime-generated IEnumerable<T> bridge, never a guest
                    // MemberRef with a mismatched Object return signature.
                    return matches!(
                        owner_name.as_str(),
                        "System.Collections.Generic.IEnumerable`1"
                            | "System.Collections.IEnumerable"
                    );
                }
                if owner_name == "System.Collections.IEnumerable" {
                    return resolved == self.builtin_type("System.Collections.IEnumerator");
                }
                if owner_name == "System.Collections.Generic.IEnumerable`1" {
                    let mut expected =
                        self.builtin_type("System.Collections.Generic.IEnumerator`1");
                    expected.generic_args = e.owner.generic_args.clone();
                    return resolved == expected;
                }
                let mut expected = self
                    .builtin_type(&(self.base_type_name(ty).unwrap_or_default() + "+Enumerator"));
                expected.generic_args = ty.generic_args.clone();
                resolved == expected
            }
        }
    }

    fn collections_signature(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        ty: &TypeHandle,
        parameters: &[Sig],
        result: Sig,
    ) -> bool {
        e.signature.has_this
            && e.method_args.is_empty()
            && !e.signature.explicit_this
            && e.signature.generic_arity == 0
            && e.signature.calling_convention == 0
            && e.signature.sentinel.is_none()
            && e.signature.params.len() == parameters.len()
            && args.len() == parameters.len() + 1
            && parameters
                .iter()
                .zip(&e.signature.params)
                .all(|(expected, actual)| self.collections_sig_type(e, actual, *expected, ty))
            && self.collections_sig_type(e, &e.signature.return_type, result, ty)
    }

    fn collections_get(&self, object: ObjectRef, token: u32) -> Result<Value> {
        match self.heap.get(object)? {
            ObjectData::Instance { ty, fields } => fields
                .get(&field(ty, token))
                .cloned()
                .ok_or_else(|| invalid("collection is not initialized")),
            _ => Err(invalid("collection must be a managed instance")),
        }
    }

    fn collections_put(&mut self, object: ObjectRef, token: u32, value: Value) -> Result<()> {
        match self.heap.get_mut(object)? {
            ObjectData::Instance { ty, fields } => {
                fields.insert(field(ty, token), value);
                Ok(())
            }
            _ => Err(invalid("collection must be a managed instance")),
        }
    }

    fn collections_number(&self, object: ObjectRef, token: u32) -> Result<i32> {
        self.collections_get(object, token)?.as_i32()
    }

    fn collections_bump(&mut self, object: ObjectRef) -> Result<()> {
        let next = self.collections_number(object, VERSION)?.wrapping_add(1);
        self.collections_put(object, VERSION, Value::I32(next))
    }

    fn collections_array_get(&self, array: ObjectRef, index: usize) -> Result<Value> {
        match self.heap.get(array)? {
            ObjectData::Array { elements, .. } => elements
                .get(index)
                
                .ok_or_else(|| invalid("collection array index")),
            _ => Err(invalid("collection storage is not an array")),
        }
    }

    fn collections_array_put(
        &mut self,
        array: ObjectRef,
        index: usize,
        value: Value,
    ) -> Result<()> {
        match self.heap.get_mut(array)? {
            ObjectData::Array { elements, .. } => {
                elements.set(index, value).map_err(|_| invalid("collection array index"))?;
                Ok(())
            }
            _ => Err(invalid("collection storage is not an array")),
        }
    }

    fn collections_empty_array(
        &mut self,
        element: &TypeHandle,
        capacity: usize,
    ) -> Result<ObjectRef> {
        count(capacity)?;
        let default = self.default_value(element)?;
        let mut values = Vec::new();
        values
            .try_reserve_exact(capacity)
            .map_err(|_| managed("System.OutOfMemoryException", "collection array"))?;
        values.resize(capacity, default);
        self.make_array(element.clone(), values)
    }

    fn collections_tick(&mut self) -> VmResult<()> {
        self.steps = self
            .steps
            .checked_add(1)
            .ok_or_else(|| Error::ResourceLimit("collection execution budget overflow".into()))?;
        if self
            .config
            .max_steps
            .is_some_and(|limit| self.steps > limit)
        {
            return Err(
                Error::ResourceLimit("collection exhausted the execution budget".into()).into(),
            );
        }
        self.thread_safepoint()?;
        Ok(())
    }

    /// A new `Queue<T>`, `Stack<T>` or `HashSet<T>` (`ty`) whose
    /// enumeration yields `values` (a set keeps the first of equal values);
    /// `None` for other types.
    pub fn new_collection(&mut self, ty: &TypeHandle, values: Vec<Value>) -> Result<Option<ObjectRef>> {
        let Some(which) = self.base_type_name(ty).ok().and_then(|n| kind(&n)) else { return Ok(None) };
        let element = ty.generic_args.first().cloned().ok_or_else(|| invalid("collection without an element type"))?;
        let mark = self.transient_roots.len();
        self.transient_roots.extend(values.iter().cloned());
        let result = (|| -> VmResult<ObjectRef> {
            if which == Kind::Set {
                let object = self.collections_new_hash_set(element, Value::Null)?.as_object()?;
                self.transient_roots.push(Value::Object(object));
                for v in values {
                    self.collections_set_add(object, ty, v)?;
                }
                return Ok(object);
            }
            let mut values = values;
            // A stack enumerates from its top: push in reverse.
            if which == Kind::Stack {
                values.reverse();
            }
            let n = values.len();
            let object = self.heap.allocate(ObjectData::Instance { ty: ty.clone(), fields: crate::value::FieldMap::new() })?;
            self.transient_roots.push(Value::Object(object));
            let data = self.make_array(element, values)?;
            self.collections_put(object, DATA, Value::Object(data))?;
            for (key, value) in [(COUNT, count(n)?), (CAPACITY, count(n)?), (VERSION, 0), (HEAD, 0)] {
                self.collections_put(object, key, Value::I32(value))?;
            }
            Ok(object)
        })();
        self.transient_roots.truncate(mark);
        result.map(Some).map_err(|e| match e {
            Trap::Error(e) => e,
            other => invalid(&format!("collection construction: {other:?}")),
        })
    }

    /// The enumeration-order elements of a `Queue<T>`, `Stack<T>` or
    /// `HashSet<T>`; `None` for other objects.
    pub fn collection_values(&mut self, value: &Value) -> Result<Option<Vec<Value>>> {
        let Value::Object(object) = self.deref(value)? else { return Ok(None) };
        let ty = self.value_type(&Value::Object(object))?;
        let Some(which) = self.base_type_name(&ty).ok().and_then(|n| kind(&n)) else { return Ok(None) };
        self.collections_values(object, which).map(Some)
    }

    fn collections_values(&self, object: ObjectRef, which: Kind) -> Result<Vec<Value>> {
        let length = self.collections_number(object, COUNT)? as usize;
        let data = self.collections_get(object, DATA)?.as_object()?;
        let mut values = Vec::new();
        values
            .try_reserve_exact(length)
            .map_err(|_| managed("System.OutOfMemoryException", "collection copy"))?;
        if which == Kind::Set {
            let active = self.collections_get(object, ACTIVE)?.as_object()?;
            for index in 0..self.collections_number(object, USED)? as usize {
                if self.collections_array_get(active, index)?.as_i32()? != 0 {
                    values.push(self.collections_array_get(data, index)?);
                }
            }
        } else {
            let capacity = self.collections_number(object, CAPACITY)? as usize;
            let head = self.collections_number(object, HEAD)? as usize;
            for index in 0..length {
                let physical = if which == Kind::Queue {
                    (head + index) % capacity
                } else {
                    length - index - 1
                };
                values.push(self.collections_array_get(data, physical)?);
            }
        }
        Ok(values)
    }

    fn collections_linear_resize(
        &mut self,
        object: ObjectRef,
        ty: &TypeHandle,
        which: Kind,
        capacity: usize,
    ) -> Result<()> {
        let mut values = self.collections_values(object, which)?;
        if which == Kind::Stack {
            values.reverse();
        }
        let default = self.default_value(&ty.generic_args[0])?;
        values
            .try_reserve_exact(capacity.saturating_sub(values.len()))
            .map_err(|_| managed("System.OutOfMemoryException", "collection resize"))?;
        values.resize(capacity, default);
        let data = self.make_array(ty.generic_args[0].clone(), values)?;
        self.collections_put(object, DATA, Value::Object(data))?;
        self.collections_put(object, CAPACITY, Value::I32(count(capacity)?))?;
        self.collections_put(object, HEAD, Value::I32(0))?;
        // Queue SetCapacity invalidates its cursor even when Count is unchanged.
        // Stack capacity growth alone does not change its cursor version.
        if which == Kind::Queue {
            self.collections_bump(object)?;
        }
        Ok(())
    }

    fn collections_linear_add(
        &mut self,
        object: ObjectRef,
        ty: &TypeHandle,
        which: Kind,
        value: Value,
    ) -> VmResult<()> {
        let length = self.collections_number(object, COUNT)? as usize;
        let mut capacity = self.collections_number(object, CAPACITY)? as usize;
        if length == capacity {
            capacity = capacity.saturating_mul(2).max(4).max(length + 1);
            self.collections_linear_resize(object, ty, which, capacity)?;
        }
        let head = self.collections_number(object, HEAD)? as usize;
        let index = if which == Kind::Queue {
            (head + length) % capacity
        } else {
            length
        };
        let data = self.collections_get(object, DATA)?.as_object()?;
        self.collections_array_put(data, index, value)?;
        self.collections_put(object, COUNT, Value::I32(count(length + 1)?))?;
        self.collections_bump(object)?;
        Ok(())
    }

    fn collections_source<F>(
        &mut self,
        source: Value,
        element: &TypeHandle,
        mut action: F,
    ) -> VmResult<()>
    where
        F: FnMut(&mut Runtime, Value) -> VmResult<bool>,
    {
        let iterator = self.linq_enumerator(source, element)?;
        let mark = self.transient_roots.len();
        self.transient_roots.push(iterator.clone());
        let result = (|| {
            while self.linq_next(&iterator)? {
                let value = self.linq_current(&iterator, element)?;
                self.transient_roots.push(value.clone());
                let keep_going = action(self, value);
                self.transient_roots.pop();
                if !keep_going? {
                    break;
                }
                self.collections_tick()?;
            }
            Ok(())
        })();
        let result =
            self.complete_with_cleanup(result, std::slice::from_ref(&iterator), |runtime| {
                runtime.linq_dispose(iterator.clone())
            });
        self.transient_roots.truncate(mark);
        result
    }

    fn collections_source_count(
        &mut self,
        source: &Value,
        element: &TypeHandle,
    ) -> VmResult<Option<usize>> {
        if let Value::Object(object) = source {
            if let ObjectData::Array { elements, .. } = self.heap.get(*object)? {
                return Ok(Some(elements.len()));
            }
        }
        let mut interface = self.builtin_type("System.Collections.Generic.ICollection`1");
        interface.generic_args = (vec![element.clone()]).into();
        if !self.assignable(source, &interface)? {
            return Ok(None);
        }
        let value = self
            .linq_interface(
                source.clone(),
                "System.Collections.Generic.ICollection`1",
                vec![element.clone()],
                "get_Count",
                vec![],
                TypeSig::I4,
                &[],
            )?
            .ok_or_else(|| invalid("collection Count returned void"))?
            .as_i32()?;
        if value < 0 {
            return Err(managed("System.OverflowException", "negative collection Count").into());
        }
        Ok(Some(value as usize))
    }

    fn collections_source_copy(
        &mut self,
        source: &Value,
        element: &TypeHandle,
        length: usize,
    ) -> VmResult<ObjectRef> {
        if let Value::Object(object) = source {
            if let ObjectData::Array { elements, .. } = self.heap.get(*object)? {
                let elements = elements.to_vec();
                return self
                    .make_array(element.clone(), elements.to_vec())
                    .map_err(Trap::from);
            }
            let actual = self.value_type(source)?;
            if actual.is_builtin()
                && self.base_type_name(&actual)? == "System.Collections.Generic.List`1"
            {
                let elements = self.serialization_list_elements(*object)?;
                return self
                    .make_array(element.clone(), elements)
                    .map_err(Trap::from);
            }
        }
        let target = self.collections_empty_array(element, length)?;
        let _root = self.heap.root(target)?;
        if length != 0 {
            self.linq_interface(
                source.clone(),
                "System.Collections.Generic.ICollection`1",
                vec![element.clone()],
                "CopyTo",
                vec![TypeSig::SzArray(Box::new(TypeSig::Var(0))), TypeSig::I4],
                TypeSig::Void,
                &[Value::Object(target), Value::I32(0)],
            )?;
        }
        Ok(target)
    }

    fn collections_copy(
        &mut self,
        values: Vec<Value>,
        element: &TypeHandle,
        destination: &Value,
        index: i32,
        limit: Option<i32>,
        nongeneric: bool,
    ) -> VmResult<()> {
        if matches!(destination, Value::Null) {
            return Err(null("array").into());
        }
        let object = destination.as_object()?;
        let (target, lengths, lower_bounds) = match self.heap.get(object)? {
            ObjectData::Array {
                element_type,
                lengths,
                lower_bounds,
                ..
            } => (element_type.clone(), lengths.clone(), lower_bounds.clone()),
            _ => return Err(managed("System.ArgumentException", "array").into()),
        };
        if lengths.len() != 1 || lower_bounds != [0] {
            return Err(managed("System.ArgumentException", "array rank or lower bound").into());
        }
        if index < 0 {
            return Err(range("index").into());
        }
        let number = match limit {
            Some(value) if value < 0 => return Err(range("count").into()),
            Some(value) => value as usize,
            None => values.len(),
        };
        if index as usize > lengths[0] || number > lengths[0] - index as usize {
            return Err(managed("System.ArgumentException", "destination too short").into());
        }
        let mark = self.transient_roots.len();
        self.transient_roots.extend(values.iter().cloned());
        let result = (|| {
            for (offset, value) in values.into_iter().take(number).enumerate() {
                let value = if nongeneric && !self.is_value_type(&target)? {
                    self.box_for_type(value, element)?
                } else {
                    value
                };
                if !self.value_fits(&value, &target)? {
                    return Err(managed(
                        "System.ArgumentException",
                        "invalid destination array type",
                    )
                    .into());
                }
                self.collections_array_put(object, index as usize + offset, value)?;
            }
            Ok(())
        })();
        self.transient_roots.truncate(mark);
        result
    }

    fn collections_linear_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        ty: &TypeHandle,
        which: Kind,
    ) -> VmResult<Option<Value>> {
        let nongeneric_collection =
            self.base_type_name(&e.owner)? == "System.Collections.ICollection";
        let valid = match e.name.as_str() {
            ".ctor" => {
                self.collections_signature(e, args, ty, &[], Sig::Void)
                    || self.collections_signature(e, args, ty, &[Sig::Int], Sig::Void)
                    || self.collections_signature(
                        e,
                        args,
                        ty,
                        &[Sig::Generic("System.Collections.Generic.IEnumerable`1")],
                        Sig::Void,
                    )
            }
            "get_Count" => self.collections_signature(e, args, ty, &[], Sig::Int),
            "get_IsSynchronized" => {
                nongeneric_collection && self.collections_signature(e, args, ty, &[], Sig::Bool)
            }
            "get_SyncRoot" => {
                nongeneric_collection && self.collections_signature(e, args, ty, &[], Sig::Object)
            }
            "Enqueue" if which == Kind::Queue => {
                self.collections_signature(e, args, ty, &[Sig::Element], Sig::Void)
            }
            "Push" if which == Kind::Stack => {
                self.collections_signature(e, args, ty, &[Sig::Element], Sig::Void)
            }
            "Dequeue" if which == Kind::Queue => {
                self.collections_signature(e, args, ty, &[], Sig::Element)
            }
            "Pop" if which == Kind::Stack => {
                self.collections_signature(e, args, ty, &[], Sig::Element)
            }
            "Peek" => self.collections_signature(e, args, ty, &[], Sig::Element),
            "TryDequeue" if which == Kind::Queue => {
                self.collections_signature(e, args, ty, &[Sig::ByRef], Sig::Bool)
            }
            "TryPop" if which == Kind::Stack => {
                self.collections_signature(e, args, ty, &[Sig::ByRef], Sig::Bool)
            }
            "TryPeek" => self.collections_signature(e, args, ty, &[Sig::ByRef], Sig::Bool),
            "Contains" => self.collections_signature(e, args, ty, &[Sig::Element], Sig::Bool),
            "Clear" | "TrimExcess" => self.collections_signature(e, args, ty, &[], Sig::Void),
            "EnsureCapacity" => self.collections_signature(e, args, ty, &[Sig::Int], Sig::Int),
            "ToArray" => self.collections_signature(e, args, ty, &[], Sig::Array),
            "CopyTo" => {
                if nongeneric_collection {
                    self.collections_signature(
                        e,
                        args,
                        ty,
                        &[Sig::Named("System.Array"), Sig::Int],
                        Sig::Void,
                    )
                } else {
                    self.collections_signature(e, args, ty, &[Sig::Array, Sig::Int], Sig::Void)
                }
            }
            "GetEnumerator" => self.collections_signature(e, args, ty, &[], Sig::Enumerator),
            _ => false,
        };
        if !valid {
            return Err(unsupported(e));
        }
        let object = args[0].as_object()?;
        let element = &ty.generic_args[0];
        if e.name == ".ctor" {
            let capacity = if e.signature.params == [TypeSig::I4] {
                let capacity = args[1].as_i32()?;
                if capacity < 0 {
                    return Err(range("capacity").into());
                }
                capacity as usize
            } else {
                0
            };
            if args.len() == 2
                && capacity == 0
                && e.signature.params != [TypeSig::I4]
                && matches!(args[1], Value::Null)
            {
                return Err(null("collection").into());
            }
            let data = self.collections_empty_array(element, capacity)?;
            self.collections_put(object, DATA, Value::Object(data))?;
            for (key, value) in [
                (COUNT, 0),
                (CAPACITY, count(capacity)?),
                (VERSION, 0),
                (HEAD, 0),
            ] {
                self.collections_put(object, key, Value::I32(value))?;
            }
            if args.len() == 2 && e.signature.params != [TypeSig::I4] {
                if let Some(length) = self.collections_source_count(&args[1], element)? {
                    let data = self.collections_source_copy(&args[1], element, length)?;
                    self.collections_put(object, DATA, Value::Object(data))?;
                    self.collections_put(object, COUNT, Value::I32(count(length)?))?;
                    self.collections_put(object, CAPACITY, Value::I32(count(length)?))?;
                } else {
                    self.collections_source(args[1].clone(), element, |vm, value| {
                        vm.collections_linear_add(object, ty, which, value)?;
                        Ok(true)
                    })?;
                }
                self.collections_put(object, VERSION, Value::I32(0))?;
            }
            return Ok(None);
        }
        let length = self.collections_number(object, COUNT)? as usize;
        match e.name.as_str() {
            "get_Count" => Ok(Some(Value::I32(count(length)?))),
            "get_IsSynchronized" => Ok(Some(Value::I32(0))),
            "get_SyncRoot" => Ok(Some(Value::Object(object))),
            "Enqueue" | "Push" => {
                self.collections_linear_add(object, ty, which, args[1].clone())?;
                Ok(None)
            }
            "Peek" | "Pop" | "Dequeue" | "TryPeek" | "TryPop" | "TryDequeue" => {
                let is_try = e.name.starts_with("Try");
                let remove = !e.name.ends_with("Peek");
                let value = if length == 0 {
                    if !is_try {
                        return Err(managed(
                            "System.InvalidOperationException",
                            "collection is empty",
                        )
                        .into());
                    }
                    self.default_value(element)?
                } else {
                    let capacity = self.collections_number(object, CAPACITY)? as usize;
                    let head = self.collections_number(object, HEAD)? as usize;
                    let index = if which == Kind::Queue {
                        head
                    } else {
                        length - 1
                    };
                    let data = self.collections_get(object, DATA)?.as_object()?;
                    let value = self.collections_array_get(data, index)?;
                    if remove {
                        let default = self.default_value(element)?;
                        self.collections_array_put(data, index, default)?;
                        self.collections_put(object, COUNT, Value::I32(count(length - 1)?))?;
                        if which == Kind::Queue {
                            self.collections_put(
                                object,
                                HEAD,
                                Value::I32(count((head + 1) % capacity)?),
                            )?;
                        }
                        self.collections_bump(object)?;
                    }
                    value
                };
                if is_try {
                    let Value::ByRef(reference) = &args[1] else {
                        return Err(
                            invalid("Try collection output is not a managed reference").into()
                        );
                    };
                    self.write_byref(reference, value)?;
                    Ok(Some(Value::I32(i32::from(length != 0))))
                } else {
                    Ok(Some(value))
                }
            }
            "Clear" => {
                let data = self.collections_get(object, DATA)?.as_object()?;
                let default = self.default_value(element)?;
                if let ObjectData::Array { elements, .. } = self.heap.get_mut(data)? {
                    elements.fill(0, elements.len(), &default)?;
                }
                self.collections_put(object, COUNT, Value::I32(0))?;
                self.collections_put(object, HEAD, Value::I32(0))?;
                self.collections_bump(object)?;
                Ok(None)
            }
            "Contains" => {
                let values = self.collections_values(object, which)?;
                let mark = self.transient_roots.len();
                self.transient_roots.extend(values.iter().cloned());
                let result = (|| {
                    for value in values {
                        self.collections_tick()?;
                        if self.linq_equal(element, &value, &args[1], &Value::Null)? {
                            return Ok(Some(Value::I32(1)));
                        }
                    }
                    Ok(Some(Value::I32(0)))
                })();
                self.transient_roots.truncate(mark);
                result
            }
            "EnsureCapacity" => {
                let requested = args[1].as_i32()?;
                if requested < 0 {
                    return Err(range("capacity").into());
                }
                let old = self.collections_number(object, CAPACITY)? as usize;
                if requested as usize > old {
                    let new = old.saturating_mul(2).max(4).max(requested as usize);
                    self.collections_linear_resize(object, ty, which, new)?;
                }
                Ok(Some(self.collections_get(object, CAPACITY)?))
            }
            "TrimExcess" => {
                let old = self.collections_number(object, CAPACITY)? as usize;
                if length < (old as f64 * 0.9) as usize {
                    self.collections_linear_resize(object, ty, which, length)?;
                }
                Ok(None)
            }
            "ToArray" => {
                let values = self.collections_values(object, which)?;
                Ok(Some(Value::Object(
                    self.make_array(element.clone(), values)?,
                )))
            }
            "CopyTo" => {
                let values = self.collections_values(object, which)?;
                let nongeneric = self.base_type_name(&e.owner)? == "System.Collections.ICollection";
                self.collections_copy(
                    values,
                    element,
                    &args[1],
                    args[2].as_i32()?,
                    None,
                    nongeneric,
                )?;
                Ok(None)
            }
            "GetEnumerator" => self.collections_new_enum(e, object, ty, which).map(Some),
            _ => Err(unsupported(e)),
        }
    }

    fn collections_new_enum(
        &mut self,
        e: &ExternalMethod,
        object: ObjectRef,
        ty: &TypeHandle,
        which: Kind,
    ) -> VmResult<Value> {
        let mut enum_ty = self.builtin_type(&(self.base_type_name(ty)? + "+Enumerator"));
        enum_ty.generic_args = ty.generic_args.clone();
        let record = StructValue {
            ty: enum_ty.clone(),
            fields: crate::value::FieldMap::from_iter([
                (field(&enum_ty, OWNER), Value::Object(object)),
                (
                    field(&enum_ty, POSITION),
                    Value::I32(if which == Kind::Set { 0 } else { -1 }),
                ),
                (
                    field(&enum_ty, VERSION),
                    self.collections_get(object, VERSION)?,
                ),
                (
                    field(&enum_ty, CURRENT),
                    self.default_value(&ty.generic_args[0])?,
                ),
            ]),
        };
        let value = Value::Struct(Box::new(record));
        if matches!(
            &e.signature.return_type,
            TypeSig::ValueType(_)
                | TypeSig::GenericInst {
                    is_value_type: true,
                    ..
                }
        ) {
            Ok(value)
        } else {
            Ok(Value::Object(
                self.heap
                    .allocate(ObjectData::Boxed { ty: enum_ty, value })?,
            ))
        }
    }

    fn collections_enum_record(&self, value: &Value) -> Result<StructValue> {
        match self.deref(value)? {
            Value::Struct(record) => Ok(*record),
            Value::Object(object) => match self.heap.get(object)? {
                ObjectData::Boxed {
                    value: Value::Struct(record),
                    ..
                } => Ok((**record).clone()),
                _ => Err(invalid("invalid boxed collection enumerator")),
            },
            _ => Err(invalid("invalid collection enumerator")),
        }
    }

    fn collections_write_enum(&mut self, receiver: &Value, record: StructValue) -> Result<()> {
        let value = Value::Struct(Box::new(record));
        match receiver {
            Value::ByRef(reference) => self.write_byref(reference, value),
            Value::Object(object) => match self.heap.get_mut(*object)? {
                ObjectData::Boxed { value: target, .. } => {
                    *target = value;
                    Ok(())
                }
                _ => Err(invalid("invalid boxed collection enumerator")),
            },
            _ => Err(invalid(
                "collection enumerator needs an addressable receiver",
            )),
        }
    }

    fn collections_enum_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        ty: &TypeHandle,
        which: Kind,
    ) -> VmResult<Option<Value>> {
        let owner = self.base_type_name(&e.owner)?;
        let valid = match e.name.as_str() {
            "MoveNext" => self.collections_signature(e, args, ty, &[], Sig::Bool),
            "Reset" | "Dispose" => self.collections_signature(e, args, ty, &[], Sig::Void),
            "get_Current" => {
                if owner == "System.Collections.IEnumerator" {
                    self.collections_signature(e, args, ty, &[], Sig::Object)
                } else if owner == "System.Collections.Generic.IEnumerator`1"
                    && e.owner.generic_args.len() == 1
                {
                    let mut declaration = ty.clone();
                    declaration.generic_args = e.owner.generic_args.clone();
                    self.collections_signature(e, args, &declaration, &[], Sig::Element)
                } else {
                    self.collections_signature(e, args, ty, &[], Sig::Element)
                }
            }
            _ => false,
        };
        if !valid {
            return Err(unsupported(e));
        }
        let mut record = self.collections_enum_record(&args[0])?;
        let position = record
            .fields
            .get(&field(ty, POSITION))
            .map(Value::as_i32)
            .transpose()?
            .unwrap_or(0);
        let current = record
            .fields
            .get(&field(ty, CURRENT))
            .cloned()
            .unwrap_or(self.default_value(&ty.generic_args[0])?);
        let collection = record
            .fields
            .get(&field(ty, OWNER))
            .cloned()
            .unwrap_or(Value::Null);
        if e.name == "get_Current" {
            let invalid_position = if which == Kind::Set {
                if owner == "System.Collections.IEnumerator" {
                    position == 0
                        || (!matches!(collection, Value::Null)
                            && position
                                == self
                                    .collections_number(collection.as_object()?, USED)?
                                    .saturating_add(1))
                } else {
                    false
                }
            } else {
                position < 0
            };
            if invalid_position {
                return Err(managed(
                    "System.InvalidOperationException",
                    "enumeration has not started or has finished",
                )
                .into());
            }
            return Ok(Some(if owner == "System.Collections.IEnumerator" {
                self.box_for_type(current, &ty.generic_args[0])?
            } else {
                current
            }));
        }
        if e.name == "Dispose" {
            if which != Kind::Set {
                record.fields.insert(field(ty, POSITION), Value::I32(-2));
                record
                    .fields
                    .insert(field(ty, CURRENT), self.default_value(&ty.generic_args[0])?);
                self.collections_write_enum(&args[0], record)?;
            }
            return Ok(None);
        }
        if matches!(collection, Value::Null) {
            return Err(managed(
                "System.NullReferenceException",
                "default collection enumerator",
            )
            .into());
        }
        let object = collection.as_object()?;
        let version = record
            .fields
            .get(&field(ty, VERSION))
            .map(Value::as_i32)
            .transpose()?
            .unwrap_or(0);
        if self.collections_number(object, VERSION)? != version {
            return Err(managed(
                "System.InvalidOperationException",
                "collection was modified during enumeration",
            )
            .into());
        }
        if e.name == "Reset" {
            record.fields.insert(
                field(ty, POSITION),
                Value::I32(if which == Kind::Set { 0 } else { -1 }),
            );
            record
                .fields
                .insert(field(ty, CURRENT), self.default_value(&ty.generic_args[0])?);
            self.collections_write_enum(&args[0], record)?;
            return Ok(None);
        }
        let data = self.collections_get(object, DATA)?.as_object()?;
        let next = if which == Kind::Set {
            let used = self.collections_number(object, USED)?;
            let active = self.collections_get(object, ACTIVE)?.as_object()?;
            let mut index = position;
            let mut found = None;
            while index < used {
                self.collections_tick()?;
                if self
                    .collections_array_get(active, index as usize)?
                    .as_i32()?
                    != 0
                {
                    found = Some((index + 1, self.collections_array_get(data, index as usize)?));
                    break;
                }
                index += 1;
            }
            found
        } else if position == -2 {
            None
        } else {
            let index = position + 1;
            let length = self.collections_number(object, COUNT)?;
            if index >= length {
                None
            } else {
                let physical = if which == Kind::Queue {
                    (self.collections_number(object, HEAD)? + index)
                        % self.collections_number(object, CAPACITY)?
                } else {
                    length - 1 - index
                };
                Some((index, self.collections_array_get(data, physical as usize)?))
            }
        };
        let moved = next.is_some();
        let (position, current) = next.unwrap_or((
            if which == Kind::Set {
                self.collections_number(object, USED)?.saturating_add(1)
            } else {
                -2
            },
            self.default_value(&ty.generic_args[0])?,
        ));
        record
            .fields
            .insert(field(ty, POSITION), Value::I32(position));
        record.fields.insert(field(ty, CURRENT), current);
        self.collections_write_enum(&args[0], record)?;
        Ok(Some(Value::I32(i32::from(moved))))
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod dev29_tests;
