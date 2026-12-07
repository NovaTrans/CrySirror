//! A module-level intrinsic family keeps its constants separate from the
//! Runtime impl home code-generation unit. This avoids the PPC32 ELF small-GOT
//! overflow in unoptimized builds; the checked linker enforces the object limit.
use super::*;

/// Class-library families that read or change host state outside the
/// guest domain: they never fall back to the standalone implementation.
fn game_os_family(vm: &mut Runtime, e: &ExternalMethod, key: &MethodKey) -> bool {
    let t = key.type_name.as_str();
    let n = e.name.as_str();
    if t.starts_with("System.Net.") || t.starts_with("Microsoft.Win32.") || t.starts_with("System.Diagnostics.Process")
        || t.starts_with("System.IO.IsolatedStorage") || t.starts_with("System.IO.Pipes") || t.starts_with("System.IO.Ports")
        || t.starts_with("System.Net") || t == "System.Diagnostics.EventLog"
    {
        return true;
    }
    // A host file system scopes path-based IO for the game.
    let hosted = vm.has_host_file_system();
    if matches!(t, "System.IO.File" | "System.IO.FileInfo" | "System.IO.Directory" | "System.IO.DirectoryInfo"
        | "System.IO.FileStream" | "System.IO.FileSystemInfo")
    {
        return !hosted;
    }
    if matches!(t, "System.IO.DriveInfo" | "System.IO.FileSystemWatcher" | "System.IO.MemoryMappedFiles.MemoryMappedFile") {
        return true;
    }
    if !hosted && matches!(t, "System.IO.StreamReader" | "System.IO.StreamWriter") && n == ".ctor"
        && key.parameter_types.first().is_some_and(|p| p == "System.String")
    {
        return true;
    }
    if t == "System.IO.Path" && matches!(n, "GetTempPath" | "GetTempFileName" | "GetFullPath") {
        return true;
    }
    if t == "System.Environment" && !vm.has_host_file_system() && !matches!(n, "get_NewLine" | "get_TickCount" | "get_TickCount64"
        | "get_CurrentManagedThreadId" | "get_ProcessorCount" | "get_StackTrace" | "get_Is64BitProcess"
        | "get_Is64BitOperatingSystem" | "get_HasShutdownStarted")
    {
        return true;
    }
    if t == "System.Console" && n.starts_with("Read") {
        return true;
    }
    if matches!(t, "System.Reflection.Assembly" | "System.Reflection.RuntimeAssembly")
        && matches!(n, "LoadFrom" | "LoadFile" | "UnsafeLoadFrom" | "ReflectionOnlyLoadFrom")
    {
        return true;
    }
    if t == "System.Runtime.InteropServices.NativeLibrary" {
        return true;
    }
    false
}

