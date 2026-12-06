//! SafeHandle and CriticalHandle managed lifetime protocols.
//!
//! The domain execution permit serializes each state transition. No heap borrow
//! or stale state survives a guest callback: SafeHandle repeats its comparison
//! after IsInvalid, just as the reference implementation repeats its CAS.
use super::*;
mod buffer;

#[cfg(test)]
mod tests;

const SAFE: &str = "System.Runtime.InteropServices.SafeHandle";
const BUFFER: &str = "System.Runtime.InteropServices.SafeBuffer";
const CRITICAL: &str = "System.Runtime.InteropServices.CriticalHandle";
const FINALIZER: &str = "System.Runtime.ConstrainedExecution.CriticalFinalizerObject";
const SAFE_ZERO: &str = "Microsoft.Win32.SafeHandles.SafeHandleZeroOrMinusOneIsInvalid";
const SAFE_MINUS: &str = "Microsoft.Win32.SafeHandles.SafeHandleMinusOneIsInvalid";
const CRITICAL_ZERO: &str = "Microsoft.Win32.SafeHandles.CriticalHandleZeroOrMinusOneIsInvalid";
const CRITICAL_MINUS: &str = "Microsoft.Win32.SafeHandles.CriticalHandleMinusOneIsInvalid";
const MARSHAL: &str = "System.Runtime.InteropServices.Marshal";
const DISPOSED: &str = "System.ObjectDisposedException";

const HANDLE: u32 = 0xf9e0_0001;
const STATE: u32 = 0xf9e0_0002;
const OWNS: u32 = 0xf9e0_0003;
const INITIALIZED: u32 = 0xf9e0_0004;
const LAST_ERROR: u32 = 0xf9e0_0005;
const OBJECT_NAME: u32 = 0xf9e0_0006;
const EXCEPTION_MESSAGE: u32 = 0xff00_0021;
const CLOSED: u32 = 1;
const DISPOSED_BIT: u32 = 2;
const REF_ONE: u32 = 4;
const REF_MASK: u32 = !3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Family {
    Safe,
    Critical,
}
impl Family {
    fn name(self) -> &'static str {
        match self {
            Self::Safe => SAFE,
            Self::Critical => CRITICAL,
        }
    }
}

fn family(name: &str) -> Option<Family> {
    match name {
        SAFE | SAFE_ZERO | SAFE_MINUS | BUFFER => Some(Family::Safe),
        CRITICAL | CRITICAL_ZERO | CRITICAL_MINUS => Some(Family::Critical),
        _ => None,
    }
}

fn field(owner: &TypeHandle, token: u32) -> FieldHandle {
    FieldHandle::new(usize::MAX, token, owner.clone())
}

fn unsupported(e: &ExternalMethod) -> Trap {
    Error::Unsupported(format!("safe-handle contract or signature {}", e.name)).into()
}

pub(crate) fn parents(name: &str, ty: &TypeHandle) -> Vec<(&'static str, Vec<TypeHandle>)> {
    if !ty.generic_args.is_empty() {
        return vec![];
    }
    match name {
        FINALIZER => vec![("System.Object", vec![])],
        SAFE | CRITICAL => vec![(FINALIZER, vec![]), ("System.IDisposable", vec![])],
        SAFE_ZERO | SAFE_MINUS => vec![(SAFE, vec![])],
        BUFFER => vec![(SAFE_ZERO, vec![])],
        CRITICAL_ZERO | CRITICAL_MINUS => vec![(CRITICAL, vec![])],
        _ => vec![],
    }
}

pub(crate) fn resolve_intrinsic_field(
    vm: &mut Runtime,
    owner: &TypeHandle,
    name: &str,
    assembly: usize,
    signature: &TypeSig,
    method_args: &[TypeHandle],
) -> Result<Option<FieldHandle>> {
    if !owner.is_builtin() || !owner.generic_args.is_empty() || name != "handle" {
        return Ok(None);
    }
    let Some(kind) = family(&vm.base_type_name(owner)?) else {
        return Ok(None);
    };
    if !matches!(signature, TypeSig::I | TypeSig::ValueType(_))
        || vm.resolve_sig(assembly, signature, &[], method_args)? != TypeHandle::builtin(24)
    {
        return Err(Error::MissingField(format!(
            "{}::handle has an incompatible signature",
            vm.type_name(owner)?
        )));
    }
    let base = vm.builtin_type(kind.name());
    Ok(Some(field(&base, HANDLE)))
}

