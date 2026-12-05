//! Selected binary resources and exact, already-loaded satellite lookup.
//! Managed entries, caches, readers and cursors are ordinary traced objects.
use super::*;
mod culture;
mod file_format;
mod manager;
mod reader;
#[cfg(test)]
mod tests;

const MANAGER: &str = "System.Resources.ResourceManager";
const SET: &str = "System.Resources.ResourceSet";
const RUNTIME_SET: &str = "System.Resources.RuntimeResourceSet";
const READER: &str = "System.Resources.ResourceReader";
const ENUMERATOR: &str = "UnityClr.ResourceEnumerator";
const CULTURE: &str = "System.Globalization.CultureInfo";
const ENTRIES: u32 = 0xf9a0_0001;
const CLOSED: u32 = 0xf9a0_0002;
const SOURCE: u32 = 0xf9a0_0003;
const MODE: u32 = 0xf9a0_0004;
const NAME: u32 = 0xf9a0_0005;
const CODE: u32 = 0xf9a0_0006;
const DATA: u32 = 0xf9a0_0007;
const CACHED: u32 = 0xf9a0_0008;
const VALUE: u32 = 0xf9a0_0009;
const CUSTOM: u32 = 0xf9a0_000a;
const POSITION: u32 = 0xf9a0_000b;
const COUNT: u32 = 0xf9a0_000c;
const ASSEMBLY: u32 = 0xf9a0_0010;
const BASE: u32 = 0xf9a0_0011;
const IGNORE: u32 = 0xf9a0_0012;
const CACHE: u32 = 0xf9a0_0013;
const SET_TYPE: u32 = 0xf9a0_0014;
const CULTURE_NAME: u32 = 0xf9a0_0020;
const CULTURE_CACHE: u32 = 0xf9a0_0021;

fn field(ty: &TypeHandle, token: u32) -> FieldHandle {
    FieldHandle::new(usize::MAX, token, ty.clone())
}
fn unsupported(e: &ExternalMethod) -> Trap {
    Error::Unsupported(format!(
        "resource library method {} {:?}",
        e.name, e.signature
    ))
    .into()
}
fn null(name: &str) -> Error {
    managed("System.ArgumentNullException", name)
}
fn invalid_operation(message: &str) -> Error {
    managed("System.InvalidOperationException", message)
}