pub(super) fn call(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
) -> VmResult<Option<Value>> {
    let expected = e.signature.params.len() + usize::from(e.signature.has_this);
    if args.len() != expected {
        return Err(invalid(format!(
            "{} requires {expected} arguments, got {}",
            e.name,
            args.len()
        ))
        .into());
    }
    let key = vm.external_key(e)?;
    if e.owner.is_builtin() && key.type_name == "System.Environment" && matches!(e.name.as_str(), "get_TickCount" | "get_TickCount64") {
        static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
        let ms = START.get_or_init(std::time::Instant::now).elapsed().as_millis() as i64 + 1_000_000;
        return Ok(Some(if e.name == "get_TickCount" { Value::I32(ms as i32) } else { Value::I64(ms) }));
    }
    // Type lookup on the intrinsic core library finds only intrinsic types
    // the domain has already materialized; others are absent (null).
    if e.owner.is_builtin() && e.signature.has_this && e.name == "GetType" && !key.parameter_types.is_empty()
        && matches!(key.type_name.as_str(), "System.Reflection.Assembly" | "System.Reflection.RuntimeAssembly")
        && core_identity::profile_only_assembly(vm, &args[0])
    {
        let name = String::from_utf16_lossy(&vm.string_value(&args[1])?);
        if let Some(&token) = vm.builtins.get(&name) {
            let object = vm.type_object(&TypeHandle::builtin(token))?;
            return Ok(Some(Value::Object(object)));
        }
        if args.get(2).is_some_and(|v| matches!(v, Value::I32(1))) {
            return Err(managed("System.TypeLoadException", &format!("Could not load type '{name}'")).into());
        }
        return Ok(Some(Value::Null));
    }
    if e.owner.is_builtin() && key.type_name == "System.RuntimeTypeHandle" && e.signature.has_this
        && matches!(e.name.as_str(), "Equals" | "GetHashCode")
    {
        let this = vm.deref(&args[0])?;
        let a = vm.runtime_type_handle_value(&this)?;
        if e.name == "GetHashCode" {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            a.hash(&mut h);
            return Ok(Some(Value::I32(h.finish() as i32)));
        }
        let other = vm.deref(&args[1])?;
        let other = match &other {
            Value::Object(o) => match vm.heap.get(*o)? {
                ObjectData::Boxed { value, .. } => value.clone(),
                _ => other.clone(),
            },
            v => v.clone(),
        };
        let b = vm.runtime_type_handle_value(&other).ok().flatten();
        return Ok(Some(Value::I32(i32::from(a.is_some() && a == b))));
    }
    if e.owner.is_builtin() && !e.signature.has_this && key.type_name == "System.Convert" && e.name == "ChangeType"
        && key.parameter_types.get(1).is_some_and(|p| p == "System.Type")
    {
        return change_type(vm, &args[0], &args[1]).map(Some);
    }
    // An instance with default fields; no constructor runs.
    if e.owner.is_builtin() && !e.signature.has_this && e.name.starts_with("GetUninitializedObject")
        && matches!(key.type_name.as_str(), "System.Runtime.Serialization.FormatterServices" | "System.Runtime.CompilerServices.RuntimeHelpers")
        && key.parameter_types == ["System.Type"]
    {
        if matches!(args[0], Value::Null) {
            return Err(managed("System.ArgumentNullException", "Value cannot be null.\nParameter name: type").into());
        }
        let ty = vm.reflected_type(&args[0])?;
        let name = vm.type_name(&ty)?;
        if vm.array_types.contains_key(&ty) || name == "System.String" || vm.reflection_contains_generic_parameters(&ty)? {
            return Err(managed("System.ArgumentException", &format!("Cannot create an uninitialized instance of {name}.")).into());
        }
        if vm.is_value_type(&ty)? {
            let value = vm.default_value(&ty)?;
            return Ok(Some(vm.box_for_type(value, &ty)?));
        }
        return Ok(Some(Value::Object(vm.new_object(&ty)?)));
    }
    if e.owner.is_builtin() && key.type_name == "System.Convert"
        && let Some(result) = convert_object(vm, e, args, &key)
    {
        return result;
    }
    if e.owner.is_builtin()
        && let Some(result) = super::super::environment::call(vm, e, args)
    {
        return result.map_err(Into::into);
    }
    // Volatile accesses are ordinary loads/stores on one interpreter thread.
    if e.owner.is_builtin()
        && ((key.type_name == "System.Threading.Thread" && matches!(e.name.as_str(), "VolatileRead" | "VolatileWrite"))
            || (key.type_name == "System.Threading.Volatile" && matches!(e.name.as_str(), "Read" | "Write")))
        && !e.signature.has_this
        && let Some(Value::ByRef(r)) = args.first()
    {
        let r = r.clone();
        return if e.name.ends_with("Read") {
            vm.read_byref(&r).map(Some).map_err(Into::into)
        } else {
            vm.write_byref(&r, args[1].clone()).map(|_| None).map_err(Into::into)
        };
    }
    if let Some(result) = super::super::binary_io::call(vm, e, args) {
        return result;
    }
    if key.type_name == "System.Array"
        && let Some(result) = vm.arr_mono_call(e, args, &key)
    {
        return result;
    }
    if let Some(result) = super::super::buffer::call(vm, e, args) {
        return result;
    }
    // .NET Framework runtime types are their own TypeInfo.
    if e.owner.is_builtin() && !e.signature.has_this && key.type_name == "System.Reflection.IntrospectionExtensions" && e.name == "GetTypeInfo" {
        return Ok(Some(args[0].clone()));
    }
    if e.owner.is_builtin() && key.type_name == "System.Reflection.TypeInfo" {
        if e.name == "AsType" {
            return Ok(Some(args[0].clone()));
        }
        let mut as_type = e.clone();
        as_type.owner = vm.builtin_type("System.Type");
        return call(vm, &as_type, args);
    }
    if let Some(callback) = vm.host_binding(&key) {
        return vm.call_host_binding(&callback, args).map_err(Trap::from);
    }
    // Resolve the managed declaration's ImplMap once. Explicit host bindings
    // above retain priority, then the domain's portable DLL exports.
    if let Some(map) = vm.pinvoke_map(e)? {
        if let Some(value) = vm.call_component(e, &map, args)? {
            return Ok(Some(value));
        }
        if let Some(callback) = vm.host_export(&map.module_name, &map.import_name) {
            return vm.call_host_binding(&callback, args).map_err(Trap::from);
        }
        if vm.game_host {
            return Err(Error::Unsupported(format!(
                "game host denies CLR method {}::{} (unbound import {}!{})",
                key.type_name, e.name, map.module_name, map.import_name
            )).into());
        }
        return vm.call_pinvoke(e, &map, args);
    }
    if e.owner.is_builtin() && key.type_name == "System.Runtime.InteropServices.Marshal" && matches!(key.name.as_str(), "SizeOf" | "OffsetOf") {
        vm.validate_intrinsic_modifiers(e)?;
        return marshal_layout::call(vm, e, &key, args);
    }
    if e.owner.is_builtin() && guid::utf8::handles(&key) {
        vm.validate_intrinsic_modifiers(e)?;
        return guid::utf8::invoke(vm, e, args);
    }
    if e.owner.is_builtin() && utf8_integers::handles(&key) {
        vm.validate_intrinsic_modifiers(e)?;
        return utf8_integers::call(vm, e, &key, args);
    }
    if e.owner.is_builtin() && key.type_name == standard_format::NAME {
        vm.validate_intrinsic_modifiers(e)?;
        return standard_format::call(vm,e,&key,args);
    }
    if e.owner.is_builtin() && key.type_name == "System.Buffers.Text.Base64" {
        vm.validate_intrinsic_modifiers(e)?;
        return base64::buffers::evaluate(vm, e, &key, args).map(Some);
    }
    if e.owner.is_builtin() && key.type_name == "System.Numerics.BitOperations" {
        vm.validate_intrinsic_modifiers(e)?;
        return bit_operations::evaluate(e, args).map(Some);
    }
    if vm.game_host {
        let result = game_intrinsics::call(vm, e, args, &key);
        let result = match result {
            Err(Trap::Error(Error::Unsupported(m))) if m.starts_with("game host denies") && !m.contains("\n  at ") => {
                Err(Trap::Error(Error::Unsupported(format!("{m}{}", vm.frame_summary(12)))))
            }
            other => other,
        };
        if let Err(Trap::Error(Error::Unsupported(message))) = &result
            && message.starts_with("game host denies")
            && std::env::var_os("CRYSIRROR_CLR_SURVEY").is_some()
        {
            eprintln!("CLR-SURVEY {}::{}({})", key.type_name, e.name, key.parameter_types.join(","));
            if e.signature.return_type.is_void() {
                return Ok(None);
            }
            let ret = e.signature.return_type.clone();
            return Ok(Some(vm.default_for_sig(e.assembly, &ret, &e.owner.generic_args.clone(), &e.method_args.clone())
                .unwrap_or(Value::Null)));
        }
        return result;
    }
    standalone(vm, e, args, &key)
}

