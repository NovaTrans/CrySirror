//! Domain-owned application data and explicitly selected managed-host identity.
//! Names, values and the cached fallback directory are ordinary traced objects.
use super::*;
const OWNER: &str = "System.AppContext";
const DATA: u32 = 0xfbb0_0401;
const SWITCHES: u32 = 0xfbb0_0402;
const DEFAULT_BASE_DIRECTORY: u32 = 0xfbb0_0403;
const BASE_DIRECTORY_DATA: &str = "APP_CONTEXT_BASE_DIRECTORY";

#[derive(Default)]
pub(super) struct HostState {
    pub(super) mono_string_hash: Option<(usize, usize, fn(&[u16]) -> i32)>,
    pub(super) locations: HashMap<usize, std::path::PathBuf>,
    entry_assembly: Option<usize>,
    entry_was_selected: bool,
}

impl Runtime {
    /// Supply host configuration before typed state or managed execution has
    /// frozen binding policy. The object is rooted before allocating the key.
    pub fn set_app_context_property(&mut self, name: &str, value: Value) -> Result<()> {
        if self.binding_frozen {
            return Err(Error::Host("host AppContext properties must be configured before managed execution or typed state creation".into()));
        }
        self.set_app_domain_value(name, value)
    }

    /// Read the same GC-traced slot used by AppDomain.GetData in this runtime.
    pub fn app_domain_value(&mut self, name: &str) -> Result<Value> {
        get_data(self, &name.encode_utf16().collect::<Vec<_>>())
    }

    /// Execute AppDomain.SetData for translated guest code, including after initialization.
    pub fn set_app_domain_value(&mut self, name: &str, value: Value) -> Result<()> {
        match &value {
            Value::Null => (),
            Value::Object(object) => {
                self.heap.get(*object)?;
            }
            _ => {
                return Err(Error::Host(
                    "AppContext property value must be an object or null".into(),
                ))
            }
        }
        let mark = self.transient_roots.len();
        self.transient_roots.push(value.clone());
        let result = (|| {
            let key = Value::Object(self.string(name)?);
            self.transient_roots.push(key.clone());
            store(
                self,
                DATA,
                key,
                &name.encode_utf16().collect::<Vec<_>>(),
                value,
            )
        })();
        self.transient_roots.truncate(mark);
        result
    }

    /// Supply a host switch before managed execution. Managed SetSwitch keeps
    /// its existing ability to update the same store during execution.
    pub fn set_app_context_switch(&mut self, name: &str, enabled: bool) -> Result<()> {
        if self.binding_frozen {
            return Err(Error::Host("host AppContext switches must be configured before managed execution or typed state creation".into()));
        }
        if name.is_empty() {
            return Err(Error::Host(
                "AppContext switch name must not be empty".into(),
            ));
        }
        let mark = self.transient_roots.len();
        let result = (|| {
            let key = Value::Object(self.string(name)?);
            self.transient_roots.push(key.clone());
            store(
                self,
                SWITCHES,
                key,
                &name.encode_utf16().collect::<Vec<_>>(),
                Value::I32(i32::from(enabled)),
            )
        })();
        self.transient_roots.truncate(mark);
        result
    }

    /// Load bytes with a file origin explicitly supplied by the host. The path
    /// must exist and is canonicalized; the host associates these bytes with that
    /// path. Use `load_file` to have the runtime read the origin itself.
    pub fn load_assembly_with_origin(
        &mut self,
        bytes: &[u8],
        origin: impl AsRef<std::path::Path>,
    ) -> Result<usize> {
        self.check_metadata_admission(bytes.len())?;
        self.load_assembly_at_origin(bytes, std::fs::canonicalize(origin)?)
    }

    pub(super) fn load_assembly_at_origin(
        &mut self,
        bytes: &[u8],
        origin: std::path::PathBuf,
    ) -> Result<usize> {
        self.app_context_host
            .locations
            .try_reserve(1)
            .map_err(|error| Error::ResourceLimit(error.to_string()))?;
        let assembly = self.admit_assembly(bytes)?;
        self.app_context_host.locations.insert(assembly, origin);
        self.notify_host_assembly_loaded(assembly)?;
        Ok(assembly)
    }

    /// Select the managed application entry assembly for this domain. Loading a
    /// library or invoking one of its methods does not implicitly select it.
    /// An explicit `None` represents a native host without a managed entry.
    /// This does not change application data or reset BaseDirectory's fallback.
    pub fn set_entry_assembly(&mut self, assembly: Option<usize>) -> Result<()> {
        if let Some(assembly) = assembly {
            self.assembly(assembly)?;
        }
        self.app_context_host.entry_assembly = assembly;
        self.app_context_host.entry_was_selected = true;
        Ok(())
    }

