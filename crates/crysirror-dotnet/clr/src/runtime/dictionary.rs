//! Dictionary<TKey,TValue> with managed hash buckets, reusable entry slots,
//! comparer-aware lookup, live views and framework-compatible enumerator epochs.
//! All callbacks precede a mutation commit; reentrant edits invalidate a search.
use super::*;
mod api;
mod construction;
mod enumeration;
mod serialization;
mod storage;
#[cfg(test)]
mod tests;

const DICT: &str = "System.Collections.Generic.Dictionary`2";
const KEYS_NAME: &str = "System.Collections.Generic.Dictionary`2+KeyCollection";
const VALUES_NAME: &str = "System.Collections.Generic.Dictionary`2+ValueCollection";
const PAIR: &str = "System.Collections.Generic.KeyValuePair`2";
const ENTRY: &str = "System.Collections.DictionaryEntry";
const DATA: u32 = 0xfb20_0001;
const HASHES: u32 = 0xfb20_0002;
const NEXT: u32 = 0xfb20_0003;
const BUCKETS: u32 = 0xfb20_0004;
const COUNT: u32 = 0xfb20_0005;
const USED: u32 = 0xfb20_0006;
const FREE: u32 = 0xfb20_0007;
const CAPACITY: u32 = 0xfb20_0008;
const VERSION: u32 = 0xfb20_0009;
const EPOCH: u32 = 0xfb20_000a;
const COMPARER: u32 = 0xfb20_000b;
const KEYS: u32 = 0xfb20_000c;
const VALUES: u32 = 0xfb20_000d;
const OWNER: u32 = 0xfb20_0010;
const POSITION: u32 = 0xfb20_0011;
const CURRENT: u32 = 0xfb20_0012;
const MODE: u32 = 0xfb20_0013;
const VALID: u32 = 0xfb20_0014;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Dictionary,
    Keys,
    Values,
}
fn kind(name: &str) -> Option<Kind> {
    match name {
        DICT => Some(Kind::Dictionary),
        KEYS_NAME => Some(Kind::Keys),
        VALUES_NAME => Some(Kind::Values),
        _ => None,
    }
}
pub(super) fn is_dictionary_value_type(name: &str) -> bool {
    name.strip_suffix("+Enumerator").and_then(kind).is_some()
}
fn field(ty: &TypeHandle, token: u32) -> FieldHandle {
    FieldHandle::new(usize::MAX, token, ty.clone())
}
fn unsupported(e: &ExternalMethod) -> Trap {
    Error::Unsupported(format!("Dictionary overload {} {:?}", e.name, e.signature)).into()
}
fn argument(name: &str) -> Error {
    managed("System.ArgumentException", name)
}
fn modified() -> Error {
    managed(
        "System.InvalidOperationException",
        "Collection was modified; enumeration operation may not execute.",
    )
}
fn boolean(value: bool) -> Option<Value> {
    Some(Value::I32(i32::from(value)))
}
fn count(value: usize) -> Result<i32> {
    i32::try_from(value).map_err(|_| managed("System.OutOfMemoryException", "dictionary capacity"))
}