/// Select the shared class-library implementation only while resolving a
/// method. Once a handler starts, an error from a nested guest call must
/// propagate. Retrying the outer handler would repeat its side effects.
pub(super) fn unbound_game_method(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    key: &MethodKey,
) -> VmResult<Option<Value>> {
    if game_os_family(vm, e, key) {
        return Err(Error::Unsupported(format!(
            "game host denies CLR method {}::{}", key.type_name, key.name
        )).into());
    }
    standalone(vm, e, args, key).map_err(|error| match error {
        Trap::Error(Error::Unsupported(reason)) if !reason.starts_with("game host denies") => {
            Error::Unsupported(format!(
                "game host denies CLR method {}::{} ({reason})", key.type_name, key.name
            )).into()
        }
        other => other,
    })
}

/// The intrinsic class library shared by standalone domains and, for
/// families without host or OS access, by game domains.
fn standalone(vm: &mut Runtime, e: &ExternalMethod, args: &[Value], key: &MethodKey) -> VmResult<Option<Value>> {
    // Intrinsics belong to the explicitly bound core/facade type identities,
    // not to arbitrary user types that happen to have a System.* name.
    // User delegates have genuine CLR runtime-implemented methods, and an
    // abstract/interface call may still dispatch to an ordinary IL body.
    // Mono System.dll retains the managed Stopwatch implementation, including
    // a profile-specific Frequency initialized by its own type constructor.
    if !e.owner.is_builtin()
        && key.type_name == "System.Diagnostics.Stopwatch"
        && e.name == "GetTimestamp"
        && vm.assembly(e.owner.assembly)?.name == "System"
        && vm.async_signature_shape(e, args, false, 0, &[], &TypeHandle::builtin(10))
    {
        let assembly = vm.assembly(e.owner.assembly)?;
        let frequency = assembly.type_def(e.owner.token)?.fields.iter().copied().find(|&token| {
            assembly.field(token).is_ok_and(|f| f.name == "Frequency" && f.ty == TypeSig::I8 && f.flags & 0x10 != 0)
        }).ok_or_else(|| unsupported(e))?;
        let frequency = vm.read_static_field(&FieldHandle::new(e.owner.assembly, frequency, e.owner.clone()))?.as_i64()?;
        if frequency <= 0 { return Err(invalid("Stopwatch frequency must be positive").into()); }
        let ticks = i128::from(time::timestamp()?) * i128::from(frequency) / 1_000_000_000;
        return Ok(Some(Value::I64(i64::try_from(ticks).map_err(|_| invalid("Stopwatch counter overflow"))?)));
    }
    if !e.owner.is_builtin() {
        if vm.delegate_type(&e.owner)? {
            return vm.delegate_call(e, args);
        }
        if e.signature.has_this && e.name != ".ctor" {
            if let CallTarget::Managed(method) =
                vm.virtual_target(CallTarget::External(std::sync::Arc::new(e.clone())), &args[0])?
            {
                if vm
                    .assembly(method.assembly)?
                    .method(method.token)?
                    .body
                    .is_some()
                {
                    return vm.invoke_managed(method, args.to_vec());
                }
            }
        }
        return Err(Error::Unsupported(format!(
            "extern method {}::{} in '{}' requires an explicit host binding or supported runtime implementation",
            key.type_name, key.name, vm.assembly(e.owner.assembly)?.name,
        )).into());
    }
    vm.validate_intrinsic_modifiers(e)?;
    if e.signature.has_this && matches!(vm.deref(&args[0])?, Value::Null) {
        return Err(managed("System.NullReferenceException", "null method receiver").into());
    }
    if let Some(result) = managed_foundation(vm, e, args) {
        return result;
    }
    if let Some(result) = legacy_policy::call(vm, e, args) {
        return result;
    }
    if let Some(result) = uri::call(vm, e, args) {
        return result;
    }
    if let Some(result) = guid::call(vm, e, args) {
        return result;
    }
    if let Some(result) = random::call(vm, e, args) {
        return result;
    }
    if let Some(result) = cryptography::call(vm, e, args) {
        return result;
    }
    if let Some(result) = managed_loading::call(vm, e, args) {
        return result;
    }
    if let Some(result) = vm.globalization_call(e, args) {
        return result;
    }
    if let Some(result) = vm.safe_handles_call(e, args) {
        return result;
    }
    if let Some(result) = vm.native_memory_call(e, args) {
        return result;
    }
    if let Some(result) = vm.unsafe_memory_call(e, args) {
        return result;
    }
    if let Some(result) = vm.typed_references_call(e, args) {
        return result;
    }
    if let Some(result) = vm.serialization_info_call(e, args) {
        return result;
    }
    if let Some(result) = immutable_collections::call(vm, e, args) {
        return result;
    }
    if let Some(result) = vm.buffers_call(e, args) {
        return result;
    }
    if let Some(result) = vm.pipelines_call(e, args) {
        return result;
    }
    if let Some(result) = vm.channels_call(e, args) {
        return result;
    }
    if let Some(result) = app_context::call(vm, e, args) {
        return result;
    }
    if let Some(result) = regex::call(vm, e, args) {
        return result;
    }
    if let Some(result) = core_identity::call(vm, e, args) {
        return result;
    }
    if let Some(result) = json::call(vm, e, args) {
        return result;
    }
    if let Some(result) = xml::call(vm, e, args) {
        return result;
    }
    if let Some(result) = vm.compression_call(e, args) {
        return result;
    }
    if let Some(result) = zip::call(vm, e, args) {
        return result;
    }
    if let Some(result) = vm.text_primitives_call(e, args) {
        return result;
    }
    if let Some(result) = vm.scalar_contract_call(e, args) {
        return result;
    }
    if let Some(result) = vm.array_completion_call(e, args) {
        return result;
    }
    if let Some(result) = vm.reflection_completion_call(e, args) {
        return result;
    }
    if let Some(result) = vm.custom_attributes_call(e, args) {
        return result;
    }
    if let Some(result) = vm.assembly_resources_call(e, args) {
        return result;
    }
    if let Some(result) = vm.resource_manager_call(e, args) {
        return result;
    }
    if let Some(result) = vm.gc_handles_call(e, args) {
        return result;
    }
    if let Some(result) = vm.dictionary_runtime_call(e, args) {
        return result;
    }
    if let Some(result) = vm.list_runtime_call(e, args) {
        return result;
    }
    if let Some(result) = vm.timer_runtime_call(e, args) {
        return result;
    }
    if let Some(result) = vm.time_provider_call(e, args) {
        return result;
    }
    if let Some(result) = vm.numeric_types_call(e, args) {
        return result;
    }
    if let Some(result) = vm.bit_converter_call(e, args) {
        return result;
    }
    if let Some(result) = vm.blocking_enumeration_call(e, args) {
        return result;
    }
    if let Some(result) = vm.concurrent_collections_call(e, args) {
        return result;
    }
    if let Some(result) = vm.execution_context_call(e, args) {
        return result;
    }
    if let Some(result) = vm.wait_handle_call(e, args) {
        return result;
    }
    if let Some(result) = vm.semaphore_slim_call(e, args) {
        return result;
    }
    if let Some(result) = vm.synchronization_slim_call(e, args) {
        return result;
    }
    if let Some(result) = vm.thread_local_call(e, args) {
        return result;
    }
    if let Some(result) = vm.decimal_virtual_call(e, args) {
        return result;
    }
    if let Some(result) = vm.decimal_call(e, args) {
        return result;
    }
    if let Some(result) = vm.threading_call(e, args) {
        return result;
    }
    if let Some(result) = vm.big_integer_virtual_call(e, args) {
        return result;
    }
    if let Some(result) = vm.big_integer_call(e, args) {
        return result;
    }
    if let Some(result) = vm.time_call(e, args) {
        return result;
    }
    if let Some(result) = vm.comparers_call(e, args) {
        return result;
    }
    if let Some(result) = vm.ordinal_string_comparer_call(e, args) {
        return result;
    }
    if let Some(result) = vm.collections_extra_call(e, args) {
        return result;
    }
    if let Some(result) = vm.ordered_collections_call(e, args) {
        return result;
    }
    if let Some(result) = vm.linked_priority_call(e, args) {
        return result;
    }
    if let Some(result) = vm.linq_call(e, args) {
        return result;
    }
    if let Some(result) = vm.value_task_equality_virtual_call(e, args) {
        return result;
    }
    if let Some(result) = vm.modern_virtual_call(e, args) {
        return result;
    }
    if tasks::is_task_intrinsic(&key.type_name) {
        return vm.task_call(e, args);
    }
    if key.type_name == "System.Runtime.InteropServices.CollectionsMarshal" {
        return vm.collections_marshal_call(e, args);
    }
    if let Some(result) = vm.task_auxiliary_call(e, args) {
        return result;
    }
    if Runtime::modern_handles(&key.type_name, &e.name) {
        return vm.modern_call(e, args);
    }
    if let Some(result) = vm.encoding_runtime_call(e, args) {
        return result;
    }
    if let Some(result) = vm.io_call(e, args) {
        return result;
    }
    if e.signature.has_this {
        let receiver = vm.deref(&args[0])?;
        if matches!(
            e.name.as_str(),
            "MoveNext" | "get_Current" | "Reset" | "Dispose"
        ) && vm.is_native_enumerator(&receiver)?
        {
            return vm.enumerator_call(e, args);
        }
        if let Value::Object(object) = receiver {
            if matches!(vm.heap.get(object)?, ObjectData::Delegate { .. }) && e.name == "Invoke" {
                return vm.delegate_call(e, args);
            }
            let actual = vm.object_type_data(vm.heap.get(object)?);
            let actual_name = vm.base_type_name(&actual)?;
            if actual.is_builtin()
                && tasks::is_task_intrinsic(&actual_name)
                && key.type_name == "System.IDisposable"
                && e.name == "Dispose"
            {
                let mut actual_method = e.clone();
                actual_method.owner = actual;
                return vm.task_call(&actual_method, args);
            }
            if matches!(vm.heap.get(object)?, ObjectData::Array { .. }) && e.name == "GetEnumerator"
            {
                return vm.array_call(e, args);
            }
            if matches!(vm.heap.get(object)?, ObjectData::Array { .. })
                && matches!(e.name.as_str(), "get_Count" | "get_Item")
                && matches!(
                    key.type_name.as_str(),
                    "System.Collections.Generic.ICollection`1"
                        | "System.Collections.Generic.IReadOnlyCollection`1"
                        | "System.Collections.Generic.IList`1"
                        | "System.Collections.Generic.IReadOnlyList`1"
                        | "System.Collections.ICollection"
                )
            {
                return vm.array_readonly_interface_call(e, args);
            }
            if actual.is_builtin()
                && actual_name == "System.Collections.Generic.List`1"
                && key.type_name.starts_with("System.Collections.")
            {
                return vm.list_call(e, args, &actual);
            }
            if actual.is_builtin()
                && actual_name == "System.Collections.Generic.Dictionary`2"
                && (key.type_name.starts_with("System.Collections.")
                    || matches!(
                        key.type_name.as_str(),
                        "System.Runtime.Serialization.ISerializable"
                            | "System.Runtime.Serialization.IDeserializationCallback"
                    ))
            {
                return vm.dictionary_call(e, args, &actual);
            }
        }
    }
    if vm.array_types.contains_key(&e.owner) || key.type_name == "System.Array" {
        return vm.array_call(e, args);
    }
    if key.type_name == "System.String" {
        return vm.string_call(e, args, &key);
    }
    if key.type_name == "System.Console" {
        return vm.console_call(e, args, &key);
    }
    if key.type_name == "System.Math" || key.type_name == "System.MathF" {
        return vm.math_call(e, args, &key);
    }
    if key.type_name == "System.Collections.Generic.List`1" {
        return vm.list_call(e, args, &e.owner);
    }
    if key.type_name == "System.Collections.Generic.Dictionary`2" {
        return vm.dictionary_call(e, args, &e.owner);
    }
    if vm.delegate_type(&e.owner)? {
        return vm.delegate_call(e, args);
    }
    if key.type_name.ends_with("Exception") {
        return vm.exception_call(e, args, &key);
    }
    if key.type_name == "System.Type"
        || key.type_name == "System.RuntimeType"
        || key.type_name.starts_with("System.Reflection.")
        || key.type_name == "System.Activator"
    {
        return vm.reflection_call(e, args, &key);
    }
    if key.type_name == "System.Threading.Interlocked" {
        return vm.interlocked_call(e, args);
    }
    if key.type_name == "System.Threading.Monitor" {
        return vm.monitor_call(e, args);
    }
    if key.type_name == "System.Threading.Volatile" {
        return vm.volatile_call(e, args);
    }
    if key.type_name == "System.Runtime.CompilerServices.RuntimeHelpers"
        && e.name == "RunClassConstructor"
    {
        return vm.run_class_constructor_call(e, args);
    }
    if key.type_name == "System.Runtime.CompilerServices.RuntimeHelpers"
        && e.name == "InitializeArray"
        && args.len() == 2
    {
        vm.initialize_array(&args[0], &args[1])?;
        return Ok(None);
    }
    if key.type_name == "System.GC" {
        return vm.gc_call(e, args);
    }
    if key.type_name == "System.Runtime.GCSettings" {
        return vm.gc_settings_call(e, args);
    }
    if key.type_name == "System.Object" || key.type_name == "System.ValueType" {
        return vm.object_call(e, args);
    }
    // The fieldless EventArgs base constructor is reached by retained IL in
    // framework ReadyToRun images (for example CancelEventArgs).
    if key.type_name == "System.EventArgs"
        && e.name == ".ctor"
        && e.signature.has_this
        && !e.signature.explicit_this
        && e.signature.params.is_empty()
        && e.signature.return_type == TypeSig::Void
        && e.signature.generic_arity == 0
        && e.signature.calling_convention == 0
        && e.signature.sentinel.is_none()
    {
        vm.heap.get(args[0].as_object()?)?;
        return Ok(None);
    }
    if matches!(
        key.type_name.as_str(),
        "System.Boolean"
            | "System.Char"
            | "System.SByte"
            | "System.Byte"
            | "System.Int16"
            | "System.UInt16"
            | "System.Int32"
            | "System.UInt32"
            | "System.Int64"
            | "System.UInt64"
            | "System.Single"
            | "System.Double"
            | "System.IntPtr"
            | "System.UIntPtr"
    ) {
        return vm.scalar_call(e, args, &key);
    }
    // A managed implementation may satisfy an interface method even if a
    // caller reached the native fallback without virtual dispatch.
    if e.signature.has_this && e.name != ".ctor" {
        if let CallTarget::Managed(method) =
            vm.virtual_target(CallTarget::External(std::sync::Arc::new(e.clone())), &args[0])?
        {
            return vm.invoke_managed(method, args.to_vec());
        }
    }
    Err(Error::Unsupported(format!(
        "{}::{}({})",
        key.type_name,
        key.name,
        key.parameter_types.join(", ")
    ))
    .into())
}

