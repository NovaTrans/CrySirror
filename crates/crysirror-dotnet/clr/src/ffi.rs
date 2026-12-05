//! Small C embedding API. This API is **not** Mono's binary ABI.
//! Runtime ids are validated registry entries, never unchecked native object pointers.
use crate::heap::RootedObject;
use crate::platform::Counter64;
use crate::unity::{SerializationLimits, SerializedState};
use crate::{Error, Runtime, SharedRuntime, TypeHandle, Value};
use std::{
    cell::RefCell,
    collections::HashMap,
    ffi::{c_char, CStr},
    sync::{Arc, Mutex, OnceLock},
};
static NEXT: Counter64 = Counter64::new(1);
static NEXT_OBJECT: Counter64 = Counter64::new(1);
static NEXT_STATE: Counter64 = Counter64::new(1);
static RUNTIMES: OnceLock<Mutex<HashMap<u64, Arc<SharedRuntime>>>> = OnceLock::new();
static OBJECTS: OnceLock<Mutex<HashMap<u64, FfiObject>>> = OnceLock::new();
// Snapshots contain owned data and no managed handles. They intentionally
// survive destruction of the source runtime until explicitly released.
static STATES: OnceLock<Mutex<HashMap<u64, Arc<SerializedState>>>> = OnceLock::new();
thread_local! {static LAST_ERROR:RefCell<String>=const{RefCell::new(String::new())};}

/// C ABI revision. Increment whenever an existing signature changes or the
/// Unity package starts requiring newly added entry points.
#[unsafe(no_mangle)]
pub extern "C" fn rclr_abi_version() -> u32 {
    6
}

#[derive(Clone)]
struct FfiObject {
    runtime: u64,
    ty: TypeHandle,
    root: RootedObject,
}

fn registry() -> &'static Mutex<HashMap<u64, Arc<SharedRuntime>>> {
    RUNTIMES.get_or_init(|| Mutex::new(HashMap::default()))
}
fn objects() -> &'static Mutex<HashMap<u64, FfiObject>> {
    OBJECTS.get_or_init(|| Mutex::new(HashMap::default()))
}
fn states() -> &'static Mutex<HashMap<u64, Arc<SerializedState>>> {
    STATES.get_or_init(|| Mutex::new(HashMap::default()))
}

fn field_type(vm: &mut Runtime, object: &FfiObject, name: &str) -> Result<TypeHandle, Error> {
    let field = vm.instance_field_handle(object.root.object(), name)?;
    let definition = vm.assembly(field.assembly)?.field(field.token)?.clone();
    vm.resolve_sig(
        field.assembly,
        &definition.ty,
        &field.owner.generic_args,
        &[],
    )
}

// Describes both scalar ABI fields and the richer snapshot-only shapes.
fn field_kind(vm: &mut Runtime, ty: &TypeHandle) -> Result<u32, Error> {
    let name = vm.base_type_name(ty)?;
    Ok(match name.as_str() {
        "System.SByte" | "System.Byte" | "System.Int16" | "System.UInt16" | "System.Int32"
        | "System.UInt32" | "System.Char" => 1,
        "System.Single" => 2,
        "System.Boolean" => 3,
        "System.String" => 4,
        "System.Int64" | "System.UInt64" => 6,
        "System.Double" => 7,
        "System.Collections.Generic.List`1" if ty.generic_args.len() == 1 => 10,
        _ if vm.is_vector_type(ty) => 9,
        _ if !ty.is_builtin() => {
            let definition = vm.assembly(ty.assembly)?.type_def(ty.token)?.clone();
            let base = definition
                .extends
                .map(|token| vm.resolve_type(ty.assembly, token, &ty.generic_args, &[]))
                .transpose()?;
            if let Some(base) = base {
                if vm.base_type_name(&base)? == "System.Enum" {
                    let value = definition
                        .fields
                        .iter()
                        .find_map(|token| {
                            vm.assembly(ty.assembly)
                                .ok()?
                                .field(*token)
                                .ok()
                                .filter(|field| field.name == "value__")
                                .map(|field| field.ty.clone())
                        })
                        .ok_or_else(|| Error::TypeLoad("enum has no value__ field".into()))?;
                    return Ok(
                        if matches!(
                            value,
                            crate::metadata::TypeSig::I1
                                | crate::metadata::TypeSig::U1
                                | crate::metadata::TypeSig::I2
                                | crate::metadata::TypeSig::U2
                                | crate::metadata::TypeSig::I4
                                | crate::metadata::TypeSig::U4
                        ) {
                            5
                        } else {
                            0
                        },
                    );
                }
            }
            if vm.is_value_type(ty)? {
                8
            } else {
                0
            }
        }
        _ => 0,
    })
}