impl Runtime {
    /// First intrinsic base, preserving actual metadata identity and inheritance.
    fn safe_handle_base(&mut self, ty: &TypeHandle) -> Result<Option<TypeHandle>> {
        let mut current = ty.clone();
        let mut seen = HashSet::default();
        loop {
            if current.is_builtin() {
                let name = self.base_type_name(&current)?;
                return Ok((current.generic_args.is_empty()
                    && (family(&name).is_some() || name == FINALIZER))
                    .then_some(current));
            }
            if !seen.insert(current.clone()) || seen.len() > 128 {
                return Err(Error::TypeLoad(
                    "cyclic critical-finalizer inheritance".into(),
                ));
            }
            let definition = self
                .assembly(current.assembly)?
                .type_def(current.token)?
                .clone();
            let Some(base) = definition.extends else {
                return Ok(None);
            };
            current = self.resolve_type(current.assembly, base, &current.generic_args, &[])?;
        }
    }

    pub(crate) fn is_critical_finalizer_type(&mut self, ty: &TypeHandle) -> Result<bool> {
        Ok(self.safe_handle_base(ty)?.is_some())
    }

    pub(super) fn native_handle_family(&mut self, ty: &TypeHandle) -> Result<Option<Family>> {
        self.safe_handle_base(ty)?
            .map(|base| self.base_type_name(&base).map(|name| family(&name)))
            .transpose()
            .map(Option::flatten)
    }

    /// The native marshaler owns one reference for every successful acquisition.
    /// Its cleanup list is reserved before acquiring, so publishing that ownership
    /// cannot fail after this transition. CriticalHandle has no reference count.
    pub(super) fn native_handle_acquire(
        &mut self,
        value: &Value,
        declared: &TypeHandle,
        kind: Family,
    ) -> VmResult<(ObjectRef, isize)> {
        if matches!(value, Value::Null) && kind == Family::Safe {
            return Err(managed(
                "System.ArgumentNullException",
                "SafeHandle cannot be null. (Parameter 'pHandle')",
            )
            .into());
        }
        let object = value.as_object()?;
        let actual = self.object_type_data(self.heap.get(object)?);
        if !self.type_assignable(&actual, declared)?
            || self.native_handle_family(&actual)? != Some(kind)
        {
            return Err(invalid("P/Invoke handle does not match its declared type").into());
        }
        let handle = self.safe_value(object, kind, HANDLE)?.as_native_int()?;
        if kind == Family::Safe {
            let state = self.safe_state(object, kind)?;
            if state & CLOSED != 0 {
                return Err(self.safe_disposed_error(object));
            }
            self.safe_store(
                object,
                kind,
                STATE,
                Value::I32(state.wrapping_add(REF_ONE) as i32),
            )?;
        }
        Ok((object, handle))
    }

    pub(super) fn native_handle_value(&mut self, object: ObjectRef, kind: Family) -> Result<isize> {
        self.safe_value(object, kind, HANDLE)?.as_native_int()
    }

    pub(super) fn native_handle_set(
        &mut self,
        object: ObjectRef,
        kind: Family,
        handle: isize,
    ) -> Result<()> {
        self.safe_store(object, kind, HANDLE, Value::NativeInt(handle))
    }

    pub(super) fn native_handle_release(&mut self, object: ObjectRef) -> VmResult<()> {
        self.safe_internal_release(object, false)
    }

