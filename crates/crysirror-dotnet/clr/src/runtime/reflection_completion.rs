//! Reflection invocation uses real metadata defaults and CLR primitive widening.
//! Private signature descriptors never become generic managed instantiations.
use super::*;
mod activation;
mod binding;
mod defaults;
mod delegates;
mod delegate_catalog;
mod intrinsic_members;
mod intrinsic_fields;
mod intrinsic_members_catalog;
mod discovery;
mod emit;
mod exception_search;
mod expressions;
pub(crate) use exception_search::{InterpretedHandlerKind, InterpretedHandlerScope};
mod invoke;
#[cfg(test)]
mod tests;

const MISSING: &str = "System.Reflection.Missing";
const DBNULL: &str = "System.DBNull";
const SENTINEL: u32 = 0xfb81_0001;
const DEFAULT_BINDER: u32 = 0xfb81_0002;
const NO_DEFAULT: u32 = 0xfb81_0003;
const CONSTANT_VALUE: u32 = 0xfb81_0004;
const EMPTY_TYPES: u32 = 0xfb81_0006;
const EXACT_BINDING: i32 = 0x1_0000;
const DO_NOT_WRAP: i32 = 0x0200_0000;

fn field(ty: &TypeHandle, token: u32) -> FieldHandle {
    FieldHandle::new(usize::MAX, token, ty.clone())
}
fn argument(message: &str) -> Error {
    managed("System.ArgumentException", message)
}
fn null(name: &str) -> Error {
    managed("System.ArgumentNullException", name)
}
fn unsupported(e: &ExternalMethod) -> Trap {
    Error::Unsupported(format!(
        "reflection completion {} {:?}",
        e.name, e.signature
    ))
    .into()
}

impl Runtime {
    pub(super) fn reflection_interpreted_enter(&mut self) -> Result<(u64, FieldHandle, i32)> {
        let owner = self.builtin_type("UnityClr.InterpretedEvaluation");
        let key = field(&owner, 0xfd25_0010);
        let thread = self.thread_id;
        let previous = self
            .thread_statics
            .get(&thread)
            .and_then(|fields| fields.get(&key))
            .map(Value::as_i32)
            .transpose()?
            .unwrap_or(0);
        if self.frames.len().saturating_add(previous as usize) >= self.config.max_frames.min(192) {
            return Err(Error::ResourceLimit(
                "interpreted callback depth exceeded".into(),
            ));
        }
        self.thread_statics
            .entry(thread)
            .or_default()
            .insert(key.clone(), Value::I32(previous + 1));
        Ok((thread, key, previous))
    }

    pub(super) fn reflection_interpreted_exit(&mut self, state: (u64, FieldHandle, i32)) {
        let (thread, key, previous) = state;
        if previous == 0 {
            self.thread_statics.entry(thread).or_default().remove(&key);
        } else {
            self.thread_statics
                .entry(thread)
                .or_default()
                .insert(key, Value::I32(previous));
        }
    }

    /// Resolve a declaration without initializing any managed singleton. The
    /// loader validates a guest MemberRef before calling the initializing path.
    pub(crate) fn reflection_completion_field_type(
        &mut self,
        owner: &TypeHandle,
        name: &str,
    ) -> Result<Option<TypeHandle>> {
        if let Some(ty) = self.emit_field_type(owner, name) {
            return Ok(Some(ty));
        }
        if !owner.is_builtin() || !owner.generic_args.is_empty() {
            return Ok(None);
        }
        let declaring = self.base_type_name(owner)?;
        Ok(Some(match (declaring.as_str(), name) {
            (MISSING, "Value") => self.builtin_type(MISSING),
            ("System.Type", "Missing") => TypeHandle::builtin(28),
            (DBNULL, "Value") => self.builtin_type(DBNULL),
            ("System.Type", "EmptyTypes") => {
                let element = self.builtin_type("System.Type");
                self.compound_type(element, CompoundTypeKind::Vector)?
            }
            _ => return Ok(None),
        }))
    }