fn require_field_kind(
    vm: &mut Runtime,
    object: &FfiObject,
    name: &str,
    allowed: &[u32],
) -> Result<(), Error> {
    let ty = field_type(vm, object, name)?;
    let kind = field_kind(vm, &ty)?;
    if !allowed.contains(&kind) {
        return Err(Error::Host(format!(
            "field {name} has incompatible type {}",
            vm.type_name(&ty)?
        )));
    }
    Ok(())
}

fn i32_storage_type(vm: &mut Runtime, ty: &TypeHandle) -> Result<TypeHandle, Error> {
    if field_kind(vm, ty)? != 5 {
        return Ok(ty.clone());
    }
    let definition = vm.assembly(ty.assembly)?.type_def(ty.token)?.clone();
    let underlying = definition
        .fields
        .iter()
        .find_map(|token| {
            vm.assembly(ty.assembly)
                .ok()?
                .field(*token)
                .ok()
                .filter(|field| field.name == "value__")
                .map(|field| field.ty.clone())
        })
        .ok_or_else(|| Error::TypeLoad("enum has no value__ field".into()))?;
    vm.resolve_sig(ty.assembly, &underlying, &ty.generic_args, &[])
}
fn runtime(id: u64) -> Result<Arc<SharedRuntime>, Error> {
    registry()
        .lock()
        .map_err(|_| Error::Host("runtime registry poisoned".into()))?
        .get(&id)
        .cloned()
        .ok_or_else(|| Error::InvalidHandle("invalid runtime id".into()))
}
fn object(runtime_id: u64, object_id: u64) -> Result<FfiObject, Error> {
    let object = objects()
        .lock()
        .map_err(|_| Error::Host("object registry poisoned".into()))?
        .get(&object_id)
        .cloned()
        .ok_or_else(|| Error::InvalidHandle("invalid managed object id".into()))?;
    if object.runtime != runtime_id {
        return Err(Error::InvalidHandle(
            "managed object belongs to another runtime".into(),
        ));
    }
    Ok(object)
}
fn guard(f: impl FnOnce() -> Result<(), Error>) -> i32 {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)) {
        Ok(Ok(())) => {
            LAST_ERROR.with(|e| e.borrow_mut().clear());
            0
        }
        Ok(Err(e)) => {
            LAST_ERROR.with(|s| *s.borrow_mut() = e.to_string());
            -1
        }
        Err(_) => {
            LAST_ERROR.with(|s| *s.borrow_mut() = "runtime panic contained at FFI boundary".into());
            -2
        }
    }
}
unsafe fn text<'a>(p: *const c_char) -> Result<&'a str, Error> {
    if p.is_null() {
        return Err(Error::Host("null string pointer".into()));
    }
    unsafe { CStr::from_ptr(p) }
        .to_str()
        .map_err(|_| Error::Host("FFI string must be UTF-8".into()))
}
/// Create a runtime. Returns 0 on failure. The caller owns the returned registry id.
#[unsafe(no_mangle)]
pub extern "C" fn rclr_create() -> u64 {
    let mut id = 0;
    let result = guard(|| {
        let next = next_runtime_id()?;
        registry()
            .lock()
            .map_err(|_| Error::Host("registry poisoned".into()))?
            .insert(next, Arc::new(Runtime::new().into_shared()));
        id = next;
        Ok(())
    });
    if result == 0 {
        id
    } else {
        0
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn rclr_destroy(id: u64) -> i32 {
    guard(|| {
        let mut registry = registry()
            .lock()
            .map_err(|_| Error::Host("registry poisoned".into()))?;
        registry
            .remove(&id)
            .ok_or_else(|| Error::InvalidHandle("runtime already destroyed or unknown".into()))?;
        objects()
            .lock()
            .map_err(|_| Error::Host("object registry poisoned".into()))?
            .retain(|_, object| object.runtime != id);
        Ok(())
    })
}
/// # Safety
/// `bytes` names `length` readable bytes and `out_assembly` points to writable u32.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclr_load_assembly(
    id: u64,
    bytes: *const u8,
    length: usize,
    out_assembly: *mut u32,
) -> i32 {
    guard(|| {
        if bytes.is_null() || out_assembly.is_null() || length > isize::MAX as usize {
            return Err(Error::Host("invalid FFI buffer".into()));
        }
        let data = unsafe { std::slice::from_raw_parts(bytes, length) };
        let vm = runtime(id)?;
        let index = vm.lock()?.load_assembly(data)?;
        let index = u32::try_from(index)
            .map_err(|_| Error::ResourceLimit("assembly id overflow".into()))?;
        unsafe { *out_assembly = index };
        Ok(())
    })
}
/// Read-only JSON preflight for an assembly and its loaded dependency graph.
/// This does not execute managed code, probe files, or certify compatibility.
/// `out_required` receives the UTF-8 byte size including the trailing NUL.
/// `buffer = NULL, capacity = 0` queries that size. An undersized nonempty
/// buffer returns an error without partially writing the buffer; the required
/// size is still reported so the caller can retry after a concurrent load.
///
/// # Safety
/// `out_required` is writable. When capacity is nonzero, `buffer` is valid for
/// that many writable bytes and does not overlap `out_required`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclr_assembly_report_json(
    id: u64,
    assembly: u32,
    buffer: *mut c_char,
    capacity: usize,
    out_required: *mut usize,
) -> i32 {
    guard(|| {
        if out_required.is_null()
            || (capacity != 0 && buffer.is_null())
            || capacity > isize::MAX as usize
        {
            return Err(Error::Host(
                "invalid compatibility-report output buffer".into(),
            ));
        }
        let vm = runtime(id)?;
        let vm = vm.lock()?;
        let report = vm.compatibility_report(assembly as usize)?.to_json();
        let required = report
            .len()
            .checked_add(1)
            .ok_or_else(|| Error::ResourceLimit("compatibility report is too large".into()))?;
        unsafe {
            *out_required = required;
        }
        if capacity == 0 {
            return Ok(());
        }
        if capacity < required {
            return Err(Error::Host(format!(
                "compatibility-report buffer needs {required} bytes"
            )));
        }
        unsafe {
            std::ptr::copy_nonoverlapping(report.as_ptr(), buffer.cast::<u8>(), report.len());
            *buffer.add(report.len()) = 0;
        }
        Ok(())
    })
}