    pub(crate) fn intrinsic_safe_finalizer(&self, ty: &TypeHandle) -> Result<bool> {
        Ok(ty.is_builtin()
            && ty.generic_args.is_empty()
            && matches!(
                self.base_type_name(ty)?.as_str(),
                SAFE | CRITICAL
                    | SAFE_ZERO
                    | SAFE_MINUS
                    | BUFFER
                    | CRITICAL_ZERO
                    | CRITICAL_MINUS
                    | FINALIZER
            ))
    }

    fn safe_field(&mut self, kind: Family, token: u32) -> FieldHandle {
        field(&self.builtin_type(kind.name()), token)
    }

    fn safe_value(&mut self, object: ObjectRef, kind: Family, token: u32) -> Result<Value> {
        let key = self.safe_field(kind, token);
        let ObjectData::Instance { fields, .. } = self.heap.get(object)? else {
            return Err(invalid("safe handle requires an instance"));
        };
        Ok(fields.get(&key).cloned().unwrap_or_else(|| {
            if token == HANDLE {
                Value::NativeInt(0)
            } else {
                Value::I32(0)
            }
        }))
    }

    fn safe_store(
        &mut self,
        object: ObjectRef,
        kind: Family,
        token: u32,
        value: Value,
    ) -> Result<()> {
        let key = self.safe_field(kind, token);
        let ObjectData::Instance { fields, .. } = self.heap.get_mut(object)? else {
            return Err(invalid("safe handle requires an instance"));
        };
        if !fields.contains_key(&key) {
            fields
                .try_reserve(1)
                .map_err(|error| Error::ResourceLimit(error.to_string()))?;
        }
        fields.insert(key, value);
        Ok(())
    }

    fn safe_state(&mut self, object: ObjectRef, kind: Family) -> Result<u32> {
        Ok(self.safe_value(object, kind, STATE)?.as_i32()? as u32)
    }

    fn safe_suppress(&mut self, object: ObjectRef) -> VmResult<()> {
        let owner = self.builtin_type("System.GC");
        let method = ExternalMethod {
            owner,
            name: "SuppressFinalize".into(),
            assembly: usize::MAX,
            method_args: vec![],
            method_token: None,
            signature: MethodSig {
                has_this: false,
                explicit_this: false,
                generic_arity: 0,
                calling_convention: 0,
                sentinel: None,
                params: vec![TypeSig::Object],
                return_type: TypeSig::Void,
            },
        };
        self.gc_call(&method, &[Value::Object(object)])?;
        Ok(())
    }

    fn safe_callback(
        &mut self,
        object: ObjectRef,
        kind: Family,
        name: &str,
        arguments: &[Value],
    ) -> VmResult<Option<Value>> {
        let receiver = Value::Object(object);
        let owner = self.builtin_type(kind.name());
        let method = ExternalMethod {
            owner,
            name: name.into(),
            assembly: usize::MAX,
            method_args: vec![],
            method_token: None,
            signature: MethodSig {
                has_this: true,
                explicit_this: false,
                generic_arity: 0,
                calling_convention: 0,
                sentinel: None,
                params: if name == "Dispose" {
                    vec![TypeSig::Bool]
                } else {
                    vec![]
                },
                return_type: if name == "Dispose" {
                    TypeSig::Void
                } else {
                    TypeSig::Bool
                },
            },
        };
        let target = self.virtual_target(CallTarget::External(std::sync::Arc::new(method)), &receiver)?;
        let mut values = vec![receiver];
        values.extend_from_slice(arguments);
        self.invoke_target(target, values)
    }

    fn safe_is_invalid(&mut self, object: ObjectRef, kind: Family) -> VmResult<bool> {
        let result = self
            .safe_callback(object, kind, "get_IsInvalid", &[])?
            .ok_or_else(|| invalid("IsInvalid returned void"))?;
        Ok(result.as_i32()? != 0)
    }

    pub(super) fn safe_last_error(&mut self) -> Result<i32> {
        let key = field(&self.builtin_type(MARSHAL), LAST_ERROR);
        self.thread_statics
            .get(&self.thread_id)
            .and_then(|fields| fields.get(&key))
            .map(Value::as_i32)
            .transpose()
            .map(|value| value.unwrap_or(0))
    }

