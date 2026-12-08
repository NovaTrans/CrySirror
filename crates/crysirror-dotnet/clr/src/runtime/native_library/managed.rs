//! Managed NativeLibrary APIs and per-assembly DllImport resolvers. Loader
//! references are real OS references; callbacks run without registry locks.
use super::*;
use crate::runtime::*;
use std::collections::HashMap;
use std::ffi::CString;
use std::sync::{Arc, Mutex, OnceLock};

const OWNER: &str = "System.Runtime.InteropServices.NativeLibrary";
const RESOLVER: u32 = 0xf9e1_0001;
static HANDLES: OnceLock<Mutex<HashMap<usize, Vec<Arc<NativeLibrary>>>>> = OnceLock::new();
static MAIN: OnceLock<Arc<NativeLibrary>> = OnceLock::new();
// Bound imports retain a loader reference for process lifetime, just like the
// existing default import cache. Free only consumes references from Load.
static BOUND: OnceLock<Mutex<HashMap<usize, Arc<NativeLibrary>>>> = OnceLock::new();

fn handles() -> &'static Mutex<HashMap<usize, Vec<Arc<NativeLibrary>>>> {
    HANDLES.get_or_init(|| Mutex::new(HashMap::default()))
}
fn retain(library: NativeLibrary) -> Result<usize> {
    let library = Arc::new(library);
    let raw = library.raw_handle();
    let mut table = handles()
        .lock()
        .map_err(|_| Error::Host("native handle registry is poisoned".into()))?;
    table
        .try_reserve(1)
        .map_err(|e| Error::ResourceLimit(e.to_string()))?;
    let entries = table.entry(raw).or_default();
    entries
        .try_reserve(1)
        .map_err(|e| Error::ResourceLimit(e.to_string()))?;
    entries.push(library);
    Ok(raw)
}
fn release(raw: usize) -> Result<()> {
    if raw == 0 {
        return Ok(());
    }
    let removed = {
        let mut table = handles()
            .lock()
            .map_err(|_| Error::Host("native handle registry is poisoned".into()))?;
        let entries = table.get_mut(&raw).ok_or_else(|| {
            invalid("native library handle is not owned or has already been freed")
        })?;
        let library = entries
            .pop()
            .ok_or_else(|| invalid("empty native handle registry entry"))?;
        if entries.is_empty() {
            table.remove(&raw);
        }
        library
    };
    // dlclose/FreeLibrary may run native destructors. Never hold the registry.
    drop(removed);
    Ok(())
}
pub(in crate::runtime) fn registered(raw: usize) -> Result<Arc<NativeLibrary>> {
    if let Some(main) = MAIN.get().filter(|main| main.raw_handle() == raw) {
        return Ok(main.clone());
    }
    handles()
        .lock()
        .map_err(|_| Error::Host("native handle registry is poisoned".into()))?
        .get(&raw)
        .and_then(|entries| entries.last())
        .cloned()
        .ok_or_else(|| invalid("native library handle is not live in this host"))
}
fn pin_binding(library: Arc<NativeLibrary>) -> Result<()> {
    let mut cache = BOUND
        .get_or_init(|| Mutex::new(HashMap::default()))
        .lock()
        .map_err(|_| Error::Host("bound native library registry is poisoned".into()))?;
    cache
        .try_reserve(1)
        .map_err(|e| Error::ResourceLimit(e.to_string()))?;
    cache.entry(library.raw_handle()).or_insert(library);
    Ok(())
}
fn symbol_name(text: &str) -> CString {
    // NativeLibrary itself forwards UTF-16 strings to OS C-string APIs. Its
    // public API permits embedded NUL; metadata import names remain strict.
    CString::new(text.split('\0').next().unwrap_or("")).unwrap()
}