/// Managed-heap and value operations available in both CLR host profiles.
/// Each family validates its exact owner, signature and receiver. Callbacks
/// re-enter the active domain, keeping its bindings and host capabilities.
pub(super) fn managed_foundation(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
) -> Option<VmResult<Option<Value>>> {
    vm.nullable_contract(e, args)
        .or_else(|| reference_tuple::call(vm, e, args))
        .or_else(|| bit_array::call(vm, e, args))
        .or_else(|| string_normalization::call(vm, e, args))
        .or_else(|| base64::call(vm, e, args))
        .or_else(|| vm.weak_references_call(e, args))
}

/// `Convert.ChangeType(object, Type)` between primitives, strings and enums
/// (IConvertible semantics with the invariant culture).
fn change_type(vm: &mut Runtime, value: &Value, target: &Value) -> VmResult<Value> {
    let Value::Object(t) = target else { return Err(managed("System.ArgumentNullException", "conversionType").into()) };
    let ObjectData::Reflection { target: RuntimeToken::Type(ty), .. } = vm.heap.get(*t)?.clone() else {
        return Err(managed("System.ArgumentException", "conversionType").into());
    };
    change_to(vm, value, &ty)
}

/// `Convert.ToXxx(object[, IFormatProvider])`: null converts to the target's
/// zero value, anything else as `IConvertible.ToXxx` (ChangeType semantics).
fn convert_object(vm: &mut Runtime, e: &ExternalMethod, args: &[Value], key: &MethodKey) -> Option<VmResult<Option<Value>>> {
    if e.signature.has_this
        || key.parameter_types.first().is_none_or(|p| p != "System.Object")
        || !(args.len() == 1 || args.len() == 2 && key.parameter_types[1] == "System.IFormatProvider")
    {
        return None;
    }
    let target = match e.name.as_str() {
        "ToBoolean" => "System.Boolean",
        "ToChar" => "System.Char",
        "ToSByte" => "System.SByte",
        "ToByte" => "System.Byte",
        "ToInt16" => "System.Int16",
        "ToUInt16" => "System.UInt16",
        "ToInt32" => "System.Int32",
        "ToUInt32" => "System.UInt32",
        "ToInt64" => "System.Int64",
        "ToUInt64" => "System.UInt64",
        "ToSingle" => "System.Single",
        "ToDouble" => "System.Double",
        _ => return None,
    };
    if args[0].is_null() {
        return Some(Ok(Some(match target {
            "System.Int64" | "System.UInt64" => Value::I64(0),
            "System.Single" => Value::F32(0.0),
            "System.Double" => Value::F64(0.0),
            _ => Value::I32(0),
        })));
    }
    // Decimal sources keep their own rounding implementation.
    match vm.value_type(&args[0]).and_then(|t| vm.type_name(&t)) {
        Ok(name) if name == "System.Decimal" => return None,
        Err(error) => return Some(Err(error.into())),
        Ok(_) => {}
    }
    let ty = vm.builtin_type(target);
    Some(change_to(vm, &args[0], &ty).and_then(|boxed| match &boxed {
        Value::Object(o) => match vm.heap.get(*o)? {
            ObjectData::Boxed { value, .. } => Ok(Some(value.clone())),
            _ => Err(invalid("Convert result is not a boxed primitive").into()),
        },
        other => Ok(Some(other.clone())),
    }))
}