    pub(super) fn safe_set_last_error(&mut self, value: i32) -> Result<()> {
        let key = field(&self.builtin_type(MARSHAL), LAST_ERROR);
        let thread = self.thread_id;
        if !self.thread_statics.contains_key(&thread) {
            self.thread_statics
                .try_reserve(1)
                .map_err(|e| Error::ResourceLimit(e.to_string()))?;
        }
        let fields = self.thread_statics.entry(thread).or_default();
        if !fields.contains_key(&key) {
            fields
                .try_reserve(1)
                .map_err(|e| Error::ResourceLimit(e.to_string()))?;
        }
        fields.insert(key, Value::I32(value));
        Ok(())
    }

    fn safe_disposed_error(&mut self, object: ObjectRef) -> Trap {
        let result = (|| -> Result<ObjectRef> {
            let actual = self.object_type_data(self.heap.get(object)?);
            let name = self
                .reflection_full_type_name(&actual, 0)?
                .unwrap_or_default();
            let name_object = self.string(&name)?;
            let _name = self.heap.root(name_object)?;
            let newline = crate::runtime::environment::newline(self);
            let message = if name.is_empty() {
                "Cannot access a disposed object.".to_string()
            } else {
                format!("Cannot access a disposed object.{newline}Object name: '{name}'.")
            };
            let message_object = self.string(&message)?;
            let _message = self.heap.root(message_object)?;
            let ty = self.builtin_type(DISPOSED);
            self.heap.allocate(ObjectData::Instance {
                ty: ty.clone(),
                fields: crate::value::FieldMap::from_iter([
                    (field(&ty, OBJECT_NAME), Value::Object(name_object)),
                    (field(&ty, EXCEPTION_MESSAGE), Value::Object(message_object)),
                ]),
            })
        })();
        match result {
            Ok(object) => Trap::Exception(object),
            Err(error) => Trap::Error(error),
        }
    }

    fn safe_initialize(
        &mut self,
        object: ObjectRef,
        kind: Family,
        value: isize,
        owns: bool,
    ) -> VmResult<()> {
        let base = self.builtin_type(kind.name());
        let values = if kind == Family::Safe {
            vec![
                (HANDLE, Value::NativeInt(value)),
                (STATE, Value::I32(REF_ONE as i32)),
                (OWNS, Value::I32(i32::from(owns))),
                (INITIALIZED, Value::I32(0)),
            ]
        } else {
            vec![(HANDLE, Value::NativeInt(value))]
        };
        let ObjectData::Instance { fields, .. } = self.heap.get_mut(object)? else {
            return Err(invalid("safe-handle constructor requires an instance").into());
        };
        fields
            .try_reserve(values.len())
            .map_err(|e| Error::ResourceLimit(e.to_string()))?;
        for (token, value) in values {
            fields.insert(field(&base, token), value);
        }
        if kind == Family::Safe {
            if !owns {
                self.safe_suppress(object)?;
            }
            self.safe_store(object, kind, INITIALIZED, Value::I32(1))?;
        }
        Ok(())
    }

    fn safe_internal_release(&mut self, object: ObjectRef, disposing: bool) -> VmResult<()> {
        let perform_release = loop {
            let old = self.safe_state(object, Family::Safe)?;
            if disposing && old & DISPOSED_BIT != 0 {
                return Ok(());
            }
            if old & REF_MASK == 0 {
                return Err(self.safe_disposed_error(object));
            }
            let release = old & (REF_MASK | CLOSED) == REF_ONE
                && self.safe_value(object, Family::Safe, OWNS)?.as_i32()? != 0
                && !self.safe_is_invalid(object, Family::Safe)?;
            let mut new = old.wrapping_sub(REF_ONE);
            if old & REF_MASK == REF_ONE {
                new |= CLOSED;
            }
            if disposing {
                new |= DISPOSED_BIT;
            }
            // IsInvalid can reenter this object or hand execution to another
            // managed thread. Do not commit a transition based on its old state.
            if self.safe_state(object, Family::Safe)? != old {
                continue;
            }
            self.safe_store(object, Family::Safe, STATE, Value::I32(new as i32))?;
            break release;
        };
        if perform_release {
            let error = self.safe_last_error()?;
            self.safe_callback(object, Family::Safe, "ReleaseHandle", &[])?;
            // The reference has no finally: a throwing callback retains its
            // own cached error instead of restoring the saved one.
            self.safe_set_last_error(error)?;
        }
        Ok(())
    }