impl Runtime {
    fn native_search_path_flags(
        &self,
        assembly: usize,
        method: Option<u32>,
    ) -> Result<Option<i32>> {
        let image = self.assembly(assembly)?;
        for parent in method.into_iter().chain(std::iter::once(0x2000_0001)) {
            let mut found = None;
            for attribute in image.custom_attributes_for(parent) {
                if image.custom_attribute_type_name(attribute)?
                    != "System.Runtime.InteropServices.DefaultDllImportSearchPathsAttribute"
                {
                    continue;
                }
                if found.is_some()
                    || attribute.value.len() != 8
                    || attribute.value[..2] != [1, 0]
                    || attribute.value[6..] != [0, 0]
                {
                    return Err(Error::BadImage(
                        "invalid DefaultDllImportSearchPathsAttribute".into(),
                    ));
                }
                found = Some(i32::from_le_bytes(
                    attribute.value[2..6].try_into().unwrap(),
                ));
            }
            if found.is_some() {
                return Ok(found);
            }
        }
        Ok(None)
    }
    fn native_library_null(&mut self, parameter: &str) -> Trap {
        self.reflection_instantiation_error(
            "System.ArgumentNullException",
            "Value cannot be null.",
            Some(parameter),
        )
    }
    fn native_library_string(&mut self, value: &Value, parameter: &str) -> VmResult<String> {
        if matches!(value, Value::Null) {
            return Err(self.native_library_null(parameter));
        }
        Ok(String::from_utf16_lossy(&self.string_value(value)?))
    }
    fn native_library_assembly(&mut self, value: &Value) -> VmResult<Option<usize>> {
        if matches!(value, Value::Null) {
            return Err(self.native_library_null("assembly"));
        }
        let actual = self.object_type_data(self.heap.get(value.as_object()?)?);
        if !actual.is_builtin()
            || self.base_type_name(&actual)? != "System.Reflection.RuntimeAssembly"
        {
            return Err(managed(
                "System.ArgumentException",
                "assembly must be a RuntimeAssembly",
            )
            .into());
        }
        if core_identity::profile_only_assembly(self, value) {
            return Ok(None);
        }
        Ok(Some(self.reflected_resource_assembly(value)?))
    }
    fn native_library_open(
        &self,
        name: &str,
        assembly: Option<usize>,
        flags: Option<i32>,
        high_level: bool,
    ) -> NativeResult<NativeLibrary> {
        let name = name.split('\0').next().unwrap_or("");
        if !high_level {
            return NativeLibrary::open(name);
        }
        let resolved = self.native_import_path(name);
        if resolved != name {
            return NativeLibrary::open(&resolved);
        }
        // AssemblyDirectory is a managed path policy; other flags are OS flags.
        if flags.is_none_or(|flags| flags & 2 != 0) {
            if let Some(directory) = assembly
                .and_then(|assembly| self.assembly_location(assembly).ok().flatten())
                .and_then(|path| path.parent())
            {
                if !name.contains('/') && !name.contains('\\') {
                    for candidate in super::super::pinvoke::library_candidates(
                        name,
                        cfg!(windows),
                        cfg!(target_vendor = "apple"),
                    ) {
                        if let Some(path) = directory.join(candidate).to_str() {
                            if let Ok(library) = NativeLibrary::open(path) {
                                return Ok(library);
                            }
                        }
                    }
                }
            }
        }
        super::super::pinvoke::open_native_library(name)
    }