fn change_to(vm: &mut Runtime, value: &Value, ty: &TypeHandle) -> VmResult<Value> {
    let ty = ty.clone();
    if value.is_null() {
        if vm.is_value_type(&ty)? {
            return Err(managed("System.InvalidCastException", "Null object cannot be converted to a value type.").into());
        }
        return Ok(Value::Null);
    }
    let actual = vm.value_type(value)?;
    if vm.type_assignable(&actual, &ty)? {
        return Ok(value.clone());
    }
    let inner = match vm.deref(value)? {
        Value::Object(o) => match vm.heap.get(o)? {
            ObjectData::Boxed { value, .. } => value.clone(),
            ObjectData::String(s) => {
                let s = String::from_utf16_lossy(s);
                return change_from_string(vm, &s, &ty);
            }
            _ => return Err(managed("System.InvalidCastException", "Object must implement IConvertible.").into()),
        },
        other => other,
    };
    let source = vm.type_name(&actual)?;
    let number = match &inner {
        Value::I32(i) if source == "System.UInt32" => f64::from(*i as u32),
        Value::I32(i) => f64::from(*i),
        Value::I64(i) if source == "System.UInt64" => *i as u64 as f64,
        Value::I64(i) => *i as f64,
        Value::F32(f) => f64::from(*f),
        Value::F64(f) => *f,
        _ => return Err(managed("System.InvalidCastException", "Invalid cast.").into()),
    };
    let target_name = vm.type_name(&ty)?;
    let integral = |v: f64, lo: f64, hi: f64| -> VmResult<f64> {
        let r = if source == "System.Single" || source == "System.Double" { v.round_ties_even() } else { v };
        if r < lo || r > hi {
            return Err(managed("System.OverflowException", "Value was either too large or too small.").into());
        }
        Ok(r)
    };
    let out = match target_name.as_str() {
        "System.Boolean" => Value::I32(i32::from(number != 0.0)),
        "System.Byte" => Value::I32(integral(number, 0.0, 255.0)? as i32),
        "System.SByte" => Value::I32(integral(number, -128.0, 127.0)? as i32),
        "System.Int16" => Value::I32(integral(number, -32768.0, 32767.0)? as i32),
        "System.UInt16" | "System.Char" => Value::I32(integral(number, 0.0, 65535.0)? as i32),
        "System.Int32" => Value::I32(integral(number, f64::from(i32::MIN), f64::from(i32::MAX))? as i32),
        "System.UInt32" => Value::I32(integral(number, 0.0, f64::from(u32::MAX))? as u32 as i32),
        "System.Int64" => Value::I64(integral(number, i64::MIN as f64, i64::MAX as f64)? as i64),
        "System.UInt64" => Value::I64(integral(number, 0.0, u64::MAX as f64)? as u64 as i64),
        "System.Single" => Value::F32(number as f32),
        "System.Double" => Value::F64(number),
        "System.String" => {
            let text = vm.intrinsic_text(value, true)?;
            return Ok(Value::Object(vm.string_utf16(text)?));
        }
        _ => return Err(managed("System.InvalidCastException", &format!("Invalid cast from '{source}' to '{target_name}'.")).into()),
    };
    Ok(vm.box_for_type(out, &ty)?)
}