    /// The explicitly selected entry, if any; this is independent of the current
    /// managed stack and of the order in which dependencies were loaded.
    pub fn entry_assembly(&self) -> Option<usize> {
        self.app_context_host.entry_assembly
    }

    /// Canonical file origin recorded by `load_file`. Byte-loaded assemblies have
    /// no file origin; no process executable or working directory is substituted.
    pub fn assembly_location(&self, assembly: usize) -> Result<Option<&std::path::Path>> {
        self.assembly(assembly)?;
        Ok(self
            .app_context_host
            .locations
            .get(&assembly)
            .map(|path| path.as_path()))
    }

    /// Set the same domain data slot as managed AppContext.SetData. Strings are
    /// retained exactly, including empty or relative values. None clears it.
    pub fn set_app_context_base_directory(&mut self, directory: Option<&str>) -> Result<()> {
        let mark = self.transient_roots.len();
        let result = (|| {
            let name = Value::Object(self.string(BASE_DIRECTORY_DATA)?);
            self.transient_roots.push(name.clone());
            let value = match directory {
                Some(directory) => host_text(self, directory)?,
                None => Value::Null,
            };
            self.transient_roots.push(value.clone());
            store(
                self,
                DATA,
                name,
                &BASE_DIRECTORY_DATA.encode_utf16().collect::<Vec<_>>(),
                value,
            )
        })();
        self.transient_roots.truncate(mark);
        result
    }

    /// Configure a managed application host from a loaded assembly's actual file
    /// origin. The CLI uses this for both run and invoke. Embedders can instead
    /// select an entry and supply their own explicit application directory.
    pub fn configure_managed_application(&mut self, assembly: usize) -> Result<()> {
        self.assembly(assembly)?;
        let directory = fallback_directory(self, Some(assembly))?;
        self.set_app_context_base_directory(Some(&directory))?;
        self.set_entry_assembly(Some(assembly))
    }

    pub(super) fn select_entry_for_invocation(&mut self, assembly: usize) -> Result<()> {
        if !self.app_context_host.entry_was_selected {
            self.set_entry_assembly(Some(assembly))?;
        }
        Ok(())
    }
}

fn fallback_directory(vm: &Runtime, entry: Option<usize>) -> Result<String> {
    let directory = match entry {
        Some(assembly) => vm
            .assembly_location(assembly)?
            .and_then(std::path::Path::parent),
        None => None,
    };
    let Some(directory) = directory else {
        return Ok(String::new());
    };
    let mut text = directory
        .to_str()
        .ok_or_else(|| {
            Error::Unsupported(
                "managed application directory is not representable as Unicode".into(),
            )
        })?
        .to_owned();
    if !text.ends_with(std::path::MAIN_SEPARATOR) {
        text.push(std::path::MAIN_SEPARATOR);
    }
    Ok(text)
}

fn host_text(vm: &mut Runtime, text: &str) -> Result<Value> {
    if text.is_empty() {
        if let Some(object) = vm.interned.get(&Vec::<u16>::new()) {
            return Ok(Value::Object(*object));
        }
        let object = vm.string_utf16(Vec::new())?;
        vm.interned.insert(Vec::new(), object);
        Ok(Value::Object(object))
    } else {
        Ok(Value::Object(vm.string(text)?))
    }
}

pub(super) fn assembly_location_value(vm: &mut Runtime, assembly: usize) -> Result<Value> {
    let location = vm
        .assembly_location(assembly)?
        .map(|path| {
            path.to_str().ok_or_else(|| {
                Error::Unsupported("assembly file origin is not representable as Unicode".into())
            })
        })
        .transpose()?
        .unwrap_or("")
        .to_owned();
    host_text(vm, &location)
}

fn base_directory(vm: &mut Runtime) -> Result<Value> {
    let value = get_data(vm, &BASE_DIRECTORY_DATA.encode_utf16().collect::<Vec<_>>())?;
    if let Value::Object(object) = &value {
        if matches!(vm.heap.get(*object)?, ObjectData::String(_)) {
            return Ok(value);
        }
    }
    let cache = key(vm, DEFAULT_BASE_DIRECTORY);
    if let Some(value) = vm.statics.get(&cache) {
        return Ok(value.clone());
    }
    let text = fallback_directory(vm, vm.entry_assembly())?;
    let value = host_text(vm, &text)?;
    vm.statics.insert(cache, value.clone());
    Ok(value)
}