    fn critical_cleanup(&mut self, object: ObjectRef) -> VmResult<()> {
        if self.safe_state(object, Family::Critical)? != 0 {
            return Ok(());
        }
        self.safe_store(object, Family::Critical, STATE, Value::I32(1))?;
        if self.safe_is_invalid(object, Family::Critical)? {
            return Ok(());
        }
        let error = self.safe_last_error()?;
        self.safe_callback(object, Family::Critical, "ReleaseHandle", &[])?;
        self.safe_set_last_error(error)?;
        self.safe_suppress(object)
    }

    pub(crate) fn safe_handle_finalize(
        &mut self,
        object: ObjectRef,
        owner: &TypeHandle,
    ) -> VmResult<()> {
        let name = self.base_type_name(owner)?;
        if name == FINALIZER {
            return Ok(());
        }
        let kind = family(&name).ok_or_else(|| invalid("unknown intrinsic finalizer"))?;
        if kind != Family::Safe || self.safe_value(object, kind, INITIALIZED)?.as_i32()? != 0 {
            self.safe_callback(object, kind, "Dispose", &[Value::I32(0)])?;
        }
        Ok(())
    }

    pub(crate) fn safe_handles_virtual_target(
        &mut self,
        target: &CallTarget,
        actual_base: &TypeHandle,
    ) -> Result<Option<CallTarget>> {
        let CallTarget::External(method) = target else {
            return Ok(None);
        };
        if !method.owner.is_builtin()
            || !method.owner.generic_args.is_empty()
            || !actual_base.is_builtin()
            || !actual_base.generic_args.is_empty()
            || !method.signature.has_this
            || method.signature.explicit_this
            || method.signature.generic_arity != 0
            || !method.method_args.is_empty()
            || method.signature.calling_convention != 0
            || method.signature.sentinel.is_some()
        {
            return Ok(None);
        }
        let name = self.base_type_name(actual_base)?;
        let Some(kind) = family(&name) else {
            return Ok(None);
        };
        if method.name == "get_IsInvalid"
            && method.signature.params.is_empty()
            && method.signature.return_type == TypeSig::Bool
            && self.base_type_name(&method.owner)? == kind.name()
            && matches!(
                name.as_str(),
                SAFE_ZERO | SAFE_MINUS | CRITICAL_ZERO | CRITICAL_MINUS | BUFFER
            )
        {
            let mut forwarded = method.clone();
            std::sync::Arc::make_mut(&mut forwarded).owner = actual_base.clone();
            return Ok(Some(CallTarget::External(forwarded)));
        }
        Ok(None)
    }