/// # Safety
/// Names are valid NUL-terminated UTF-8; argument/result buffers are valid for their lengths.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclr_invoke_i32(
    id: u64,
    assembly: u32,
    type_name: *const c_char,
    method_name: *const c_char,
    args: *const i32,
    count: usize,
    out: *mut i32,
) -> i32 {
    guard(|| {
        if out.is_null()
            || (count != 0 && args.is_null())
            || count > isize::MAX as usize / std::mem::size_of::<i32>()
        {
            return Err(Error::Host("invalid FFI argument buffer".into()));
        }
        let name = unsafe { text(type_name) }?;
        let method = unsafe { text(method_name) }?;
        let values = if count == 0 {
            vec![]
        } else {
            unsafe { std::slice::from_raw_parts(args, count) }
                .iter()
                .copied()
                .map(Value::I32)
                .collect()
        };
        let vm = runtime(id)?;
        let mut vm = vm.lock()?;
        let owner = vm.find_type(assembly as usize, name)?;
        let parameters = vec![crate::TypeHandle::builtin(8); count];
        let target = vm.find_method_by_signature(&owner, method, &parameters)?;
        let signature = &vm
            .assembly(assembly as usize)?
            .method(target.token)?
            .signature;
        if signature.has_this
            || signature.generic_arity != 0
            || signature
                .params
                .iter()
                .any(|p| *p != crate::metadata::TypeSig::I4)
            || !(signature.return_type.is_void()
                || signature.return_type == crate::metadata::TypeSig::I4)
        {
            return Err(Error::Host("rclr_invoke_i32 requires a non-generic static method with int32 parameters and int32/void return".into()));
        }
        let result = vm.invoke(target, &values)?;
        let n = match result {
            None => 0,
            Some(Value::I32(n)) => n,
            _ => return Err(Error::Host("method did not return int32".into())),
        };
        unsafe { *out = n };
        Ok(())
    })
}