fn target_framework_name(vm: &mut Runtime) -> VmResult<Value> {
    let Some(assembly) = vm.entry_assembly() else {
        return Ok(Value::Null);
    };
    let attribute_name = "System.Runtime.Versioning.TargetFrameworkAttribute";
    let records = vm.assembly(assembly)?.custom_attributes.len();
    let attribute_type = vm.builtin_type(attribute_name);
    let mut selected = None;
    for index in 0..records {
        vm.steps = vm
            .steps
            .checked_add(1)
            .ok_or_else(|| Error::ResourceLimit("AppContext attribute work overflow".into()))?;
        if vm.config.max_steps.is_some_and(|limit| vm.steps > limit) {
            return Err(
                Error::ResourceLimit("AppContext attribute work budget exceeded".into()).into(),
            );
        }
        vm.thread_safepoint()?;
        let attribute = {
            let image = vm.assembly(assembly)?;
            let attribute = &image.custom_attributes[index];
            if attribute.parent != 0x2000_0001
                || image.custom_attribute_type_name(attribute)? != attribute_name
            {
                continue;
            }
            attribute.clone()
        };
        let CallTarget::External(external) =
            vm.resolve_method(assembly, attribute.constructor, &[], &[])?
        else {
            continue;
        };
        if external.owner != attribute_type {
            continue;
        }
        let declaration = vm
            .assembly(assembly)?
            .target_framework_attribute_declaration(&attribute)
            .map_err(|error| {
                vm.reflection_instantiation_error(
                    "System.Reflection.CustomAttributeFormatException",
                    &error.to_string(),
                    None,
                )
            })?;
        let Some(raw) = declaration.framework_name else {
            return Err(vm.reflection_instantiation_error(
                "System.ArgumentNullException",
                "Value cannot be null.",
                Some("frameworkName"),
            ));
        };
        if selected.replace(raw).is_some() {
            return Err(vm.reflection_instantiation_error(
                "System.Reflection.AmbiguousMatchException",
                "Multiple custom attributes of the same type were found.",
                None,
            ));
        }
    }
    // The actual attribute's raw string is returned, not a parsed TFM or the VM
    // version. Each lookup observes the current explicitly selected entry.
    match selected {
        Some(raw) => host_text(vm, &raw).map_err(Into::into),
        None => Ok(Value::Null),
    }
}

fn key(vm: &mut Runtime, token: u32) -> FieldHandle {
    FieldHandle::new(usize::MAX, token, vm.builtin_type(OWNER))
}
fn entries(vm: &mut Runtime, token: u32) -> Result<Vec<Value>> {
    let key = key(vm, token);
    let value = vm.statics.get(&key).cloned().unwrap_or(Value::Null);
    if matches!(value, Value::Null) {
        Ok(vec![])
    } else {
        vm.array_elements(&value)
    }
}
pub(super) fn get_data(vm: &mut Runtime, name: &[u16]) -> Result<Value> {
    Ok(lookup(vm, DATA, name)?.unwrap_or(Value::Null))
}
fn store(vm: &mut Runtime, token: u32, name: Value, text: &[u16], value: Value) -> Result<()> {
    let mut values = entries(vm, token)?;
    let at = values
        .chunks_exact(2)
        .position(|pair| vm.string_value(&pair[0]).ok().as_deref() == Some(text));
    if let Some(at) = at {
        values[at * 2 + 1] = value;
    } else {
        values
            .try_reserve(2)
            .map_err(|_| managed("System.OutOfMemoryException", "AppContext data"))?;
        values.push(name);
        values.push(value);
    }
    let array = vm.make_array(TypeHandle::builtin(28), values)?;
    let key = key(vm, token);
    vm.statics.insert(key, Value::Object(array));
    Ok(())
}
fn lookup(vm: &mut Runtime, token: u32, name: &[u16]) -> Result<Option<Value>> {
    let key = key(vm, token);
    let Some(Value::Object(array)) = vm.statics.get(&key) else {
        return Ok(None);
    };
    let ObjectData::Array { elements, .. } = vm.heap.get(*array)? else {
        return Err(invalid("AppContext data store is not an array"));
    };
    for pair in elements.to_vec().chunks_exact(2) {
        if let ObjectData::String(text) = vm.heap.get(pair[0].as_object()?)? {
            if text == name {
                return Ok(Some(pair[1].clone()));
            }
        }
    }
    Ok(None)
}
fn parse_switch(vm: &Runtime, value: &Value) -> Result<Option<bool>> {
    let Value::Object(object) = value else {
        return Ok(None);
    };
    let ObjectData::String(text) = vm.heap.get(*object)? else {
        return Ok(None);
    };
    // Boolean.TryParse trims UTF-16 Char.IsWhiteSpace and NUL, then compares
    // only the ASCII spellings true/false without regard to letter case.
    let whitespace = |c: u16| {
        matches!(
            c,
            0 | 0x0009..=0x000d | 0x0020 | 0x0085 | 0x00a0 | 0x1680
                | 0x2000..=0x200a | 0x2028 | 0x2029 | 0x202f | 0x205f | 0x3000
        )
    };
    let start = text
        .iter()
        .position(|c| !whitespace(*c))
        .unwrap_or(text.len());
    let end = text
        .iter()
        .rposition(|c| !whitespace(*c))
        .map(|n| n + 1)
        .unwrap_or(start);
    let text = &text[start..end];
    let equal = |word: &[u8]| {
        text.len() == word.len()
            && text
                .iter()
                .zip(word)
                .all(|(&a, &b)| a == u16::from(b) || a == u16::from(b.to_ascii_uppercase()))
    };
    Ok(if equal(b"true") {
        Some(true)
    } else if equal(b"false") {
        Some(false)
    } else {
        None
    })
}
/// Read the same explicit-switch/data fallback used by managed TryGetSwitch.
pub(in crate::runtime) fn get_switch(vm: &mut Runtime, name: &[u16]) -> Result<Option<bool>> {
    if let Some(value) = lookup(vm, SWITCHES, name)? {
        Ok(Some(value.as_i32()? != 0))
    } else {
        let value = get_data(vm, name)?;
        parse_switch(vm, &value)
    }
}

