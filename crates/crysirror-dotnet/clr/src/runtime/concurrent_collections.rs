//! Selected concurrent collections. Mutation commits never invoke managed code
//! or yield the owned-domain gate. Dictionary callbacks use epoch-checked
//! searches, and factories use a second lookup / value-conditional retry.
use super::*;
mod bag;
mod blocking;
mod copy;
mod dictionary;
mod queue_stack;
mod snapshot;
#[cfg(test)]
mod tests;

const QUEUE: &str = "System.Collections.Concurrent.ConcurrentQueue`1";
const STACK: &str = "System.Collections.Concurrent.ConcurrentStack`1";
const BAG: &str = "System.Collections.Concurrent.ConcurrentBag`1";
const BAG_ENUM: &str = "System.Collections.Concurrent.ConcurrentBag`1+Enumerator";
const DICT: &str = "System.Collections.Concurrent.ConcurrentDictionary`2";
const SNAP_ENUM: &str = "UnityClr.ConcurrentSnapshotEnumerator`1";
const DICT_ENUM: &str = "UnityClr.ConcurrentDictionaryEnumerator`2";
const DICT_OBJECT_ENUM: &str = "UnityClr.ConcurrentDictionaryObjectEnumerator`2";
const SNAP_COLLECTION: &str = "UnityClr.ConcurrentSnapshotCollection`1";
const PAIR: &str = "System.Collections.Generic.KeyValuePair`2";
const ENTRY: &str = "System.Collections.DictionaryEntry";
const HEAD: u32 = 0xfb10_0001;
const TAIL: u32 = 0xfb10_0002;
const COUNT: u32 = 0xfb10_0003;
const EPOCH: u32 = 0xfb10_0004;
const BUCKETS: u32 = 0xfb10_0005;
const COMPARER: u32 = 0xfb10_0006;
const KEY: u32 = 0xfb10_0010;
const VALUE: u32 = 0xfb10_0011;
const NEXT: u32 = 0xfb10_0012;
const HASH: u32 = 0xfb10_0013;
const OWNER: u32 = 0xfb10_0020;
const DATA: u32 = 0xfb10_0021;
const POSITION: u32 = 0xfb10_0022;
const CURRENT: u32 = 0xfb10_0023;
const NODE: u32 = 0xfb10_0024;
const MODE: u32 = 0xfb10_0025;

#[derive(Clone, Copy, PartialEq, Eq)]
enum CopyMode {
    Dictionary,
    ReadOnly,
}

fn field(ty: &TypeHandle, token: u32) -> FieldHandle {
    FieldHandle::new(usize::MAX, token, ty.clone())
}
fn unsupported(e: &ExternalMethod) -> Trap {
    Error::Unsupported(format!(
        "concurrent collection overload {} {:?}",
        e.name, e.signature
    ))
    .into()
}
fn null(name: &str) -> Error {
    managed("System.ArgumentNullException", name)
}
fn argument(name: &str) -> Error {
    managed("System.ArgumentException", name)
}
fn range(name: &str) -> Error {
    managed("System.ArgumentOutOfRangeException", name)
}
fn boolean(value: bool) -> Option<Value> {
    Some(Value::I32(i32::from(value)))
}
fn not_supported() -> Error {
    managed(
        "System.NotSupportedException",
        "collection operation is not supported",
    )
}

