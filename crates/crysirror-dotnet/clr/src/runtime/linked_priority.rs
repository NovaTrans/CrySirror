//! Selected LinkedList/node and quaternary PriorityQueue contracts.
//! Persistent references live exclusively in managed fields and arrays.
use super::*;
mod linked_list;
mod priority_queue;
#[cfg(test)]
mod tests;

const LIST: &str = "System.Collections.Generic.LinkedList`1";
const NODE: &str = "System.Collections.Generic.LinkedListNode`1";
const LIST_ENUM: &str = "System.Collections.Generic.LinkedList`1+Enumerator";
const QUEUE: &str = "System.Collections.Generic.PriorityQueue`2";
const ITEMS: &str = "System.Collections.Generic.PriorityQueue`2+UnorderedItemsCollection";
const QUEUE_ENUM: &str =
    "System.Collections.Generic.PriorityQueue`2+UnorderedItemsCollection+Enumerator";
const COUNT: u32 = 0xf980_0001;
const VERSION: u32 = 0xf980_0002;
const HEAD: u32 = 0xf980_0003;
const OWNER: u32 = 0xf980_0004;
const NEXT: u32 = 0xf980_0005;
const PREVIOUS: u32 = 0xf980_0006;
const ITEM: u32 = 0xf980_0007;
const INDEX: u32 = 0xf980_0008;
const CURRENT: u32 = 0xf980_0009;
const DATA: u32 = 0xf980_0010;
const COMPARER: u32 = 0xf980_0011;
const VIEW: u32 = 0xf980_0012;
const EMPTY_ENUM: u32 = 0xf980_0013;

pub(super) fn is_linked_priority_value_type(name: &str) -> bool {
    matches!(name, LIST_ENUM | QUEUE_ENUM)
}

fn field(ty: &TypeHandle, token: u32) -> FieldHandle {
    FieldHandle::new(usize::MAX, token, ty.clone())
}
fn unsupported(e: &ExternalMethod) -> Trap {
    Error::Unsupported(format!(
        "linked/priority collection overload {} {:?}",
        e.name, e.signature
    ))
    .into()
}
fn null(name: &str) -> Error {
    managed("System.ArgumentNullException", name)
}
fn range(name: &str) -> Error {
    managed("System.ArgumentOutOfRangeException", name)
}
fn state(message: &str) -> Error {
    managed("System.InvalidOperationException", message)
}
fn argument(message: &str) -> Error {
    managed("System.ArgumentException", message)
}

#[derive(Clone)]
enum Shape {
    Type(TypeHandle),
    Array(TypeHandle),
    ByRef(TypeHandle),
}
fn ty(code: u32) -> Shape {
    Shape::Type(TypeHandle::builtin(code))
}

impl Runtime {
    fn lp_type(&mut self, name: &str, args: &[TypeHandle]) -> TypeHandle {
        let mut result = self.builtin_type(name);
        result.generic_args = (args.to_vec()).into();
        result
    }

    pub(crate) fn linked_priority_default_value(
        &mut self,
        actual: &TypeHandle,
    ) -> Result<Option<Value>> {
        if !actual.is_builtin() {
            return Ok(None);
        }
        let name = self.base_type_name(actual)?;
        if !is_linked_priority_value_type(&name) {
            return Ok(None);
        }
        let element = if name == LIST_ENUM && actual.generic_args.len() == 1 {
            actual.generic_args[0].clone()
        } else if name == QUEUE_ENUM && actual.generic_args.len() == 2 {
            self.lp_type("System.ValueTuple`2", &actual.generic_args)
        } else {
            return Err(Error::TypeLoad(
                "linked/priority enumerator generic arity".into(),
            ));
        };
        let current = self.default_value(&element)?;
        Ok(Some(Value::Struct(Box::new(StructValue {
            ty: actual.clone(),
            fields: crate::value::FieldMap::from_iter([
                (field(actual, OWNER), Value::Null),
                (field(actual, NEXT), Value::Null),
                (field(actual, VERSION), Value::I32(0)),
                (field(actual, INDEX), Value::I32(0)),
                (field(actual, CURRENT), current),
            ]),
        }))))
    }