pub(super) fn call(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
) -> Option<VmResult<Option<Value>>> {
    if !e.owner.is_builtin() || vm.base_type_name(&e.owner).ok().as_deref() != Some(OWNER) {
        return None;
    }
    Some((|| {
        let invalid_signature =
            || Error::Unsupported(format!("AppContext signature {} {:?}", e.name, e.signature));
        if !e.owner.generic_args.is_empty()
            || e.signature.has_this
            || e.signature.explicit_this
            || e.signature.calling_convention != 0
            || e.signature.sentinel.is_some()
            || e.signature.generic_arity != 0
            || !e.method_args.is_empty()
            || args.len() != e.signature.params.len()
        {
            return Err(invalid_signature().into());
        }
        let p = &e.signature.params;
        let r = &e.signature.return_type;
        let valid = match e.name.as_str() {
            "get_BaseDirectory" | "get_TargetFrameworkName" => {
                p.is_empty() && r == &TypeSig::String
            }
            "GetData" => p == &[TypeSig::String] && r == &TypeSig::Object,
            "SetData" => p == &[TypeSig::String, TypeSig::Object] && r == &TypeSig::Void,
            "SetSwitch" => p == &[TypeSig::String, TypeSig::Bool] && r == &TypeSig::Void,
            "TryGetSwitch" => {
                p == &[TypeSig::String, TypeSig::ByRef(Box::new(TypeSig::Bool))]
                    && r == &TypeSig::Bool
            }
            _ => false,
        };
        if !valid {
            return Err(invalid_signature().into());
        }
        if e.name == "get_BaseDirectory" {
            return Ok(Some(base_directory(vm)?));
        }
        if e.name == "get_TargetFrameworkName" {
            return Ok(Some(target_framework_name(vm)?));
        }
        let switch = matches!(e.name.as_str(), "SetSwitch" | "TryGetSwitch");
        let parameter = if switch { "switchName" } else { "name" };
        if matches!(args[0], Value::Null) {
            return Err(vm.reflection_instantiation_error(
                "System.ArgumentNullException",
                "Value cannot be null.",
                Some(parameter),
            ));
        }
        let name = vm.string_value(&args[0])?;
        if switch && name.is_empty() {
            return Err(vm.reflection_instantiation_error(
                "System.ArgumentException",
                "The value cannot be an empty string.",
                Some(parameter),
            ));
        }
        if e.name == "GetData" {
            return Ok(Some(get_data(vm, &name)?));
        }
        if e.name == "TryGetSwitch" {
            let value = get_switch(vm, &name)?;
            let Value::ByRef(address) = &args[1] else {
                return Err(invalid("TryGetSwitch output needs an address").into());
            };
            vm.write_byref(address, Value::I32(i32::from(value.unwrap_or(false))))?;
            return Ok(Some(Value::I32(i32::from(value.is_some()))));
        }
        let token = if switch { SWITCHES } else { DATA };
        store(vm, token, args[0].clone(), &name, args[1].clone())?;
        Ok(None)
    })())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn method(
        vm: &mut Runtime,
        name: &str,
        parameters: Vec<TypeSig>,
        returned: TypeSig,
    ) -> ExternalMethod {
        ExternalMethod {
            owner: vm.builtin_type(OWNER),
            name: name.into(),
            signature: MethodSig {
                has_this: false,
                explicit_this: false,
                calling_convention: 0,
                generic_arity: 0,
                params: parameters,
                return_type: returned,
                sentinel: None,
            },
            assembly: usize::MAX,
            method_args: vec![],
            method_token: None,
        }
    }

    #[test]
    fn app_context_rejects_nonexistent_or_malformed_switch_api_before_storage() {
        let mut vm = Runtime::new();
        let name = Value::Object(vm.string("switch").unwrap());
        let output = vm
            .box_for_type(Value::I32(1), &TypeHandle::builtin(2))
            .unwrap();
        let get_switch = method(&mut vm, "GetSwitch", vec![TypeSig::String], TypeSig::Bool);
        let bad_output = method(
            &mut vm,
            "TryGetSwitch",
            vec![TypeSig::String, TypeSig::ByRef(Box::new(TypeSig::I4))],
            TypeSig::Bool,
        );
        let heap = vm.heap.stats();
        let statics = vm.statics.clone();
        assert!(matches!(
            call(&mut vm, &get_switch, std::slice::from_ref(&name)).unwrap(),
            Err(Trap::Error(Error::Unsupported(_)))
        ));
        assert!(matches!(
            call(
                &mut vm,
                &bad_output,
                &[
                    name,
                    Value::ByRef(ManagedByRef::Boxed(output.as_object().unwrap()))
                ]
            )
            .unwrap(),
            Err(Trap::Error(Error::Unsupported(_)))
        ));
        assert_eq!(vm.heap.stats(), heap);
        assert_eq!(vm.statics, statics);
        assert_eq!(
            vm.read_byref(&ManagedByRef::Boxed(output.as_object().unwrap()))
                .unwrap(),
            Value::I32(1)
        );
    }

    #[test]
    fn app_context_data_and_switches_are_rooted_and_isolated_between_domains() {
        let mut domains = [Runtime::new(), Runtime::new()];
        for (index, vm) in domains.iter_mut().enumerate() {
            let name = Value::Object(vm.string("domain-switch").unwrap());
            let text = Value::Object(vm.string("true").unwrap());
            let set_data = method(
                vm,
                "SetData",
                vec![TypeSig::String, TypeSig::Object],
                TypeSig::Void,
            );
            call(vm, &set_data, &[name.clone(), text.clone()])
                .unwrap()
                .unwrap();
            if index == 0 {
                let set_switch = method(
                    vm,
                    "SetSwitch",
                    vec![TypeSig::String, TypeSig::Bool],
                    TypeSig::Void,
                );
                call(vm, &set_switch, &[name, Value::I32(0)])
                    .unwrap()
                    .unwrap();
            }
            vm.transient_roots.clear();
            vm.collect_garbage().unwrap();
            assert!(vm.heap.is_live(text.as_object().unwrap()));
        }
        for (index, vm) in domains.iter_mut().enumerate() {
            let name = Value::Object(vm.string("domain-switch").unwrap());
            let output = vm
                .box_for_type(Value::I32(-1), &TypeHandle::builtin(2))
                .unwrap();
            let get = method(
                vm,
                "TryGetSwitch",
                vec![TypeSig::String, TypeSig::ByRef(Box::new(TypeSig::Bool))],
                TypeSig::Bool,
            );
            let address = ManagedByRef::Boxed(output.as_object().unwrap());
            assert_eq!(
                call(vm, &get, &[name, Value::ByRef(address.clone())])
                    .unwrap()
                    .unwrap(),
                Some(Value::I32(1))
            );
            assert_eq!(vm.read_byref(&address).unwrap(), Value::I32(index as i32));
        }
    }
}

#[cfg(test)]
#[path = "app_context/host_tests.rs"]
mod host_tests;