    pub(crate) fn reflection_completion_field(
        &mut self,
        owner: &TypeHandle,
        name: &str,
    ) -> Result<Option<(FieldHandle, TypeHandle)>> {
        if let Some(field) = self.emit_field(owner, name)? {
            return Ok(Some(field));
        }
        let Some(result) = self.reflection_completion_field_type(owner, name)? else {
            return Ok(None);
        };
        let declaring = self.base_type_name(owner)?;
        if declaring == "System.Type" && name == "EmptyTypes" {
            let element = self.builtin_type("System.Type");
            let key = field(owner, EMPTY_TYPES);
            let value = self.arr_empty(&element)?;
            self.statics.insert(key.clone(), value);
            return Ok(Some((key, result)));
        }
        let singleton = match (declaring.as_str(), name) {
            (MISSING, "Value") | ("System.Type", "Missing") => MISSING,
            (DBNULL, "Value") => DBNULL,
            _ => return Ok(None),
        };
        let value = self.reflection_sentinel(singleton)?;
        let handle = field(owner, SENTINEL);
        self.statics.insert(handle.clone(), value);
        Ok(Some((handle, result)))
    }
    fn reflection_sentinel(&mut self, name: &str) -> Result<Value> {
        let ty = self.builtin_type(name);
        let key = field(&ty, SENTINEL);
        if let Some(value) = self.statics.get(&key) {
            return Ok(value.clone());
        }
        let value = Value::Object(self.heap.allocate(ObjectData::Instance {
            ty,
            fields: crate::value::FieldMap::new(),
        })?);
        self.statics.insert(key, value.clone());
        Ok(value)
    }
    fn reflection_default_binder(&mut self) -> Result<Value> {
        let owner = self.builtin_type("System.Type");
        let key = field(&owner, DEFAULT_BINDER);
        if let Some(value) = self.statics.get(&key) {
            return Ok(value.clone());
        }
        let ty = self.builtin_type("System.DefaultBinder");
        let value = Value::Object(self.heap.allocate(ObjectData::Instance {
            ty,
            fields: crate::value::FieldMap::new(),
        })?);
        self.statics.insert(key, value.clone());
        Ok(value)
    }
    fn reflection_is_sentinel(&mut self, value: &Value, name: &str) -> Result<bool> {
        if matches!(value, Value::Null) {
            return Ok(false);
        }
        let ty = self.value_type(value)?;
        Ok(ty.is_builtin() && ty.generic_args.is_empty() && self.base_type_name(&ty)? == name)
    }
    fn reflection_shape(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        arity: usize,
    ) -> VmResult<(Vec<String>, String)> {
        if !e.owner.is_builtin()
            || !e.owner.generic_args.is_empty()
            || e.signature.explicit_this
            || e.signature.calling_convention != 0
            || e.signature.sentinel.is_some()
            || e.signature.generic_arity as usize != arity
            || e.method_args.len() != arity
            || e.signature.params.len() + usize::from(e.signature.has_this) != args.len()
            || !e
                .signature
                .params
                .iter()
                .chain(std::iter::once(&e.signature.return_type))
                .all(|sig| self.linq_signature_type_kind(e, sig, 0))
        {
            return Err(unsupported(e));
        }
        let mut params = Vec::new();
        for sig in &e.signature.params {
            let ty = self.resolve_sig(e.assembly, sig, &[], &e.method_args)?;
            params.push(self.type_name(&ty)?);
        }
        let returned =
            self.resolve_sig(e.assembly, &e.signature.return_type, &[], &e.method_args)?;
        Ok((params, self.type_name(&returned)?))
    }
    pub(crate) fn reflection_completion_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> Option<VmResult<Option<Value>>> {
        if let Some(result) = self.emitted_call(e, args) {
            return Some(result);
        }
        if let Some(result) = self.expression_call(e, args) {
            return Some(result);
        }
        if let Some(result) = self.reflection_binding_call(e, args) {
            return Some(result);
        }
        if !e.owner.is_builtin() {
            return None;
        }
        let owner = self.base_type_name(&e.owner).ok()?;
        let name = e.name.as_str();
        let dbnull_text = owner == "System.Object"
            && name == "ToString"
            && e.signature.has_this
            && args
                .first()
                .is_some_and(|value| self.reflection_is_sentinel(value, DBNULL).unwrap_or(false));
        let recognized = dbnull_text
            || owner == "System.Reflection.ParameterInfo"
                && matches!(
                    name,
                    "get_HasDefaultValue" | "get_DefaultValue" | "get_RawDefaultValue"
                )
            || matches!(
                owner.as_str(),
                "System.Reflection.MethodInfo"
                    | "System.Reflection.MethodBase"
                    | "System.Reflection.ConstructorInfo"
            ) && name == "Invoke"
            || matches!(
                owner.as_str(),
                "System.Reflection.MethodInfo" | "System.Delegate"
            ) && name == "CreateDelegate"
            || owner == "System.Delegate" && name == "DynamicInvoke"
            || owner == "System.Type" && name == "get_DefaultBinder"
            || matches!(
                owner.as_str(),
                "System.Type" | "System.RuntimeType" | "System.Reflection.TypeInfo"
            ) && matches!(name, "GetConstructor" | "GetConstructors")
            || owner == "System.Reflection.EventInfo"
                && matches!(name, "AddEventHandler" | "RemoveEventHandler")
            || owner == "System.Reflection.ParameterModifier"
                && matches!(name, ".ctor" | "get_Item" | "set_Item")
            || owner == DBNULL && matches!(name, "ToString" | "GetTypeCode")
            || matches!(
                owner.as_str(),
                "System.Runtime.CompilerServices.DecimalConstantAttribute"
                    | "System.Runtime.CompilerServices.DateTimeConstantAttribute"
            ) && matches!(name, ".ctor" | "get_Value")
            || owner == "System.Runtime.CompilerServices.CustomConstantAttribute"
                && matches!(name, ".ctor" | "get_Value")
            || owner == "System.Reflection.Binder" && matches!(name, ".ctor" | "ChangeType");
        if !recognized {
            return None;
        }
        let mark = self.transient_roots.len();
        self.transient_roots.extend_from_slice(args);
        let result = (|| {
            let arity = usize::from(
                owner == "System.Reflection.MethodInfo"
                    && name == "CreateDelegate"
                    && e.signature.generic_arity == 1,
            );
            let (params, result) = self.reflection_shape(e, args, arity)?;
            let params: Vec<_> = params.iter().map(String::as_str).collect();
            if dbnull_text {
                if !e.signature.has_this || !params.is_empty() || result != "System.String" {
                    return Err(unsupported(e));
                }
                return Ok(Some(Value::Object(self.string("")?)));
            }
            if name == "CreateDelegate" {
                return self.reflection_create_delegate(e, args, &owner, &params, &result);
            }
            if owner == "System.Delegate" && name == "DynamicInvoke" {
                return self.reflection_dynamic_invoke(e, args, &params, &result);
            }
            if matches!(name, "GetConstructor" | "GetConstructors") {
                return self.reflection_constructor_discovery(e, args, &params, &result);
            }
            if owner == "System.Reflection.ParameterModifier" {
                return self.reflection_parameter_modifier(e, args, &params, &result);
            }
            if owner == "System.Reflection.EventInfo" {
                return self.reflection_event_handler_call(e, args, &params, &result);
            }
            if name == "get_DefaultBinder" {
                if e.signature.has_this
                    || !params.is_empty()
                    || result != "System.Reflection.Binder"
                {
                    return Err(unsupported(e));
                }
                return self
                    .reflection_default_binder()
                    .map(Some)
                    .map_err(Into::into);
            }
            if !e.signature.has_this {
                return Err(unsupported(e));
            }
            if owner == "System.Reflection.ParameterInfo" {
                if !params.is_empty()
                    || result
                        != if name == "get_HasDefaultValue" {
                            "System.Boolean"
                        } else {
                            "System.Object"
                        }
                {
                    return Err(unsupported(e));
                }
                return self
                    .reflection_parameter_default_call(&args[0], name)
                    .map(Some);
            }
            if name == "Invoke" {
                return self.reflection_invoke_api(e, args, &owner, &params, &result);
            }
            if owner == "System.Reflection.Binder" {
                if name == ".ctor" && params.is_empty() && result == "System.Void" {
                    return Ok(None);
                }
                if name == "ChangeType"
                    && params
                        == [
                            "System.Object",
                            "System.Type",
                            "System.Globalization.CultureInfo",
                        ]
                    && result == "System.Object"
                    && self.reflection_is_sentinel(&args[0], "System.DefaultBinder")?
                {
                    return Err(managed(
                        "System.NotSupportedException",
                        "DefaultBinder does not implement ChangeType",
                    )
                    .into());
                }
                return Err(unsupported(e));
            }
            if owner == "System.Runtime.CompilerServices.CustomConstantAttribute"
                && name == "get_Value"
                && params.is_empty()
                && result == "System.Object"
            {
                let actual = self.value_type(&args[0])?;
                if actual.is_builtin()
                    && self.base_type_name(&actual)?
                        == "System.Runtime.CompilerServices.DateTimeConstantAttribute"
                {
                    let value = match self.heap.get(args[0].as_object()?)? {
                        ObjectData::Instance { fields, .. } => fields
                            .get(&field(&actual, CONSTANT_VALUE))
                            .cloned()
                            .ok_or_else(|| invalid("uninitialized constant attribute"))?,
                        _ => {
                            return Err(
                                invalid("constant attribute requires instance storage").into()
                            )
                        }
                    };
                    let datetime = self.builtin_type("System.DateTime");
                    return Ok(Some(self.box_for_type(value, &datetime)?));
                }
                return Err(unsupported(e));
            }
            if matches!(
                owner.as_str(),
                "System.Runtime.CompilerServices.DecimalConstantAttribute"
                    | "System.Runtime.CompilerServices.DateTimeConstantAttribute"
            ) {
                let datetime = owner == "System.Runtime.CompilerServices.DateTimeConstantAttribute";
                let ty = self.builtin_type(if datetime {
                    "System.DateTime"
                } else {
                    "System.Decimal"
                });
                if name == ".ctor" {
                    if result != "System.Void"
                        || !(datetime && params == ["System.Int64"]
                            || !datetime
                                && (params
                                    == [
                                        "System.Byte",
                                        "System.Byte",
                                        "System.Int32",
                                        "System.Int32",
                                        "System.Int32",
                                    ]
                                    || params
                                        == [
                                            "System.Byte",
                                            "System.Byte",
                                            "System.UInt32",
                                            "System.UInt32",
                                            "System.UInt32",
                                        ]))
                    {
                        return Err(unsupported(e));
                    }
                    let value = if datetime {
                        let ticks = args[1].as_i64()?;
                        if !(0..=3_155_378_975_999_999_999).contains(&ticks) {
                            return Err(
                                managed("System.ArgumentOutOfRangeException", "ticks").into()
                            );
                        }
                        self.time_value("System.DateTime", ticks, 0, 0)
                    } else {
                        let scale = args[1].as_i32()? as u8;
                        if scale > 28 {
                            return Err(
                                managed("System.ArgumentOutOfRangeException", "scale").into()
                            );
                        }
                        let flags = u32::from(scale) << 16
                            | if args[2].as_i32()? as u8 != 0 {
                                0x8000_0000
                            } else {
                                0
                            };
                        self.decimal_from_resource_bits([
                            args[5].as_i32()? as u32,
                            args[4].as_i32()? as u32,
                            args[3].as_i32()? as u32,
                            flags,
                        ])?
                    };
                    let object = args[0].as_object()?;
                    match self.heap.get_mut(object)? {
                        ObjectData::Instance { ty, fields } => {
                            fields.insert(field(ty, CONSTANT_VALUE), value);
                        }
                        _ => {
                            return Err(
                                invalid("constant attribute requires instance storage").into()
                            )
                        }
                    }
                    return Ok(None);
                }
                if !params.is_empty()
                    || result
                        != if datetime {
                            "System.Object"
                        } else {
                            "System.Decimal"
                        }
                {
                    return Err(unsupported(e));
                }
                let value = match self.heap.get(args[0].as_object()?)? {
                    ObjectData::Instance { ty, fields } => fields
                        .get(&field(ty, CONSTANT_VALUE))
                        .cloned()
                        .ok_or_else(|| invalid("uninitialized constant attribute"))?,
                    _ => return Err(invalid("constant attribute requires instance storage").into()),
                };
                return Ok(Some(if datetime {
                    self.box_for_type(value, &ty)?
                } else {
                    value
                }));
            }
            if owner == "System.Runtime.CompilerServices.CustomConstantAttribute"
                && name == ".ctor"
                && params.is_empty()
                && result == "System.Void"
            {
                return Ok(None);
            }
            if owner == DBNULL
                && name == "ToString"
                && result == "System.String"
                && (params.is_empty() || params == ["System.IFormatProvider"])
            {
                return Ok(Some(Value::Object(self.string("")?)));
            }
            if owner == DBNULL
                && name == "GetTypeCode"
                && params.is_empty()
                && result == "System.TypeCode"
            {
                return Ok(Some(Value::I32(2)));
            }
            Err(unsupported(e))
        })();
        self.transient_roots.truncate(mark);
        Some(result)
    }
    pub(crate) fn reflection_private_callback(
        &mut self,
        receiver: Value,
        owner: &str,
        name: &str,
        parameters: Vec<TypeHandle>,
        returned: TypeHandle,
        values: &[Value],
    ) -> VmResult<Value> {
        let mark = self.transient_roots.len();
        self.transient_roots.push(receiver.clone());
        self.transient_roots.extend_from_slice(values);
        let result = (|| {
            let count = parameters.len();
            let returns_void = returned == TypeHandle::builtin(1);
            let mut types = parameters;
            types.push(returned);
            let descriptor = ExternalMethod {
                owner: self.builtin_type(owner),
                name: name.into(),
                assembly: usize::MAX,
                method_token: None,
                method_args: types,
                signature: MethodSig {
                    has_this: true,
                    explicit_this: false,
                    generic_arity: 0,
                    calling_convention: 0,
                    sentinel: None,
                    params: (0..count)
                        .map(|index| TypeSig::MVar(index as u32))
                        .collect(),
                    return_type: TypeSig::MVar(count as u32),
                },
            };
            let mut target = self.virtual_target(CallTarget::External(std::sync::Arc::new(descriptor)), &receiver)?;
            if let CallTarget::Managed(method) = &mut target {
                if self
                    .assembly(method.assembly)?
                    .method(method.token)?
                    .signature
                    .generic_arity
                    != 0
                {
                    return Err(
                        invalid("reflection private callback resolved a generic method").into(),
                    );
                }
                method.method_args.clear();
            }
            let actual_owner = self.target_owner(&target)?;
            let receiver = if self.is_value_type(&actual_owner)? {
                match receiver {
                    Value::Object(object) if matches!(self.heap.get(object)?, ObjectData::Boxed { ty, .. } if ty == &actual_owner) => {
                        Value::ByRef(ManagedByRef::Boxed(object))
                    }
                    value => value,
                }
            } else {
                receiver
            };
            let mut args = vec![receiver];
            args.extend_from_slice(values);
            match self.invoke_target(target, args)? {
                None if returns_void => Ok(Value::Null),
                None => Err(invalid("reflection callback returned void").into()),
                Some(_) if returns_void => Err(invalid("void reflection callback returned a value").into()),
                Some(value) => Ok(value),
            }
        })();
        self.transient_roots.truncate(mark);
        result
    }
}