    pub(crate) fn linked_priority_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> Option<VmResult<Option<Value>>> {
        let declared = self.base_type_name(&e.owner).ok()?;
        if matches!(
            declared.as_str(),
            LIST | NODE | LIST_ENUM | QUEUE | ITEMS | QUEUE_ENUM
        ) && (!e.signature.has_this || args.is_empty())
        {
            return Some(Err(unsupported(e)));
        }
        let actual = if e.signature.has_this {
            self.value_type(&self.deref(args.first()?).ok()?).ok()?
        } else {
            e.owner.clone()
        };
        if !actual.is_builtin() {
            return None;
        }
        let name = self.base_type_name(&actual).ok()?;
        if !matches!(
            name.as_str(),
            LIST | NODE | LIST_ENUM | QUEUE | ITEMS | QUEUE_ENUM
        ) {
            return None;
        }
        if matches!(declared.as_str(), "System.Object" | "System.ValueType") {
            return None;
        }
        let arity = if matches!(name.as_str(), QUEUE | ITEMS | QUEUE_ENUM) {
            2
        } else {
            1
        };
        let direct = declared == name && e.owner == actual;
        let interface = if is_linked_priority_value_type(&name) {
            match declared.as_str() {
                "System.Collections.IEnumerator" => {
                    matches!(e.name.as_str(), "MoveNext" | "Reset" | "get_Current")
                }
                "System.Collections.Generic.IEnumerator`1" => matches!(
                    e.name.as_str(),
                    "MoveNext" | "Reset" | "get_Current" | "Dispose"
                ),
                "System.IDisposable" => e.name == "Dispose",
                _ => false,
            }
        } else if matches!(name.as_str(), LIST | ITEMS) {
            match declared.as_str() {
                "System.Collections.IEnumerable" | "System.Collections.Generic.IEnumerable`1" => {
                    e.name == "GetEnumerator"
                }
                "System.Collections.Generic.IReadOnlyCollection`1" => {
                    matches!(e.name.as_str(), "get_Count" | "GetEnumerator")
                }
                "System.Collections.ICollection" => matches!(
                    e.name.as_str(),
                    "get_Count"
                        | "get_SyncRoot"
                        | "get_IsSynchronized"
                        | "CopyTo"
                        | "GetEnumerator"
                ),
                "System.Collections.Generic.ICollection`1" if name == LIST => matches!(
                    e.name.as_str(),
                    "get_Count"
                        | "get_IsReadOnly"
                        | "Add"
                        | "Remove"
                        | "Contains"
                        | "Clear"
                        | "CopyTo"
                        | "GetEnumerator"
                ),
                _ => false,
            }
        } else {
            false
        };
        if actual.generic_args.len() != arity
            || (!direct && !(interface && self.type_assignable(&actual, &e.owner).unwrap_or(false)))
        {
            return Some(Err(unsupported(e)));
        }
        let mark = self.transient_roots.len();
        self.transient_roots.extend_from_slice(args);
        let inherited = direct
            && !is_linked_priority_value_type(&name)
            && match e.name.as_str() {
                "GetType" => {
                    let result = Shape::Type(self.builtin_type("System.Type"));
                    self.lp_signature(e, args, &[], &result)
                }
                "GetHashCode" => self.lp_signature(e, args, &[], &ty(8)),
                "ToString" => self.lp_signature(e, args, &[], &ty(14)),
                "Equals" => self.lp_signature(e, args, &[ty(28)], &ty(2)),
                _ => false,
            };
        let result = if inherited {
            self.object_call(e, args)
        } else if matches!(name.as_str(), LIST | NODE | LIST_ENUM) {
            self.lp_linked_call(e, args, &actual, &name)
        } else {
            self.lp_priority_call(e, args, &actual, &name)
        };
        self.transient_roots.truncate(mark);
        Some(result)
    }