impl Runtime {
    fn cc_generic(&mut self, name: &str, arguments: &[TypeHandle]) -> TypeHandle {
        let mut ty = self.builtin_type(name);
        ty.generic_args = (arguments.to_vec()).into();
        ty
    }
    fn cc_instance(&mut self, ty: TypeHandle, values: Vec<(u32, Value)>) -> Result<ObjectRef> {
        let fields = values
            .into_iter()
            .map(|(token, value)| (field(&ty, token), value))
            .collect();
        self.heap.allocate(ObjectData::Instance { ty, fields })
    }
    fn cc_get(&self, object: ObjectRef, token: u32) -> Result<Value> {
        match self.heap.get(object)? {
            ObjectData::Instance { ty, fields } => fields
                .get(&field(ty, token))
                .cloned()
                .ok_or_else(|| invalid("concurrent collection is uninitialized")),
            _ => Err(invalid("concurrent collection requires an instance")),
        }
    }
    fn cc_put(&mut self, object: ObjectRef, token: u32, value: Value) -> Result<()> {
        match self.heap.get_mut(object)? {
            ObjectData::Instance { ty, fields } => {
                fields.insert(field(ty, token), value);
                Ok(())
            }
            _ => Err(invalid("concurrent collection requires an instance")),
        }
    }
    fn cc_number(&self, object: ObjectRef, token: u32) -> Result<i32> {
        self.cc_get(object, token)?.as_i32()
    }
    fn cc_link(&self, object: ObjectRef, token: u32) -> Result<Option<ObjectRef>> {
        match self.cc_get(object, token)? {
            Value::Null => Ok(None),
            value => Ok(Some(value.as_object()?)),
        }
    }
    fn cc_epoch(&self, object: ObjectRef) -> Result<i64> {
        self.cc_get(object, EPOCH)?.as_i64()
    }
    fn cc_bump(&mut self, object: ObjectRef) -> Result<()> {
        let epoch = self.cc_epoch(object)?.wrapping_add(1);
        self.cc_put(object, EPOCH, Value::I64(epoch))
    }
    /// Yield only before capturing a search version, or after callers have
    /// rooted their traversal and arranged to recheck that version.
    fn cc_work(&mut self) -> VmResult<()> {
        self.cc_charge(1)?;
        self.thread_safepoint()?;
        Ok(())
    }
    /// Budget accounting without a domain handoff; used inside atomic snapshots
    /// and commits, whose loops never invoke arbitrary managed code.
    fn cc_charge(&mut self, amount: usize) -> Result<()> {
        self.steps = self
            .steps
            .checked_add(amount as u64)
            .ok_or_else(|| Error::ResourceLimit("concurrent collection budget overflow".into()))?;
        if self
            .config
            .max_steps
            .is_some_and(|limit| self.steps > limit)
        {
            return Err(Error::ResourceLimit(
                "concurrent collection execution budget exhausted".into(),
            ));
        }
        Ok(())
    }
    fn cc_signature(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        parameters: &[TypeHandle],
        result: &TypeHandle,
        arity: usize,
    ) -> bool {
        e.signature.has_this
            && !e.signature.explicit_this
            && e.signature.calling_convention == 0
            && e.signature.sentinel.is_none()
            && e.signature.generic_arity as usize == arity
            && e.method_args.len() == arity
            && args.len() == parameters.len() + 1
            && e.signature.params.len() == parameters.len()
            && e.signature
                .params
                .iter()
                .zip(parameters)
                .all(|(signature, expected)| {
                    self.resolve_sig(e.assembly, signature, &e.owner.generic_args, &e.method_args)
                        .as_ref()
                        .ok()
                        == Some(expected)
                })
            && self
                .resolve_sig(
                    e.assembly,
                    &e.signature.return_type,
                    &e.owner.generic_args,
                    &e.method_args,
                )
                .as_ref()
                .ok()
                == Some(result)
    }
    fn cc_enum_signature(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        element: &TypeHandle,
        dictionary: bool,
    ) -> bool {
        let owner = self.base_type_name(&e.owner).unwrap_or_default();
        let result = if e.assembly == usize::MAX
            && e.signature.return_type == TypeSig::Object
            && matches!(
                owner.as_str(),
                "System.Collections.IEnumerable" | "System.Collections.Generic.IEnumerable`1"
            ) {
            TypeHandle::builtin(28)
        } else if dictionary && owner == "System.Collections.IDictionary" {
            self.builtin_type("System.Collections.IDictionaryEnumerator")
        } else if owner.starts_with("System.Collections.") && e.owner.generic_args.is_empty() {
            self.builtin_type("System.Collections.IEnumerator")
        } else {
            let t = if owner == "System.Collections.Generic.IEnumerable`1" {
                &e.owner.generic_args[0]
            } else {
                element
            };
            self.cc_generic(
                "System.Collections.Generic.IEnumerator`1",
                std::slice::from_ref(t),
            )
        };
        self.cc_signature(e, args, &[], &result, 0)
    }
    pub(crate) fn concurrent_collections_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> Option<VmResult<Option<Value>>> {
        if let Some(result) = self.blocking_collection_call(e, args) {
            return Some(result);
        }
        let declared = self.base_type_name(&e.owner).ok()?;
        let mut actual = if e.signature.has_this {
            self.value_type(&self.deref(args.first()?).ok()?).ok()?
        } else {
            e.owner.clone()
        };
        if !actual.is_builtin() {
            // ConcurrentBag is an unsealed public class. A managed subclass
            // retains its own instance identity/fields while inherited bag
            // calls use the closed builtin base contract.
            if !matches!(
                declared.as_str(),
                BAG | "System.Collections.Concurrent.IProducerConsumerCollection`1"
                    | "System.Collections.Generic.IReadOnlyCollection`1"
                    | "System.Collections.Generic.IEnumerable`1"
                    | "System.Collections.ICollection"
                    | "System.Collections.IEnumerable"
            ) {
                return None;
            }
            for _ in 0..128 {
                let base = self
                    .assembly(actual.assembly)
                    .ok()?
                    .type_def(actual.token)
                    .ok()?
                    .extends?;
                actual = self
                    .resolve_type(actual.assembly, base, &actual.generic_args, &[])
                    .ok()?;
                if actual.is_builtin() {
                    break;
                }
            }
            if !actual.is_builtin() || self.base_type_name(&actual).ok()?.as_str() != BAG {
                return None;
            }
        }
        let name = self.base_type_name(&actual).ok()?;
        let arity = match name.as_str() {
            QUEUE | STACK | BAG | BAG_ENUM | SNAP_ENUM | SNAP_COLLECTION => 1,
            DICT | DICT_ENUM | DICT_OBJECT_ENUM => 2,
            _ => return None,
        };
        if matches!(declared.as_str(), "System.Object" | "System.ValueType") {
            return None;
        }
        if actual.generic_args.len() != arity
            || (actual != e.owner && !self.type_assignable(&actual, &e.owner).unwrap_or(false))
        {
            return Some(Err(unsupported(e)));
        }
        let mark = self.transient_roots.len();
        self.transient_roots.extend_from_slice(args);
        let inherited = actual == e.owner
            && match e.name.as_str() {
                "GetHashCode" => self.cc_signature(e, args, &[], &TypeHandle::builtin(8), 0),
                "Equals" => self.cc_signature(
                    e,
                    args,
                    &[TypeHandle::builtin(28)],
                    &TypeHandle::builtin(2),
                    0,
                ),
                "ToString" => {
                    let string = self.builtin_type("System.String");
                    self.cc_signature(e, args, &[], &string, 0)
                }
                "GetType" => {
                    let ty = self.builtin_type("System.Type");
                    self.cc_signature(e, args, &[], &ty, 0)
                }
                _ => false,
            };
        let result = if inherited {
            self.object_call(e, args)
        } else {
            match name.as_str() {
                QUEUE | STACK => self.cc_linear_call(e, args, &actual, name == STACK),
                BAG => self.cc_bag_call(e, args, &actual),
                BAG_ENUM => self.cc_bag_enum_call(e, args, &actual),
                DICT => self.cc_dictionary_call(e, args, &actual),
                SNAP_ENUM | DICT_ENUM | DICT_OBJECT_ENUM => {
                    self.cc_enum_call(e, args, &actual, name != SNAP_ENUM)
                }
                SNAP_COLLECTION => self.cc_snapshot_call(e, args, &actual),
                _ => unreachable!(),
            }
        };
        self.transient_roots.truncate(mark);
        Some(result)
    }
    fn cc_array(&self, value: &Value) -> Result<(TypeHandle, Vec<Value>)> {
        if matches!(value, Value::Null) {
            return Err(null("array"));
        }
        match self.heap.get(value.as_object()?)? {
            ObjectData::Array {
                element_type,
                elements,
                lengths,
                lower_bounds,
            } if lengths.len() == 1 && lower_bounds == &[0] => {
                Ok((element_type.clone(), elements.to_vec()))
            }
            _ => Err(argument(
                "array must be one-dimensional with zero lower bound",
            )),
        }
    }
    fn cc_array_get(&self, object: ObjectRef, index: usize) -> Result<Value> {
        match self.heap.get(object)? {
            ObjectData::Array { elements, .. } => elements
                .get(index)
                
                .ok_or_else(|| invalid("concurrent storage index")),
            _ => Err(invalid("concurrent storage is not an array")),
        }
    }
    fn cc_array_set(&mut self, object: ObjectRef, index: usize, value: Value) -> Result<()> {
        match self.heap.get_mut(object)? {
            ObjectData::Array { elements, .. } => {
                elements.set(index, value).map_err(|_| invalid("concurrent storage index"))?;
                Ok(())
            }
            _ => Err(invalid("concurrent storage is not an array")),
        }
    }
    fn cc_array_len(&self, object: ObjectRef) -> Result<usize> {
        match self.heap.get(object)? {
            ObjectData::Array { elements, .. } => Ok(elements.len()),
            _ => Err(invalid("concurrent storage is not an array")),
        }
    }
    fn cc_copy(
        &mut self,
        values: &[Value],
        element: &TypeHandle,
        array: &Value,
        index: i32,
        nongeneric: bool,
        mode: CopyMode,
    ) -> VmResult<()> {
        let (target, destination) = self.cc_array(array)?;
        if index < 0 {
            return Err(range("index").into());
        }
        let index = index as usize;
        if index > destination.len() || values.len() > destination.len() - index {
            return Err(argument("destination array is too short").into());
        }
        if self.is_value_type(&target)? && &target != element {
            return Err(argument("invalid array type").into());
        }
        if mode == CopyMode::ReadOnly
            && !self.type_assignable(element, &target)?
            && !self.type_assignable(&target, element)?
        {
            return Err(argument("invalid array type").into());
        }
        let mark = self.transient_roots.len();
        self.transient_roots.extend_from_slice(values);
        let result = (|| {
            for (offset, value) in values.iter().enumerate() {
                let value = if nongeneric && !self.is_value_type(&target)? {
                    self.box_for_type(value.clone(), element)?
                } else {
                    value.clone()
                };
                if !self.value_fits(&value, &target)? {
                    return Err(managed(
                        if mode == CopyMode::Dictionary {
                            "System.ArrayTypeMismatchException"
                        } else {
                            "System.ArgumentException"
                        },
                        "invalid array type",
                    )
                    .into());
                }
                self.cc_array_set(array.as_object()?, index + offset, value)?;
            }
            Ok(())
        })();
        self.transient_roots.truncate(mark);
        result
    }
    fn cc_source(
        &mut self,
        source: Value,
        element: &TypeHandle,
        mut action: impl FnMut(&mut Runtime, Value) -> VmResult<()>,
    ) -> VmResult<()> {
        if matches!(source, Value::Null) {
            return Err(null("collection").into());
        }
        let mark = self.transient_roots.len();
        self.transient_roots.push(source.clone());
        let result = (|| {
            let enumerator = self.linq_enumerator(source, element)?;
            self.transient_roots.push(enumerator.clone());
            let result = (|| {
                while self.linq_next(&enumerator)? {
                    let value = self.linq_current(&enumerator, element)?;
                    self.transient_roots.push(value.clone());
                    let applied = action(self, value);
                    self.transient_roots.pop();
                    applied?;
                }
                Ok(())
            })();
            self.complete_with_cleanup(result, std::slice::from_ref(&enumerator), |vm| {
                vm.linq_dispose(enumerator.clone())
            })
        })();
        self.transient_roots.truncate(mark);
        result
    }
}