/// Creates and roots a managed reference-type instance, then invokes its
/// parameterless constructor when one exists. The returned handle remains valid
/// across guest collections until `rclr_release_object` or runtime destruction.
///
/// # Safety
/// `type_name` is NUL-terminated UTF-8 and `out_object` is writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclr_new_object(
    id: u64,
    assembly: u32,
    type_name: *const c_char,
    out_object: *mut u64,
) -> i32 {
    guard(|| {
        if out_object.is_null() {
            return Err(Error::Host("null object output pointer".into()));
        }
        let name = unsafe { text(type_name) }?;
        let vm = runtime(id)?;
        let mut vm = vm.lock()?;
        let ty = vm.find_type(assembly as usize, name)?;
        if vm.is_value_type(&ty)? {
            return Err(Error::Host(
                "rclr_new_object requires a managed reference type".into(),
            ));
        }
        if vm.assembly(ty.assembly)?.type_def(ty.token)?.flags & 0x80 != 0 {
            return Err(Error::Host(
                "rclr_new_object cannot instantiate an abstract type".into(),
            ));
        }
        let instance = vm.new_object(&ty)?;
        let ctor = vm
            .find_method_by_signature(&ty, ".ctor", &[])
            .map_err(|_| {
                Error::MissingMethod(format!(
                    "{} requires a parameterless constructor for rclr_new_object",
                    name
                ))
            })?;
        let signature = vm
            .assembly(ctor.assembly)?
            .method(ctor.token)?
            .signature
            .clone();
        if !signature.has_this {
            return Err(Error::InvalidProgram(
                "instance constructor does not declare this".into(),
            ));
        }
        vm.invoke(ctor, &[Value::Object(instance)])?;
        let root = vm.root(instance)?;
        drop(vm);

        let object_id = next_object_id()?;
        // Serialize publication with runtime destruction. A call admitted
        // before destroy may finish, but cannot publish an orphan object root.
        let registry = registry()
            .lock()
            .map_err(|_| Error::Host("runtime registry poisoned".into()))?;
        if !registry.contains_key(&id) {
            return Err(Error::InvalidHandle(
                "runtime was destroyed during object construction".into(),
            ));
        }
        objects()
            .lock()
            .map_err(|_| Error::Host("object registry poisoned".into()))?
            .insert(
                object_id,
                FfiObject {
                    runtime: id,
                    ty,
                    root,
                },
            );
        unsafe { *out_object = object_id };
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn rclr_release_object(id: u64, object_id: u64) -> i32 {
    guard(|| {
        // Validate the runtime first so releasing an object after runtime
        // destruction is reported rather than silently succeeding.
        runtime(id)?;
        let mut objects = objects()
            .lock()
            .map_err(|_| Error::Host("object registry poisoned".into()))?;
        let object = objects.get(&object_id).ok_or_else(|| {
            Error::InvalidHandle("managed object already released or unknown".into())
        })?;
        if object.runtime != id {
            return Err(Error::InvalidHandle(
                "managed object belongs to another runtime".into(),
            ));
        }
        objects.remove(&object_id);
        Ok(())
    })
}

/// Invokes an instance method with Int32 parameters and Int32/void result.
/// The object handle supplies the actual receiver type and keeps it rooted.
///
/// # Safety
/// `method_name` is NUL-terminated UTF-8; buffers follow the same rules as
/// `rclr_invoke_i32`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclr_invoke_object_i32(
    id: u64,
    object_id: u64,
    method_name: *const c_char,
    args: *const i32,
    count: usize,
    out: *mut i32,
) -> i32 {
    guard(|| {
        if out.is_null()
            || (count != 0 && args.is_null())
            || count > isize::MAX as usize / std::mem::size_of::<i32>()
        {
            return Err(Error::Host("invalid FFI argument buffer".into()));
        }
        let method_name = unsafe { text(method_name) }?;
        let object = object(id, object_id)?;
        let vm = runtime(id)?;
        let mut vm = vm.lock()?;
        let parameters = vec![TypeHandle::builtin(8); count];
        let method = vm.find_method_by_signature(&object.ty, method_name, &parameters)?;
        let signature = vm
            .assembly(method.assembly)?
            .method(method.token)?
            .signature
            .clone();
        if !signature.has_this
            || signature.generic_arity != 0
            || !(signature.return_type.is_void()
                || signature.return_type == crate::metadata::TypeSig::I4)
        {
            return Err(Error::Host(
                "rclr_invoke_object_i32 requires a non-generic instance method with int32 parameters and int32/void return".into(),
            ));
        }
        let mut values = Vec::with_capacity(count + 1);
        values.push(Value::Object(object.root.object()));
        if count != 0 {
            values.extend(
                unsafe { std::slice::from_raw_parts(args, count) }
                    .iter()
                    .copied()
                    .map(Value::I32),
            );
        }
        let result = vm.invoke(method, &values)?;
        let value = match result {
            None => 0,
            Some(Value::I32(value)) => value,
            _ => return Err(Error::Host("method did not return int32".into())),
        };
        unsafe { *out = value };
        Ok(())
    })
}

/// Reports whether the object's concrete type declares a non-generic instance
/// method with the requested number of Int32 parameters and Int32/void return.
/// # Safety
/// `method_name` is NUL-terminated UTF-8 and `out` is writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclr_object_has_method_i32(
    id: u64,
    object_id: u64,
    method_name: *const c_char,
    parameter_count: usize,
    out: *mut i32,
) -> i32 {
    guard(|| {
        if out.is_null() {
            return Err(Error::Host("null method-presence output pointer".into()));
        }
        let method_name = unsafe { text(method_name) }?;
        let object = object(id, object_id)?;
        let vm = runtime(id)?;
        let mut vm = vm.lock()?;
        let parameters = vec![TypeHandle::builtin(8); parameter_count];
        let present = match vm.find_method_by_signature(&object.ty, method_name, &parameters) {
            Ok(method) => {
                let signature = vm
                    .assembly(method.assembly)?
                    .method(method.token)?
                    .signature
                    .clone();
                signature.has_this
                    && signature.generic_arity == 0
                    && (signature.return_type.is_void()
                        || signature.return_type == crate::metadata::TypeSig::I4)
            }
            Err(Error::MissingMethod(_)) => false,
            Err(error) => return Err(error),
        };
        unsafe { *out = i32::from(present) };
        Ok(())
    })
}

/// Reads an Int32 instance field by name.
/// # Safety
/// `field_name` is NUL-terminated UTF-8 and `out` is writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclr_get_field_i32(
    id: u64,
    object_id: u64,
    field_name: *const c_char,
    out: *mut i32,
) -> i32 {
    guard(|| {
        if out.is_null() {
            return Err(Error::Host("null field output pointer".into()));
        }
        let field_name = unsafe { text(field_name) }?;
        let object = object(id, object_id)?;
        let vm = runtime(id)?;
        let mut vm = vm.lock()?;
        require_field_kind(&mut vm, &object, field_name, &[1, 3, 5])?;
        let value = vm.get_field(object.root.object(), field_name)?.as_i32()?;
        unsafe { *out = value };
        Ok(())
    })
}