    fn lp_signature(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        parameters: &[Shape],
        result: &Shape,
    ) -> bool {
        let sig = &e.signature;
        if !sig.has_this
            || sig.explicit_this
            || sig.generic_arity != 0
            || !e.method_args.is_empty()
            || sig.calling_convention != 0
            || sig.sentinel.is_some()
            || sig.params.len() != parameters.len()
            || args.len() != parameters.len() + 1
        {
            return false;
        }
        sig.params
            .iter()
            .zip(parameters)
            .all(|(actual, expected)| self.lp_shape(e, actual, expected))
            && self.lp_shape(e, &sig.return_type, result)
    }
    fn lp_shape(&mut self, e: &ExternalMethod, actual: &TypeSig, wanted: &Shape) -> bool {
        let (actual, expected) = match (wanted, actual) {
            (Shape::Type(expected), actual) => (actual, expected),
            (Shape::Array(expected), TypeSig::SzArray(actual))
            | (Shape::ByRef(expected), TypeSig::ByRef(actual)) => (&**actual, expected),
            _ => return false,
        };
        if self
            .resolve_sig(e.assembly, actual, &e.owner.generic_args, &e.method_args)
            .ok()
            .as_ref()
            != Some(expected)
        {
            return false;
        }
        match actual {
            TypeSig::Class(_) => self.is_value_type(expected) == Ok(false),
            TypeSig::ValueType(_) => self.is_value_type(expected) == Ok(true),
            TypeSig::GenericInst {
                is_value_type,
                args,
                ..
            } => {
                self.is_value_type(expected) == Ok(*is_value_type)
                    && args.len() == expected.generic_args.len()
                    && args
                        .iter()
                        .zip(&expected.generic_args)
                        .all(|(sig, ty)| self.lp_shape(e, sig, &Shape::Type(ty.clone())))
            }
            _ => true,
        }
    }
    fn lp_get(&self, object: ObjectRef, token: u32) -> Result<Value> {
        match self.heap.get(object)? {
            ObjectData::Instance { ty, fields } => Ok(fields
                .get(&field(ty, token))
                .cloned()
                .unwrap_or(Value::Null)),
            _ => Err(invalid("linked/priority storage must be an instance")),
        }
    }
    fn lp_put(&mut self, object: ObjectRef, token: u32, value: Value) -> Result<()> {
        match self.heap.get_mut(object)? {
            ObjectData::Instance { ty, fields } => {
                fields.insert(field(ty, token), value);
                Ok(())
            }
            _ => Err(invalid("linked/priority storage must be an instance")),
        }
    }
    fn lp_number(&self, object: ObjectRef, token: u32) -> Result<i32> {
        match self.lp_get(object, token)? {
            Value::Null => Ok(0),
            value => value.as_i32(),
        }
    }
    fn lp_bump(&mut self, object: ObjectRef) -> Result<()> {
        let version = self.lp_number(object, VERSION)?.wrapping_add(1);
        self.lp_put(object, VERSION, Value::I32(version))
    }
    fn lp_tick(&mut self) -> VmResult<()> {
        self.steps = self.steps.checked_add(1).ok_or_else(|| {
            Error::ResourceLimit("linked/priority execution budget overflow".into())
        })?;
        if self
            .config
            .max_steps
            .is_some_and(|limit| self.steps > limit)
        {
            return Err(
                Error::ResourceLimit("linked/priority execution budget exhausted".into()).into(),
            );
        }
        self.thread_safepoint()?;
        Ok(())
    }
    fn lp_record(&self, value: &Value) -> Result<StructValue> {
        match self.deref(value)? {
            Value::Struct(record) => Ok(*record),
            Value::Object(object) => match self.heap.get(object)? {
                ObjectData::Boxed {
                    value: Value::Struct(record),
                    ..
                } => Ok((**record).clone()),
                _ => Err(invalid("invalid boxed linked/priority enumerator")),
            },
            _ => Err(invalid("invalid linked/priority enumerator")),
        }
    }
    fn lp_write_record(&mut self, receiver: &Value, record: StructValue) -> Result<()> {
        let value = Value::Struct(Box::new(record));
        match receiver {
            Value::ByRef(reference) => self.write_byref(reference, value),
            Value::Object(object) => match self.heap.get_mut(*object)? {
                ObjectData::Boxed { value: target, .. } => {
                    *target = value;
                    Ok(())
                }
                _ => Err(invalid("invalid boxed linked/priority enumerator")),
            },
            _ => Err(invalid(
                "linked/priority enumerator needs an addressable receiver",
            )),
        }
    }
    fn lp_enum_result(&mut self, e: &ExternalMethod, record: StructValue) -> Result<Value> {
        let ty = record.ty.clone();
        let value = Value::Struct(Box::new(record));
        if matches!(
            e.signature.return_type,
            TypeSig::ValueType(_)
                | TypeSig::GenericInst {
                    is_value_type: true,
                    ..
                }
        ) {
            Ok(value)
        } else {
            Ok(Value::Object(
                self.heap.allocate(ObjectData::Boxed { ty, value })?,
            ))
        }
    }
    fn lp_enum_signature(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        enum_type: &TypeHandle,
        element: &TypeHandle,
    ) -> bool {
        let owner = self.base_type_name(&e.owner).unwrap_or_default();
        let result = if owner == "System.Collections.IEnumerable" {
            Shape::Type(self.builtin_type("System.Collections.IEnumerator"))
        } else if owner == "System.Collections.Generic.IEnumerable`1" {
            Shape::Type(self.lp_type(
                "System.Collections.Generic.IEnumerator`1",
                &e.owner.generic_args,
            ))
        } else {
            Shape::Type(enum_type.clone())
        };
        let _ = element;
        if e.assembly == usize::MAX
            && e.signature.return_type == TypeSig::Object
            && matches!(
                owner.as_str(),
                "System.Collections.IEnumerable" | "System.Collections.Generic.IEnumerable`1"
            )
        {
            self.lp_signature(e, args, &[], &ty(28))
        } else {
            self.lp_signature(e, args, &[], &result)
        }
    }
    fn lp_source<F>(&mut self, source: Value, element: &TypeHandle, mut action: F) -> VmResult<()>
    where
        F: FnMut(&mut Runtime, Value) -> VmResult<()>,
    {
        let iterator = self.linq_enumerator(source, element)?;
        let mark = self.transient_roots.len();
        self.transient_roots.push(iterator.clone());
        let result = (|| {
            while self.linq_next(&iterator)? {
                let value = self.linq_current(&iterator, element)?;
                self.transient_roots.push(value.clone());
                let action = action(self, value);
                self.transient_roots.pop();
                action?;
                self.lp_tick()?;
            }
            Ok(())
        })();
        let result = self.complete_with_cleanup(result, std::slice::from_ref(&iterator), |vm| {
            vm.linq_dispose(iterator.clone())
        });
        self.transient_roots.truncate(mark);
        result
    }