impl Runtime {
    fn dict_type(&mut self, name: &str, arguments: &[TypeHandle]) -> TypeHandle {
        let mut ty = self.builtin_type(name);
        ty.generic_args = (arguments.to_vec()).into();
        ty
    }
    fn dict_get(&self, object: ObjectRef, token: u32) -> Result<Value> {
        match self.heap.get(object)? {
            ObjectData::Instance { ty, fields } => fields
                .get(&field(ty, token))
                .cloned()
                .ok_or_else(|| invalid("Dictionary storage is uninitialized")),
            _ => Err(invalid("Dictionary requires an instance")),
        }
    }
    fn dict_put(&mut self, object: ObjectRef, token: u32, value: Value) -> Result<()> {
        match self.heap.get_mut(object)? {
            ObjectData::Instance { ty, fields } => {
                fields.insert(field(ty, token), value);
                Ok(())
            }
            _ => Err(invalid("Dictionary requires an instance")),
        }
    }
    fn dict_number(&self, object: ObjectRef, token: u32) -> Result<i32> {
        self.dict_get(object, token)?.as_i32()
    }
    fn dict_array(&self, object: ObjectRef, token: u32) -> Result<ObjectRef> {
        self.dict_get(object, token)?.as_object()
    }
    fn dict_at(&self, array: ObjectRef, index: usize) -> Result<Value> {
        match self.heap.get(array)? {
            ObjectData::Array { elements, .. } => elements
                .get(index)
                
                .ok_or_else(|| invalid("Dictionary storage index")),
            _ => Err(invalid("Dictionary storage array")),
        }
    }
    fn dict_set(&mut self, array: ObjectRef, index: usize, value: Value) -> Result<()> {
        match self.heap.get_mut(array)? {
            ObjectData::Array { elements, .. } => {
                elements.set(index, value).map_err(|_| invalid("Dictionary storage index"))?;
                Ok(())
            }
            _ => Err(invalid("Dictionary storage array")),
        }
    }
    fn dict_tick(&mut self) -> VmResult<()> {
        self.steps = self
            .steps
            .checked_add(1)
            .ok_or_else(|| Error::ResourceLimit("Dictionary execution budget overflow".into()))?;
        if self
            .config
            .max_steps
            .is_some_and(|limit| self.steps > limit)
        {
            return Err(
                Error::ResourceLimit("Dictionary exhausted execution budget".into()).into(),
            );
        }
        self.thread_safepoint()?;
        Ok(())
    }
    fn dict_epoch(&self, object: ObjectRef) -> Result<i64> {
        self.dict_get(object, EPOCH)?.as_i64()
    }
    fn dict_bump(&mut self, object: ObjectRef, enumeration: bool) -> Result<()> {
        let epoch = self.dict_epoch(object)?.wrapping_add(1);
        self.dict_put(object, EPOCH, Value::I64(epoch))?;
        if enumeration {
            let version = self.dict_number(object, VERSION)?.wrapping_add(1);
            self.dict_put(object, VERSION, Value::I32(version))?;
        }
        Ok(())
    }
    fn dict_element(&mut self, ty: &TypeHandle, which: Kind) -> TypeHandle {
        match which {
            Kind::Dictionary => self.dict_type(PAIR, &ty.generic_args),
            Kind::Keys => ty.generic_args[0].clone(),
            Kind::Values => ty.generic_args[1].clone(),
        }
    }
    fn dict_signature(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        params: &[TypeHandle],
        result: &TypeHandle,
    ) -> bool {
        if self.collection_internal_signature(e, args, params, result) {
            return true;
        }
        e.owner.is_builtin()
            && e.signature.has_this
            && !e.signature.explicit_this
            && e.signature.generic_arity == 0
            && e.method_args.is_empty()
            && e.signature.calling_convention == 0
            && e.signature.sentinel.is_none()
            && e.signature.params.len() == params.len()
            && args.len() == params.len() + 1
            && self.linq_signature_type_kind(e, &e.signature.return_type, 0)
            && e.signature
                .params
                .iter()
                .all(|sig| self.linq_signature_type_kind(e, sig, 0))
            && e.signature.params.clone().iter().zip(params).all(|(s, t)| {
                // Core-library IL names its own definitions of native types.
                self.resolve_sig(e.assembly, s, &e.owner.generic_args, &[])
                    .and_then(|ty| self.canonical_corlib_type(&ty))
                    .ok()
                    .as_ref()
                    == Some(t)
            })
            && self
                .resolve_sig(
                    e.assembly,
                    &e.signature.return_type,
                    &e.owner.generic_args,
                    &[],
                )
                .ok()
                .as_ref()
                == Some(result)
    }
    pub(crate) fn dictionary_runtime_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> Option<VmResult<Option<Value>>> {
        let own = self.base_type_name(&e.owner).ok()?;
        if own == "System.Object" {
            return None;
        }
        let declared = kind(&own).is_some() || is_dictionary_value_type(&own);
        let interface = matches!(
            own.as_str(),
            "System.Collections.Generic.IDictionary`2"
                | "System.Collections.Generic.IReadOnlyDictionary`2"
                | "System.Collections.Generic.ICollection`1"
                | "System.Collections.Generic.IReadOnlyCollection`1"
                | "System.Collections.Generic.IEnumerable`1"
                | "System.Collections.Generic.IEnumerator`1"
                | "System.Collections.IDictionary"
                | "System.Collections.ICollection"
                | "System.Collections.IEnumerable"
                | "System.Collections.IEnumerator"
                | "System.Collections.IDictionaryEnumerator"
                | "System.IDisposable"
                | "System.Runtime.Serialization.ISerializable"
                | "System.Runtime.Serialization.IDeserializationCallback"
        );
        // A Dictionary supplied as the first argument of a static operation
        // (Enumerable.Count, Object.ReferenceEquals, etc.) is not a receiver.
        if !declared && (!e.signature.has_this || !interface) {
            if !e.signature.has_this
                && ((own == "System.Runtime.Serialization.ISerializable"
                    && e.name == "GetObjectData")
                    || (own == "System.Runtime.Serialization.IDeserializationCallback"
                        && e.name == "OnDeserialization"))
            {
                return Some(Err(unsupported(e)));
            }
            return None;
        }
        let value = args.first().and_then(|v| self.deref(v).ok());
        let actual = value
            .as_ref()
            .and_then(|v| self.value_type(v).ok())
            .and_then(|ty| self.collection_native_base(&ty).ok());
        let name = actual.as_ref().and_then(|t| self.base_type_name(t).ok());
        let recognized = declared
            || name
                .as_ref()
                .is_some_and(|n| kind(n).is_some() || is_dictionary_value_type(n));
        if !recognized {
            return None;
        }
        let result = (|| {
            let owner_arity = if declared
                || matches!(
                    own.as_str(),
                    "System.Collections.Generic.IDictionary`2"
                        | "System.Collections.Generic.IReadOnlyDictionary`2"
                ) {
                2
            } else if matches!(
                own.as_str(),
                "System.Collections.Generic.ICollection`1"
                    | "System.Collections.Generic.IReadOnlyCollection`1"
                    | "System.Collections.Generic.IEnumerable`1"
                    | "System.Collections.Generic.IEnumerator`1"
            ) {
                1
            } else {
                0
            };
            if !e.owner.is_builtin() || e.owner.generic_args.len() != owner_arity {
                return Err(unsupported(e));
            }
            let ty = actual.as_ref().ok_or_else(|| unsupported(e))?;
            if ty.generic_args.len() != 2 || !ty.is_builtin() {
                let receiver = value.as_ref().and_then(|v| self.value_type(v).ok()).and_then(|t| self.type_name(&t).ok()).unwrap_or_default();
                return Err(Error::Unsupported(format!(
                    "Dictionary {} on {receiver}: no native dictionary base ({})",
                    e.name, self.type_name(ty).unwrap_or_default()
                )).into());
            }
            let name = name.as_deref().unwrap_or("");
            let mark = self.transient_roots.len();
            self.transient_roots.extend_from_slice(args);
            let result = if let Some(which) = name.strip_suffix("+Enumerator").and_then(kind) {
                self.dict_enumerator_call(e, args, ty, which)
            } else if let Some(which) = kind(name) {
                self.dict_api(e, args, ty, which)
            } else {
                Err(unsupported(e))
            };
            self.transient_roots.truncate(mark);
            result
        })();
        Some(result)
    }
}