/// Writes an Int32 instance field by name.
/// # Safety
/// `field_name` is NUL-terminated UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclr_set_field_i32(
    id: u64,
    object_id: u64,
    field_name: *const c_char,
    value: i32,
) -> i32 {
    guard(|| {
        let field_name = unsafe { text(field_name) }?;
        let object = object(id, object_id)?;
        let vm = runtime(id)?;
        let mut vm = vm.lock()?;
        require_field_kind(&mut vm, &object, field_name, &[1, 3, 5])?;
        let ty = field_type(&mut vm, &object, field_name)?;
        let ty = i32_storage_type(&mut vm, &ty)?;
        let value = match vm.base_type_name(&ty)?.as_str() {
            "System.Boolean" => i32::from(value != 0),
            "System.SByte" => value as i8 as i32,
            "System.Byte" => value as u8 as i32,
            "System.Int16" => value as i16 as i32,
            "System.UInt16" | "System.Char" => value as u16 as i32,
            _ => value,
        };
        vm.set_field(object.root.object(), field_name, Value::I32(value))?;
        Ok(())
    })
}

/// Reads a Single (`System.Single`) instance field by name.
/// # Safety
/// `field_name` is NUL-terminated UTF-8 and `out` is writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclr_get_field_f32(
    id: u64,
    object_id: u64,
    field_name: *const c_char,
    out: *mut f32,
) -> i32 {
    guard(|| {
        if out.is_null() {
            return Err(Error::Host("null field output pointer".into()));
        }
        let field_name = unsafe { text(field_name) }?;
        let object = object(id, object_id)?;
        let vm = runtime(id)?;
        let mut vm = vm.lock()?;
        require_field_kind(&mut vm, &object, field_name, &[2])?;
        let value = vm.get_field(object.root.object(), field_name)?.as_f32()?;
        unsafe { *out = value };
        Ok(())
    })
}

/// Writes a Single (`System.Single`) instance field by name.
/// # Safety
/// `field_name` is NUL-terminated UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclr_set_field_f32(
    id: u64,
    object_id: u64,
    field_name: *const c_char,
    value: f32,
) -> i32 {
    guard(|| {
        let field_name = unsafe { text(field_name) }?;
        let object = object(id, object_id)?;
        let vm = runtime(id)?;
        let mut vm = vm.lock()?;
        require_field_kind(&mut vm, &object, field_name, &[2])?;
        vm.set_field(object.root.object(), field_name, Value::F32(value))?;
        Ok(())
    })
}

macro_rules! scalar_field_api {
    ($get:ident, $set:ident, $native:ty, $kind:expr, $read:expr, $write:expr) => {
        /// Reads a scalar field with a checked declared type.
        /// # Safety
        /// `field_name` is NUL-terminated UTF-8 and `out` is writable.
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn $get(
            id: u64,
            object_id: u64,
            field_name: *const c_char,
            out: *mut $native,
        ) -> i32 {
            guard(|| {
                if out.is_null() {
                    return Err(Error::Host("null field output pointer".into()));
                }
                let name = unsafe { text(field_name) }?;
                let object = object(id, object_id)?;
                let vm = runtime(id)?;
                let mut vm = vm.lock()?;
                require_field_kind(&mut vm, &object, name, &[$kind])?;
                let value = vm.get_field(object.root.object(), name)?;
                let value = ($read)(&value)?;
                unsafe {
                    *out = value;
                }
                Ok(())
            })
        }
        /// Writes a scalar field with a checked declared type.
        /// # Safety
        /// `field_name` is NUL-terminated UTF-8.
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn $set(
            id: u64,
            object_id: u64,
            field_name: *const c_char,
            value: $native,
        ) -> i32 {
            guard(|| {
                let name = unsafe { text(field_name) }?;
                let object = object(id, object_id)?;
                let vm = runtime(id)?;
                let mut vm = vm.lock()?;
                require_field_kind(&mut vm, &object, name, &[$kind])?;
                vm.set_field(object.root.object(), name, ($write)(value))
            })
        }
    };
}

scalar_field_api!(
    rclr_get_field_bool,
    rclr_set_field_bool,
    i32,
    3,
    |value: &Value| -> Result<i32, Error> { Ok(i32::from(value.as_i32()? != 0)) },
    |value: i32| Value::I32(i32::from(value != 0))
);
scalar_field_api!(
    rclr_get_field_i64,
    rclr_set_field_i64,
    i64,
    6,
    Value::as_i64,
    Value::I64
);
scalar_field_api!(
    rclr_get_field_f64,
    rclr_set_field_f64,
    f64,
    7,
    Value::as_f64,
    Value::F64
);