    pub(crate) fn safe_handles_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> Option<VmResult<Option<Value>>> {
        if let Some(result) = self.native_hresult_call(e, args) {
            return Some(result);
        }
        if let Some(result) = self.native_library_call(e, args) {
            return Some(result);
        }
        if let Some(result) = self.native_callback_call(e, args) {
            return Some(result);
        }
        if !e.owner.is_builtin() {
            return None;
        }
        let name = self.base_type_name(&e.owner).ok()?;
        if name == BUFFER {
            if let Some(result) = self.safe_buffer_call(e, args) {
                return Some(result);
            }
        }
        if name == MARSHAL
            && matches!(
                e.name.as_str(),
                "GetLastPInvokeError" | "SetLastPInvokeError" | "GetLastWin32Error"
            )
        {
            return Some((|| {
                let writing = e.name == "SetLastPInvokeError";
                let parameters = if writing {
                    vec![TypeHandle::builtin(8)]
                } else {
                    vec![]
                };
                let result = TypeHandle::builtin(if writing { 1 } else { 8 });
                if !e.owner.generic_args.is_empty()
                    || !self.async_signature_shape(e, args, false, 0, &parameters, &result)
                {
                    return Err(unsupported(e));
                }
                if writing {
                    self.safe_set_last_error(args[0].as_i32()?)?;
                    Ok(None)
                } else {
                    Ok(Some(Value::I32(self.safe_last_error()?)))
                }
            })());
        }
        if name == DISPOSED && e.name == "get_ObjectName" {
            let object = args.first().and_then(|v| v.as_object().ok())?;
            let key = field(&e.owner, OBJECT_NAME);
            let value = match self.heap.get(object).ok()? {
                ObjectData::Instance { fields, .. } => fields.get(&key)?.clone(),
                _ => return None,
            };
            return Some(
                if e.owner.generic_args.is_empty()
                    && self.async_signature_shape(e, args, true, 0, &[], &TypeHandle::builtin(14))
                {
                    Ok(Some(value))
                } else {
                    Err(unsupported(e))
                },
            );
        }
        let interface = name == "System.IDisposable";
        if family(&name).is_none() && name != FINALIZER && !interface {
            return None;
        }
        if interface && e.name != "Dispose" {
            return None;
        }
        let receiver = match args.first() {
            Some(value) => value,
            None => return Some(Err(unsupported(e))),
        };
        let object = match receiver.as_object() {
            Ok(object) => object,
            Err(error) => return Some(Err(error.into())),
        };
        let actual = match self.heap.get(object) {
            Ok(data) => self.object_type_data(data),
            Err(error) => return Some(Err(error.into())),
        };
        let base = match self.safe_handle_base(&actual) {
            Ok(Some(base)) => base,
            Ok(None) => {
                return if interface {
                    None
                } else {
                    Some(Err(unsupported(e)))
                }
            }
            Err(error) => return Some(Err(error.into())),
        };
        Some((|| {
            let _root = self.heap.root(object)?;
            if !e.owner.generic_args.is_empty() || !self.type_assignable(&actual, &e.owner)? {
                return Err(unsupported(e));
            }
            let void = TypeHandle::builtin(1);
            let boolean = TypeHandle::builtin(2);
            let native = TypeHandle::builtin(24);
            if name == FINALIZER {
                if !matches!(e.name.as_str(), ".ctor" | "Finalize")
                    || !self.async_signature_shape(e, args, true, 0, &[], &void)
                {
                    return Err(unsupported(e));
                }
                return Ok(None);
            }
            let actual_kind = family(&self.base_type_name(&base)?).ok_or_else(|| unsupported(e))?;
            let kind = if interface {
                actual_kind
            } else {
                family(&name).ok_or_else(|| unsupported(e))?
            };
            if kind != actual_kind {
                return Err(unsupported(e));
            }
            let bool_ref = self.compound_type(boolean.clone(), CompoundTypeKind::ByRef)?;
            let valid = match e.name.as_str() {
                ".ctor" if name == SAFE => self.async_signature_shape(
                    e,
                    args,
                    true,
                    0,
                    &[native.clone(), boolean.clone()],
                    &void,
                ),
                ".ctor" if name == CRITICAL => {
                    self.async_signature_shape(e, args, true, 0, &[native.clone()], &void)
                }
                ".ctor" if matches!(name.as_str(), SAFE_ZERO | SAFE_MINUS) => {
                    self.async_signature_shape(e, args, true, 0, &[boolean.clone()], &void)
                }
                ".ctor" if matches!(name.as_str(), CRITICAL_ZERO | CRITICAL_MINUS) => {
                    self.async_signature_shape(e, args, true, 0, &[], &void)
                }
                "Close" | "SetHandleAsInvalid" | "Finalize" => {
                    self.async_signature_shape(e, args, true, 0, &[], &void)
                }
                "Dispose" => {
                    self.async_signature_shape(e, args, true, 0, &[], &void)
                        || !interface
                            && self.async_signature_shape(
                                e,
                                args,
                                true,
                                0,
                                &[boolean.clone()],
                                &void,
                            )
                }
                "SetHandle" => {
                    self.async_signature_shape(e, args, true, 0, &[native.clone()], &void)
                }
                "get_IsClosed" | "get_IsInvalid" => {
                    self.async_signature_shape(e, args, true, 0, &[], &boolean)
                }
                "DangerousGetHandle" if kind == Family::Safe => {
                    self.async_signature_shape(e, args, true, 0, &[], &native)
                }
                "DangerousRelease" if kind == Family::Safe => {
                    self.async_signature_shape(e, args, true, 0, &[], &void)
                }
                "DangerousAddRef" if kind == Family::Safe => {
                    self.async_signature_shape(e, args, true, 0, &[bool_ref], &void)
                }
                _ => false,
            };
            if !valid {
                return Err(unsupported(e));
            }
            match e.name.as_str() {
                ".ctor" => {
                    let value = match name.as_str() {
                        SAFE | CRITICAL => args[1].as_native_int()?,
                        SAFE_MINUS | CRITICAL_MINUS => -1,
                        _ => 0,
                    };
                    let owns = match name.as_str() {
                        SAFE => args[2].as_i32()? != 0,
                        SAFE_ZERO | SAFE_MINUS => args[1].as_i32()? != 0,
                        _ => true,
                    };
                    self.safe_initialize(object, kind, value, owns)?;
                }
                "SetHandle" => self.safe_store(
                    object,
                    kind,
                    HANDLE,
                    Value::NativeInt(args[1].as_native_int()?),
                )?,
                "DangerousGetHandle" => return Ok(Some(self.safe_value(object, kind, HANDLE)?)),
                "get_IsClosed" => {
                    return Ok(Some(Value::I32(i32::from(
                        self.safe_state(object, kind)? & CLOSED != 0,
                    ))))
                }
                "get_IsInvalid" => {
                    if !matches!(
                        name.as_str(),
                        SAFE_ZERO | SAFE_MINUS | CRITICAL_ZERO | CRITICAL_MINUS | BUFFER
                    ) {
                        return Err(unsupported(e));
                    }
                    let value = self.safe_value(object, kind, HANDLE)?.as_native_int()?;
                    return Ok(Some(Value::I32(i32::from(
                        value == -1
                            || value == 0
                                && matches!(name.as_str(), SAFE_ZERO | CRITICAL_ZERO | BUFFER),
                    ))));
                }
                "DangerousAddRef" => {
                    let old = self.safe_state(object, kind)?;
                    if old & CLOSED != 0 {
                        return Err(self.safe_disposed_error(object));
                    }
                    let Value::ByRef(output) = &args[1] else {
                        return Err(invalid("DangerousAddRef requires a Boolean byref").into());
                    };
                    // An invalid byte-view output must not acquire a reference
                    // that the caller never learns it owns. Keep the reference
                    // implementation's closed-handle exception precedence.
                    self.validate_memory_view_output(output, Some(&boolean))?;
                    self.safe_store(
                        object,
                        kind,
                        STATE,
                        Value::I32(old.wrapping_add(REF_ONE) as i32),
                    )?;
                    self.write_byref(output, Value::I32(1))?;
                }
                "DangerousRelease" => self.safe_internal_release(object, false)?,
                "SetHandleAsInvalid" => {
                    let state = self.safe_state(object, kind)?;
                    self.safe_store(object, kind, STATE, Value::I32((state | CLOSED) as i32))?;
                    self.safe_suppress(object)?;
                }
                "Finalize" => self.safe_handle_finalize(object, &base)?,
                "Close" | "Dispose" => {
                    if args.len() == 1 {
                        self.safe_callback(object, kind, "Dispose", &[Value::I32(1)])?;
                        if kind == Family::Safe {
                            self.safe_suppress(object)?;
                        }
                    } else if kind == Family::Safe {
                        self.safe_internal_release(object, true)?;
                    } else {
                        self.critical_cleanup(object)?;
                    }
                }
                _ => return Err(unsupported(e)),
            }
            Ok(None)
        })())
    }
}