    fn lp_copy(
        &mut self,
        values: Vec<Value>,
        element: &TypeHandle,
        destination: &Value,
        index: i32,
        nongeneric: bool,
    ) -> VmResult<()> {
        if matches!(destination, Value::Null) {
            return Err(null("array").into());
        }
        let array = destination.as_object()?;
        let (target, lengths, bounds) = match self.heap.get(array)? {
            ObjectData::Array {
                element_type,
                lengths,
                lower_bounds,
                ..
            } => (element_type.clone(), lengths.clone(), lower_bounds.clone()),
            _ => return Err(argument("array").into()),
        };
        if lengths.len() != 1 || bounds != [0] {
            return Err(argument("array rank or lower bound").into());
        }
        if index < 0 || index as usize > lengths[0] {
            return Err(range("index").into());
        }
        if values.len() > lengths[0] - index as usize {
            return Err(argument("destination too short").into());
        }
        let target_value = self.is_value_type(&target)?;
        if nongeneric && target_value && target != *element {
            return Err(argument("incompatible array type").into());
        }
        let mark = self.transient_roots.len();
        self.transient_roots.extend(values.iter().cloned());
        let result = (|| {
            for (offset, value) in values.into_iter().enumerate() {
                let value = if nongeneric && !target_value {
                    self.box_for_type(value, element)?
                } else {
                    value
                };
                if !self.value_fits(&value, &target)? {
                    return Err(if nongeneric {
                        argument("incompatible array type")
                    } else {
                        managed(
                            "System.ArrayTypeMismatchException",
                            "incompatible array type",
                        )
                    }
                    .into());
                }
                if let ObjectData::Array { elements, .. } = self.heap.get_mut(array)? {
                    elements.set(index as usize + offset, value)?;
                }
            }
            Ok(())
        })();
        self.transient_roots.truncate(mark);
        result
    }
}