/// Reads all UTF-16 code units, preserving embedded NUL and unpaired surrogates.
/// `out_length` excludes any terminator (none is written); `out_is_null`
/// distinguishes null from empty. Buffer/capacity zero performs a size query.
/// An undersized nonzero buffer fails without copying or changing outputs.
/// # Safety
/// `field_name` is NUL-terminated UTF-8; all outputs and buffers are writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclr_get_field_string_utf16(
    id: u64,
    object_id: u64,
    field_name: *const c_char,
    buffer: *mut u16,
    capacity: usize,
    out_length: *mut usize,
    out_is_null: *mut i32,
) -> i32 {
    guard(|| {
        if out_length.is_null()
            || out_is_null.is_null()
            || (capacity != 0 && buffer.is_null())
            || capacity > isize::MAX as usize / std::mem::size_of::<u16>()
        {
            return Err(Error::Host("invalid UTF-16 output buffer".into()));
        }
        let name = unsafe { text(field_name) }?;
        let object = object(id, object_id)?;
        let vm = runtime(id)?;
        let mut vm = vm.lock()?;
        require_field_kind(&mut vm, &object, name, &[4])?;
        let value = vm.get_field(object.root.object(), name)?;
        let is_null = matches!(value, Value::Null);
        let units = if is_null {
            vec![]
        } else {
            vm.string_value(&value)?
        };
        if capacity != 0 && capacity < units.len() {
            return Err(Error::Host("UTF-16 output buffer is too small".into()));
        }
        unsafe {
            if capacity != 0 && !units.is_empty() {
                std::ptr::copy_nonoverlapping(units.as_ptr(), buffer, units.len());
            }
            *out_length = units.len();
            *out_is_null = i32::from(is_null);
        }
        Ok(())
    })
}

/// Writes exact UTF-16 units. `is_null` is either 0 or 1. For null it must have
/// length zero; an empty non-null string also accepts a null buffer.
/// # Safety
/// Names are NUL-terminated UTF-8, and `buffer` names `length` readable u16 units.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclr_set_field_string_utf16(
    id: u64,
    object_id: u64,
    field_name: *const c_char,
    buffer: *const u16,
    length: usize,
    is_null: i32,
) -> i32 {
    guard(|| {
        if !matches!(is_null, 0 | 1)
            || (is_null == 1 && length != 0)
            || (length != 0 && buffer.is_null())
            || length > isize::MAX as usize / std::mem::size_of::<u16>()
        {
            return Err(Error::Host("invalid UTF-16 input buffer".into()));
        }
        let name = unsafe { text(field_name) }?;
        let object = object(id, object_id)?;
        let vm = runtime(id)?;
        let mut vm = vm.lock()?;
        require_field_kind(&mut vm, &object, name, &[4])?;
        let value = if is_null == 1 {
            Value::Null
        } else {
            let units = if length == 0 {
                vec![]
            } else {
                unsafe { std::slice::from_raw_parts(buffer, length) }.to_vec()
            };
            Value::Object(vm.string_utf16(units)?)
        };
        vm.set_field(object.root.object(), name, value)
    })
}

/// Captures selected fields into an owned snapshot independent of the runtime.
/// The snapshot must be released, even after destroying the source runtime.
/// # Safety
/// `out_state` points to writable u64 storage.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclr_capture_state(id: u64, object_id: u64, out_state: *mut u64) -> i32 {
    guard(|| {
        if out_state.is_null() {
            return Err(Error::Host("null state output pointer".into()));
        }
        let object = object(id, object_id)?;
        let vm = runtime(id)?;
        let mut vm = vm.lock()?;
        let state = crate::unity::capture_state(
            &mut vm,
            object.root.object(),
            SerializationLimits::default(),
        )?;
        let handle = next_id(&NEXT_STATE, "state")?;
        states()
            .lock()
            .map_err(|_| Error::Host("state registry poisoned".into()))?
            .insert(handle, Arc::new(state));
        unsafe {
            *out_state = handle;
        }
        Ok(())
    })
}