    pub(in crate::runtime) fn native_library_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> Option<VmResult<Option<Value>>> {
        if !e.owner.is_builtin() || self.base_type_name(&e.owner).ok()?.as_str() != OWNER {
            return None;
        }
        Some((|| {
            if !e.owner.generic_args.is_empty()
                || e.signature.has_this
                || e.signature.generic_arity != 0
                || !e.method_args.is_empty()
            {
                return Err(Error::Unsupported("NativeLibrary signature".into()).into());
            }
            let text = TypeHandle::builtin(14);
            let native = TypeHandle::builtin(24);
            let boolean = TypeHandle::builtin(2);
            let void = TypeHandle::builtin(1);
            let native_ref = self.compound_type(native.clone(), CompoundTypeKind::ByRef)?;
            let assembly_type = self.builtin_type("System.Reflection.Assembly");
            let path_enum = self.builtin_type("System.Runtime.InteropServices.DllImportSearchPath");
            let mut search = self.builtin_type("System.Nullable`1");
            search.generic_args.push(path_enum);
            let resolver_type =
                self.builtin_type("System.Runtime.InteropServices.DllImportResolver");
            let high = args.len() >= 3 && matches!(e.name.as_str(), "Load" | "TryLoad");
            let parameters: Vec<TypeHandle> = match e.name.as_str() {
                "Load" if high => vec![text.clone(), assembly_type.clone(), search.clone()],
                "TryLoad" if high => vec![
                    text.clone(),
                    assembly_type.clone(),
                    search.clone(),
                    native_ref.clone(),
                ],
                "Load" => vec![text.clone()],
                "TryLoad" => vec![text.clone(), native_ref.clone()],
                "Free" => vec![native.clone()],
                "GetExport" => vec![native.clone(), text.clone()],
                "TryGetExport" => vec![native.clone(), text.clone(), native_ref.clone()],
                "GetMainProgramHandle" => vec![],
                "SetDllImportResolver" => vec![assembly_type, resolver_type.clone()],
                _ => return Err(Error::Unsupported(format!("NativeLibrary.{}", e.name)).into()),
            };
            let returns = match e.name.as_str() {
                "Free" | "SetDllImportResolver" => &void,
                "TryLoad" | "TryGetExport" => &boolean,
                _ => &native,
            };
            if !self.async_signature_shape(e, args, false, 0, &parameters, returns) {
                return Err(Error::Unsupported("NativeLibrary signature".into()).into());
            }
            match e.name.as_str() {
                "Load" | "TryLoad" => {
                    let trying = e.name == "TryLoad";
                    let name = self.native_library_string(
                        &args[0],
                        if high { "libraryName" } else { "libraryPath" },
                    )?;
                    let assembly = if high {
                        self.native_library_assembly(&args[1])?
                    } else {
                        None
                    };
                    let flags = if high {
                        let (has, value) = self.nullable_parts(&args[2])?;
                        has.then(|| value.as_i32()).transpose()?
                    } else {
                        None
                    };
                    let flags = match (flags, assembly) {
                        (None, Some(assembly)) if high => {
                            self.native_search_path_flags(assembly, None)?
                        }
                        _ => flags,
                    };
                    if cfg!(windows) && flags.is_some_and(|flags| flags & !2 != 0) {
                        return Err(Error::Unsupported("NativeLibrary high-level Windows search flags require LoadLibraryExW policy".into()).into());
                    }
                    let output = if trying {
                        let Value::ByRef(output) = args.last().unwrap() else {
                            return Err(invalid("NativeLibrary output is not a reference").into());
                        };
                        self.validate_memory_view_output(output, Some(&native))?;
                        self.read_byref(output)?.as_native_int()?;
                        Some(output)
                    } else {
                        None
                    };
                    if !AVAILABLE {
                        return Err(Error::Unsupported(
                            "native dynamic-library loading on this target".into(),
                        )
                        .into());
                    }
                    let raw = match self.native_library_open(&name, assembly, flags, high) {
                        Ok(library) => retain(library)?,
                        Err(_) if trying => 0,
                        Err(message) => {
                            return Err(managed("System.DllNotFoundException", &message).into())
                        }
                    };
                    if let Some(output) = output {
                        if let Err(error) = self.write_byref(output, Value::NativeInt(raw as isize))
                        {
                            let _ = release(raw);
                            return Err(error.into());
                        }
                        Ok(Some(Value::I32(i32::from(raw != 0))))
                    } else {
                        Ok(Some(Value::NativeInt(raw as isize)))
                    }
                }
                "Free" => {
                    release(args[0].as_native_int()? as usize)?;
                    Ok(None)
                }
                "GetExport" | "TryGetExport" => {
                    let raw = args[0].as_native_int()? as usize;
                    if raw == 0 {
                        return Err(self.native_library_null("handle"));
                    }
                    let name = self.native_library_string(&args[1], "name")?;
                    let output = if e.name == "TryGetExport" {
                        let Value::ByRef(output) = &args[2] else {
                            return Err(invalid("NativeLibrary output is not a reference").into());
                        };
                        self.validate_memory_view_output(output, Some(&native))?;
                        self.read_byref(output)?.as_native_int()?;
                        Some(output)
                    } else {
                        None
                    };
                    let library = registered(raw)?;
                    let symbol = match library.symbol(&symbol_name(&name)) {
                        Ok(symbol) => symbol,
                        Err(_) if output.is_some() => 0,
                        Err(message) => {
                            return Err(
                                managed("System.EntryPointNotFoundException", &message).into()
                            )
                        }
                    };
                    if let Some(output) = output {
                        self.write_byref(output, Value::NativeInt(symbol as isize))?;
                        Ok(Some(Value::I32(i32::from(symbol != 0))))
                    } else {
                        Ok(Some(Value::NativeInt(symbol as isize)))
                    }
                }
                "GetMainProgramHandle" => {
                    let main = if let Some(main) = MAIN.get() {
                        main.clone()
                    } else {
                        let opened =
                            Arc::new(NativeLibrary::current_process().map_err(|message| {
                                managed("System.ComponentModel.Win32Exception", &message)
                            })?);
                        let _ = MAIN.set(opened.clone());
                        MAIN.get().cloned().unwrap_or(opened)
                    };
                    Ok(Some(Value::NativeInt(main.raw_handle() as isize)))
                }
                "SetDllImportResolver" => {
                    if matches!(args[0], Value::Null) {
                        return Err(self.native_library_null("assembly"));
                    }
                    if matches!(args[1], Value::Null) {
                        return Err(self.native_library_null("resolver"));
                    }
                    self.native_library_assembly(&args[0])?;
                    let actual = self.object_type_data(self.heap.get(args[1].as_object()?)?);
                    if !self.type_assignable(&actual, &resolver_type)? {
                        return Err(invalid("DllImportResolver value has incompatible type").into());
                    }
                    // Assembly objects are cached and rooted for their domain's
                    // lifetime. Object identity also covers intrinsic assemblies.
                    let object = args[0].as_object()?;
                    let key = self.native_resolver_key(object);
                    if self.statics.contains_key(&key) {
                        return Err(managed(
                            "System.InvalidOperationException",
                            "A resolver is already registered for this assembly.",
                        )
                        .into());
                    }
                    self.statics
                        .try_reserve(1)
                        .map_err(|e| Error::ResourceLimit(e.to_string()))?;
                    self.statics.insert(key, args[1].clone());
                    Ok(None)
                }
                _ => unreachable!(),
            }
        })())
    }