impl Runtime {
    pub(crate) fn resource_manager_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> Option<VmResult<Option<Value>>> {
        if !e.owner.is_builtin() {
            return None;
        }
        let owner = self.base_type_name(&e.owner).ok()?;
        let actual = args
            .first()
            .and_then(|v| self.value_type(v).ok())
            .and_then(|ty| self.base_type_name(&ty).ok())
            .unwrap_or_default();
        let direct = matches!(
            owner.as_str(),
            MANAGER | SET | RUNTIME_SET | READER | ENUMERATOR
        );
        let culture = owner == CULTURE
            && matches!(
                e.name.as_str(),
                ".ctor" | "GetCultureInfo" | "get_Name" | "get_Parent"
            );
        let interface = matches!(
            owner.as_str(),
            "System.IDisposable"
                | "System.Collections.IEnumerable"
                | "System.Collections.IEnumerator"
                | "System.Collections.IDictionaryEnumerator"
                | "System.Resources.IResourceReader"
        ) && matches!(actual.as_str(), SET | RUNTIME_SET | READER | ENUMERATOR);
        if !direct && !culture && !interface {
            return None;
        }
        Some((|| {
            if e.signature.explicit_this
                || e.signature.calling_convention != 0
                || e.signature.sentinel.is_some()
                || e.signature.generic_arity != 0
                || !e.method_args.is_empty()
                || !e.owner.generic_args.is_empty()
                || args.len() != e.signature.params.len() + usize::from(e.signature.has_this)
            {
                return Err(unsupported(e));
            }
            let parameters = e
                .signature
                .params
                .iter()
                .map(|s| {
                    let ty = self.resolve_sig(e.assembly, s, &[], &[])?;
                    self.type_name(&ty)
                })
                .collect::<Result<Vec<_>>>()?;
            let result_ty = self.resolve_sig(e.assembly, &e.signature.return_type, &[], &[])?;
            let result = self.type_name(&result_ty)?;
            let p: Vec<&str> = parameters.iter().map(String::as_str).collect();
            if culture {
                return self.resource_culture_call(e, args, &p, &result);
            }
            if !e.signature.has_this {
                return Err(unsupported(e));
            }
            if matches!(args[0], Value::Null) {
                return Err(managed("System.NullReferenceException", "resource receiver").into());
            }
            let object = args[0].as_object()?;
            if actual == MANAGER {
                self.resource_manager_dispatch(e, args, object, &p, &result)
            } else if actual == ENUMERATOR {
                self.resource_enumerator_dispatch(e, object, &owner, &p, &result)
            } else if matches!(actual.as_str(), SET | RUNTIME_SET | READER) {
                let allowed = if actual == READER {
                    matches!(
                        owner.as_str(),
                        READER
                            | "System.Resources.IResourceReader"
                            | "System.Collections.IEnumerable"
                            | "System.IDisposable"
                    )
                } else {
                    owner == SET
                        || actual == RUNTIME_SET && owner == RUNTIME_SET
                        || matches!(
                            owner.as_str(),
                            "System.Collections.IEnumerable" | "System.IDisposable"
                        )
                };
                if !allowed {
                    return Err(unsupported(e));
                }
                self.resource_reader_dispatch(e, args, object, &owner, &actual, &p, &result)
            } else {
                Err(unsupported(e))
            }
        })())
    }
    fn rm_get(&self, object: ObjectRef, token: u32) -> Result<Value> {
        match self.heap.get(object)? {
            ObjectData::Instance { ty, fields } => fields
                .get(&field(ty, token))
                .cloned()
                .ok_or_else(|| invalid("uninitialized resource object")),
            _ => Err(invalid("resource object must be an instance")),
        }
    }
    fn rm_set(&mut self, object: ObjectRef, token: u32, value: Value) -> Result<()> {
        match self.heap.get_mut(object)? {
            ObjectData::Instance { ty, fields } => {
                fields.insert(field(ty, token), value);
                Ok(())
            }
            _ => Err(invalid("resource object must be an instance")),
        }
    }
    fn rm_instance(&mut self, name: &str, values: &[(u32, Value)]) -> Result<Value> {
        let ty = self.builtin_type(name);
        let fields = values
            .iter()
            .map(|(token, value)| (field(&ty, *token), value.clone()))
            .collect();
        Ok(Value::Object(
            self.heap.allocate(ObjectData::Instance { ty, fields })?,
        ))
    }
    fn rm_bytes(&mut self, bytes: &[u8]) -> Result<Value> {
        Ok(Value::Object(self.make_array(
            TypeHandle::builtin(5),
            bytes.iter().map(|b| Value::I32(i32::from(*b))).collect(),
        )?))
    }
    fn rm_byte_values(&self, value: &Value) -> Result<Vec<u8>> {
        self.array_elements(value)?
            .iter()
            .map(|v| Ok(v.as_i32()? as u8))
            .collect()
    }
    fn rm_name(&self, value: &Value) -> Result<Vec<u16>> {
        if matches!(value, Value::Null) {
            return Err(null("name"));
        }
        self.string_value(value)
    }
    fn rm_work(&mut self, amount: usize) -> VmResult<()> {
        self.steps = self
            .steps
            .checked_add((amount / 64 + 1) as u64)
            .ok_or_else(|| Error::ResourceLimit("resource work counter".into()))?;
        if self
            .config
            .max_steps
            .is_some_and(|limit| self.steps > limit)
        {
            return Err(Error::ResourceLimit("maximum instruction count exceeded".into()).into());
        }
        self.thread_safepoint()?;
        Ok(())
    }
    fn rm_initialize(
        &mut self,
        object: ObjectRef,
        bytes: &[u8],
        source: Value,
        mode: i32,
    ) -> VmResult<()> {
        let _root = self.root(object)?;
        let _source = if let Value::Object(o) = &source {
            Some(self.root(*o)?)
        } else {
            None
        };
        self.rm_work(bytes.len())?;
        let parsed = file_format::parse(bytes)?;
        let mut entries = Vec::with_capacity(parsed.len());
        for entry in parsed {
            let name = Value::Object(self.string_utf16(entry.name)?);
            let data = self.rm_bytes(&entry.payload)?;
            let custom = match entry.custom_type {
                Some(name) => Value::Object(self.string(&name)?),
                None => Value::Null,
            };
            entries.push(self.rm_instance(
                "UnityClr.ResourceEntry",
                &[
                    (NAME, name),
                    (CODE, Value::I32(entry.code as i32)),
                    (DATA, data),
                    (CUSTOM, custom),
                    (CACHED, Value::I32(0)),
                    (VALUE, Value::Null),
                ],
            )?);
        }
        let array = self.make_array(TypeHandle::builtin(28), entries)?;
        self.rm_set(object, ENTRIES, Value::Object(array))?;
        self.rm_set(object, CLOSED, Value::I32(0))?;
        self.rm_set(object, SOURCE, source)?;
        self.rm_set(object, MODE, Value::I32(mode))?;
        if mode == 2 {
            for entry in self.rm_entries(object)? {
                self.rm_entry_value(entry, true)?;
            }
        }
        Ok(())
    }
    fn rm_entries(&self, object: ObjectRef) -> Result<Vec<ObjectRef>> {
        self.array_elements(&self.rm_get(object, ENTRIES)?)?
            .iter()
            .map(Value::as_object)
            .collect()
    }
    fn rm_check_open(&self, object: ObjectRef, reader: bool) -> Result<()> {
        if self.rm_get(object, CLOSED)?.as_i32()? != 0 {
            Err(managed(
                if reader {
                    "System.InvalidOperationException"
                } else {
                    "System.ObjectDisposedException"
                },
                "resource reader/set is closed",
            ))
        } else {
            Ok(())
        }
    }
    fn rm_entry_value(&mut self, entry: ObjectRef, cache_all: bool) -> Result<Value> {
        if self.rm_get(entry, CACHED)?.as_i32()? != 0 {
            return self.rm_get(entry, VALUE);
        }
        let code = self.rm_get(entry, CODE)?.as_i32()? as u32;
        let bytes = self.rm_byte_values(&self.rm_get(entry, DATA)?)?;
        let mut input = file_format::Cursor::new(&bytes);
        let value = match code {
            0 => Value::Null,
            1 => Value::Object(self.string(&input.string()?)?),
            2 => self.box_for_type(
                Value::I32(i32::from(input.u8()? != 0)),
                &TypeHandle::builtin(2),
            )?,
            3 => self.box_for_type(Value::I32(i32::from(input.u16()?)), &TypeHandle::builtin(3))?,
            4 => self.box_for_type(Value::I32(i32::from(input.u8()?)), &TypeHandle::builtin(5))?,
            5 => self.box_for_type(
                Value::I32(i32::from(input.u8()? as i8)),
                &TypeHandle::builtin(4),
            )?,
            6 => self.box_for_type(
                Value::I32(i32::from(input.u16()? as i16)),
                &TypeHandle::builtin(6),
            )?,
            7 => self.box_for_type(Value::I32(i32::from(input.u16()?)), &TypeHandle::builtin(7))?,
            8 => self.box_for_type(Value::I32(input.u32()? as i32), &TypeHandle::builtin(8))?,
            9 => self.box_for_type(Value::I32(input.u32()? as i32), &TypeHandle::builtin(9))?,
            10 => self.box_for_type(Value::I64(input.u64()? as i64), &TypeHandle::builtin(10))?,
            11 => self.box_for_type(Value::I64(input.u64()? as i64), &TypeHandle::builtin(11))?,
            12 => self.box_for_type(
                Value::F32(f32::from_bits(input.u32()?)),
                &TypeHandle::builtin(12),
            )?,
            13 => self.box_for_type(
                Value::F64(f64::from_bits(input.u64()?)),
                &TypeHandle::builtin(13),
            )?,
            14 => {
                let bits = [input.u32()?, input.u32()?, input.u32()?, input.u32()?];
                let value = self.decimal_from_resource_bits(bits)?;
                let ty = self.builtin_type("System.Decimal");
                self.box_for_type(value, &ty)?
            }
            15 => {
                let binary = input.u64()?;
                if binary >> 63 != 0 {
                    return Err(Error::Unsupported(
                        "local DateTime binary resource requires a timezone provider".into(),
                    ));
                }
                let ticks = (binary & 0x3fff_ffff_ffff_ffff) as i64;
                if ticks > 3_155_378_975_999_999_999 {
                    return Err(file_format::corrupt());
                }
                let value = self.time_value("System.DateTime", ticks, (binary >> 62) as i32, 0);
                let ty = self.builtin_type("System.DateTime");
                self.box_for_type(value, &ty)?
            }
            16 => {
                let value = self.time_value("System.TimeSpan", input.u64()? as i64, 0, 0);
                let ty = self.builtin_type("System.TimeSpan");
                self.box_for_type(value, &ty)?
            }
            32 | 33 => {
                let length = input.length()?;
                let payload = self.rm_bytes(input.take(length)?)?;
                if code == 33 {
                    self.resource_managed_stream(payload.as_object()?)?
                } else {
                    payload
                }
            }
            _ => {
                return Err(Error::Unsupported(
                    "serialized custom .resources values are not deserialized".into(),
                ))
            }
        };
        if code <= 16 || cache_all {
            self.rm_set(entry, VALUE, value.clone())?;
            self.rm_set(entry, CACHED, Value::I32(1))?;
        }
        Ok(value)
    }
    fn rm_find(&self, object: ObjectRef, name: &[u16], ignore: bool) -> Result<Option<ObjectRef>> {
        let entries = self.rm_entries(object)?;
        for entry in &entries {
            if self.string_value(&self.rm_get(*entry, NAME)?)? == name {
                return Ok(Some(*entry));
            }
        }
        if !ignore {
            return Ok(None);
        }
        // Unicode casing needs an ICU/NLS-compatible table, not Rust full casing.
        if name.iter().any(|c| *c > 127) {
            return Err(Error::Unsupported(
                "resource IgnoreCase for non-ASCII keys".into(),
            ));
        }
        let mut folded = HashMap::default();
        for entry in entries {
            let key = self.string_value(&self.rm_get(entry, NAME)?)?;
            if key.iter().any(|c| *c > 127) {
                return Err(Error::Unsupported(
                    "resource IgnoreCase for non-ASCII keys".into(),
                ));
            }
            let key: Vec<u16> = key
                .into_iter()
                .map(|c| (c as u8).to_ascii_lowercase() as u16)
                .collect();
            if folded.insert(key, entry).is_some() {
                return Err(managed(
                    "System.ArgumentException",
                    "duplicate resource keys under IgnoreCase",
                ));
            }
        }
        let name: Vec<u16> = name
            .iter()
            .map(|c| (*c as u8).to_ascii_lowercase() as u16)
            .collect();
        Ok(folded.get(&name).copied())
    }
}