/// Restores a matching type/schema. All fields are validated before replacing
/// the receiver's selected fields, including for snapshots from another runtime.
#[unsafe(no_mangle)]
pub extern "C" fn rclr_restore_state(id: u64, object_id: u64, state_id: u64) -> i32 {
    guard(|| {
        let state = states()
            .lock()
            .map_err(|_| Error::Host("state registry poisoned".into()))?
            .get(&state_id)
            .cloned()
            .ok_or_else(|| Error::InvalidHandle("invalid state id".into()))?;
        let object = object(id, object_id)?;
        let vm = runtime(id)?;
        let mut vm = vm.lock()?;
        crate::unity::restore_state(
            &mut vm,
            object.root.object(),
            &state,
            SerializationLimits::default(),
        )
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn rclr_release_state(state_id: u64) -> i32 {
    guard(|| {
        states()
            .lock()
            .map_err(|_| Error::Host("state registry poisoned".into()))?
            .remove(&state_id)
            .ok_or_else(|| Error::InvalidHandle("state already released or unknown".into()))?;
        Ok(())
    })
}

/// Returns the number of fields selected by the Unity serialization field
/// policy for a managed type. Selection and field-type support are separate:
/// callers should inspect each field's kind with `rclr_serialized_field_info`.
/// # Safety
/// `type_name` is NUL-terminated UTF-8 and `out_count` is writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclr_serialized_field_count(
    id: u64,
    assembly: u32,
    type_name: *const c_char,
    out_count: *mut usize,
) -> i32 {
    guard(|| {
        if out_count.is_null() {
            return Err(Error::Host(
                "null serialized-field count output pointer".into(),
            ));
        }
        let type_name = unsafe { text(type_name) }?;
        let vm = runtime(id)?;
        let mut vm = vm.lock()?;
        let ty = vm.find_type(assembly as usize, type_name)?;
        let count = crate::unity::serialized_field_handles(&mut vm, &ty)?.len();
        unsafe { *out_count = count };
        Ok(())
    })
}

/// Describes one field selected by the Unity serialization field policy.
/// `out_kind` follows `rclr_serialized_field_kind` in the C header. Structured
/// fields can be transferred with snapshot handles. `out_required` receives the UTF-8
/// field-name buffer size including its trailing NUL. A null `name_buffer` is
/// valid only when `name_capacity` is zero, enabling the usual two-pass query.
/// # Safety
/// String/buffer pointers follow the contracts described above and output
/// pointers are writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclr_serialized_field_info(
    id: u64,
    assembly: u32,
    type_name: *const c_char,
    index: usize,
    out_kind: *mut u32,
    name_buffer: *mut c_char,
    name_capacity: usize,
    out_required: *mut usize,
) -> i32 {
    guard(|| {
        if out_kind.is_null() || out_required.is_null() {
            return Err(Error::Host(
                "null serialized-field metadata output pointer".into(),
            ));
        }
        if name_capacity != 0 && name_buffer.is_null() {
            return Err(Error::Host("null serialized-field name buffer".into()));
        }
        let type_name = unsafe { text(type_name) }?;
        let vm = runtime(id)?;
        let mut vm = vm.lock()?;
        let receiver_ty = vm.find_type(assembly as usize, type_name)?;
        let fields = crate::unity::serialized_field_handles(&mut vm, &receiver_ty)?;
        let handle = fields
            .get(index)
            .ok_or_else(|| Error::InvalidHandle("serialized-field index is out of range".into()))?;
        let field = vm.assembly(handle.assembly)?.field(handle.token)?.clone();
        let ty = vm.resolve_sig(handle.assembly, &field.ty, &handle.owner.generic_args, &[])?;
        let kind = field_kind(&mut vm, &ty)?;
        let duplicated = fields
            .iter()
            .filter(|handle| {
                vm.assembly(handle.assembly)
                    .and_then(|a| a.field(handle.token))
                    .is_ok_and(|candidate| candidate.name == field.name)
            })
            .count()
            > 1;
        // An excluded derived field can still hide a selected base field.
        // Metadata must name the exact field the caller will read or write.
        let shadowed = vm.type_instance_field_handle(&receiver_ty, &field.name)? != *handle;
        let selector = if duplicated || shadowed {
            format!("{}::{}", vm.type_name(&handle.owner)?, field.name)
        } else {
            field.name
        };
        let name = selector.as_bytes();
        let required = name
            .len()
            .checked_add(1)
            .ok_or_else(|| Error::ResourceLimit("serialized-field name is too large".into()))?;
        unsafe {
            *out_kind = kind;
            *out_required = required;
            if name_capacity != 0 {
                let copied = name.len().min(name_capacity - 1);
                std::ptr::copy_nonoverlapping(name.as_ptr(), name_buffer.cast::<u8>(), copied);
                *name_buffer.add(copied) = 0;
            }
        }
        Ok(())
    })
}
#[unsafe(no_mangle)]
pub extern "C" fn rclr_collect(id: u64) -> i32 {
    guard(|| {
        runtime(id)?.lock()?.collect_garbage()?;
        Ok(())
    })
}
/// Poll ready cooperative task callbacks without waiting for future timers.
/// OS thread-pool work progresses independently between scoped FFI calls.
/// # Safety
/// `processed` must name one writable `size_t`; it is changed only on success.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclr_poll_tasks(
    id: u64,
    max_callbacks: usize,
    processed: *mut usize,
) -> i32 {
    guard(|| {
        if processed.is_null() {
            return Err(Error::Host("null processed count".into()));
        }
        let count = runtime(id)?.lock()?.poll_tasks(max_callbacks)?;
        unsafe {
            *processed = count;
        }
        Ok(())
    })
}
/// Drain queued finalizers on the invoking thread, reporting failures to the host.
/// # Safety
/// `processed` must name one writable `size_t`; it is changed only on success.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclr_run_finalizers(id: u64, processed: *mut usize) -> i32 {
    guard(|| {
        if processed.is_null() {
            return Err(Error::Host("null processed count".into()));
        }
        let count = runtime(id)?.lock()?.run_pending_finalizers()?;
        unsafe {
            *processed = count;
        }
        Ok(())
    })
}
/// Returns required buffer capacity including trailing NUL; copies a truncated NUL-terminated message.
/// # Safety
/// When capacity > 0, buffer names capacity writable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rclr_last_error(buffer: *mut c_char, capacity: usize) -> usize {
    LAST_ERROR.with(|e| {
        let e = e.borrow();
        let bytes = e.as_bytes();
        if capacity > 0 && !buffer.is_null() {
            let n = bytes.len().min(capacity - 1);
            unsafe {
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), buffer.cast::<u8>(), n);
                *buffer.add(n) = 0;
            }
        }
        bytes.len() + 1
    })
}