    fn native_resolver_key(&mut self, object: ObjectRef) -> FieldHandle {
        // Use a distinct type key whose object representation is stable for the
        // domain. No native pointer or managed object address is exposed here.
        let mut owner = self.builtin_type(&format!("UnityClr.NativeResolver:{object:?}"));
        if let Ok(assembly) = self.reflected_resource_assembly(&Value::Object(object)) {
            owner.generic_args.push(TypeHandle::new(assembly, 0));
        }
        FieldHandle::new(usize::MAX, RESOLVER, owner)
    }

    pub(in crate::runtime) fn native_resolved_symbol(
        &mut self,
        e: &ExternalMethod,
        map: &ImplMap,
    ) -> VmResult<usize> {
        // Host-supplied intrinsic signatures do not have an Assembly or a
        // MethodDef on which a managed DllImportResolver can be registered.
        if e.method_token.is_none() && e.owner.is_builtin() {
            return Ok(super::super::pinvoke::native_symbol(
                &self.native_import_path(&map.module_name),
                &map.import_name,
            )?);
        }
        let cache_owner = self.builtin_type(OWNER);
        let cache = e
            .method_token
            .map(|token| FieldHandle::new(e.assembly, token, cache_owner));
        if let Some(value) = cache.as_ref().and_then(|key| self.statics.get(key)) {
            return Ok(value.as_native_int()? as usize);
        }
        let assembly = self.resource_assembly_object(e.assembly)?;
        let key = self.native_resolver_key(assembly.as_object()?);
        let resolver = self.statics.get(&key).cloned();
        let resolved = if let Some(resolver) = resolver {
            let mark = self.transient_roots.len();
            self.transient_roots
                .extend([assembly.clone(), resolver.clone()]);
            let call = (|| -> VmResult<Option<usize>> {
                let name = Value::Object(self.string(&map.module_name)?);
                self.transient_roots.push(name.clone());
                let path_enum =
                    self.builtin_type("System.Runtime.InteropServices.DllImportSearchPath");
                let mut nullable = self.builtin_type("System.Nullable`1");
                nullable.generic_args.push(path_enum);
                let flags = self.native_search_path_flags(e.assembly, e.method_token)?;
                let search = self.nullable_value(&nullable, flags.map(Value::I32))?;
                let value = self
                    .async_invoke_delegate(resolver, vec![name, assembly, search])?
                    .ok_or_else(|| invalid("DllImportResolver returned void"))?;
                let handle = value.as_native_int()? as usize;
                if handle == 0 {
                    return Ok(None);
                }
                let library = registered(handle)?;
                let name = CString::new(map.import_name.as_bytes()).map_err(|_| {
                    managed(
                        "System.EntryPointNotFoundException",
                        "native symbol contains NUL",
                    )
                })?;
                let symbol = library
                    .symbol(&name)
                    .map_err(|message| managed("System.EntryPointNotFoundException", &message))?;
                pin_binding(library)?;
                Ok(Some(symbol))
            })();
            self.transient_roots.truncate(mark);
            call?
        } else {
            None
        };
        let symbol = match resolved {
            Some(symbol) => symbol,
            None => super::super::pinvoke::native_symbol(
                &self.native_import_path(&map.module_name),
                &map.import_name,
            )?,
        };
        if let Some(cache) = cache {
            self.statics
                .try_reserve(1)
                .map_err(|e| Error::ResourceLimit(e.to_string()))?;
            self.statics
                .insert(cache, Value::NativeInt(symbol as isize));
        }
        Ok(symbol)
    }
}