fn change_from_string(vm: &mut Runtime, s: &str, ty: &TypeHandle) -> VmResult<Value> {
    let name = vm.type_name(ty)?;
    let t = s.trim();
    let bad = || -> Trap { managed("System.FormatException", "Input string was not in a correct format.").into() };
    let out = match name.as_str() {
        "System.Boolean" => match t.to_ascii_lowercase().as_str() {
            "true" => Value::I32(1),
            "false" => Value::I32(0),
            _ => return Err(bad()),
        },
        "System.Byte" | "System.SByte" | "System.Int16" | "System.UInt16" | "System.Int32" => Value::I32(t.parse::<i64>().map_err(|_| bad())? as i32),
        "System.UInt32" => Value::I32(t.parse::<u32>().map_err(|_| bad())? as i32),
        "System.Int64" => Value::I64(t.parse::<i64>().map_err(|_| bad())?),
        "System.UInt64" => Value::I64(t.parse::<u64>().map_err(|_| bad())? as i64),
        "System.Single" => Value::F32(t.parse::<f32>().map_err(|_| bad())?),
        "System.Double" => Value::F64(t.parse::<f64>().map_err(|_| bad())?),
        "System.Char" => Value::I32(t.chars().next().ok_or_else(bad)? as i32),
        _ => return Err(managed("System.InvalidCastException", &format!("Invalid cast from 'System.String' to '{name}'.")).into()),
    };
    Ok(vm.box_for_type(out, ty)?)
}