fn next_runtime_id() -> crate::Result<u64> {
    next_id(&NEXT, "runtime")
}

fn next_object_id() -> crate::Result<u64> {
    next_id(&NEXT_OBJECT, "managed object")
}

fn next_id(counter: &Counter64, name: &str) -> crate::Result<u64> {
    counter
        .next()
        .ok_or_else(|| Error::ResourceLimit(format!("{name} ids exhausted")))
}

#[cfg(test)]
mod thread_lifecycle_tests {
    use super::*;
    use crate::runtime::MethodKey;
    use std::ffi::CString;
    use std::sync::mpsc;
    use std::time::Duration;

    const TYPE: &str = "ThreadHostFixtures.Cases";
    fn loaded() -> (u64, u32) {
        let id = rclr_create();
        assert_ne!(id, 0);
        let bytes = include_bytes!("../tests/fixtures/ThreadHostFixture.dll");
        let mut assembly = u32::MAX;
        assert_eq!(
            unsafe { rclr_load_assembly(id, bytes.as_ptr(), bytes.len(), &mut assembly) },
            0
        );
        (id, assembly)
    }

    #[test]
    fn ffi_releases_execution_between_calls_for_os_threads_and_pool_jobs() {
        for method in ["StartDetachedProbe", "StartPoolDetachedProbe"] {
            let (id, assembly) = loaded();
            let (sent, received) = mpsc::channel();
            runtime(id).unwrap().lock().unwrap().bind(
                MethodKey::new(TYPE, "Record", &["System.Int32"], true),
                move |_, _| {
                    sent.send(std::thread::current().id()).unwrap();
                    Ok(Some(Value::I32(1)))
                },
            );
            let ty = CString::new(TYPE).unwrap();
            let name = CString::new(method).unwrap();
            let mut result = 0;
            assert_eq!(
                unsafe {
                    rclr_invoke_i32(
                        id,
                        assembly,
                        ty.as_ptr(),
                        name.as_ptr(),
                        std::ptr::null(),
                        0,
                        &mut result,
                    )
                },
                0
            );
            assert_eq!(result, 1);
            // No FFI call or task pump occurs before the independent worker's signal.
            assert_ne!(
                received.recv_timeout(Duration::from_secs(3)).unwrap(),
                std::thread::current().id()
            );
            assert_eq!(rclr_destroy(id), 0);
        }
    }

    #[test]
    fn destroy_during_constructor_prevents_orphan_object_handle_publication() {
        let (id, assembly) = loaded();
        let (entered, started) = mpsc::channel();
        let (release, wait) = mpsc::channel();
        let wait = Mutex::new(wait);
        runtime(id).unwrap().lock().unwrap().bind(
            MethodKey::new(TYPE, "Record", &["System.Int32"], true),
            move |_, _| {
                entered.send(()).unwrap();
                wait.lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(3))
                    .unwrap();
                Ok(Some(Value::I32(71)))
            },
        );
        let (sent, completed) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            let name = CString::new("ThreadHostFixtures.BlockingConstructor").unwrap();
            let mut object_id = u64::MAX;
            let status = unsafe { rclr_new_object(id, assembly, name.as_ptr(), &mut object_id) };
            let message = LAST_ERROR.with(|value| value.borrow().clone());
            sent.send((status, object_id, message)).unwrap();
        });
        started.recv_timeout(Duration::from_secs(3)).unwrap();
        assert_eq!(rclr_destroy(id), 0);
        release.send(()).unwrap();
        let (status, object_id, message) = completed.recv_timeout(Duration::from_secs(3)).unwrap();
        worker.join().unwrap();
        assert_eq!(status, -1);
        assert_eq!(object_id, u64::MAX);
        assert!(message.contains("runtime was destroyed"), "{message}");
        assert!(!objects()
            .lock()
            .unwrap()
            .values()
            .any(|object| object.runtime == id));
    }
}
