//! The environment seen by a hosted game: no host variables, user or machine
//! identity; directories and the command line come from the host file
//! system. `OperatingSystem` reports the guest platform (Win32NT 10.0).
use super::*;

/// The scoped game file system exposes a Win32 guest; standalone calls use
/// the platform of the CLR process.
pub(super) fn newline(vm: &Runtime) -> &'static str {
    if vm.has_host_file_system() || cfg!(windows) { "\r\n" } else { "\n" }
}

const PLATFORM: u32 = 0xfbd0_0001;
const VERSION: u32 = 0xfbd0_0002;

fn field(ty: &TypeHandle, token: u32) -> FieldHandle {
    FieldHandle::new(usize::MAX, token, ty.clone())
}

pub(crate) fn call(vm: &mut Runtime, e: &ExternalMethod, args: &[Value]) -> Option<VmResult<Option<Value>>> {
    let owner = vm.base_type_name(&e.owner).ok()?;
    match owner.as_str() {
        "System.Environment" if e.name == "get_NewLine" && args.is_empty()
            && !e.signature.has_this && e.signature.generic_arity == 0
            && !e.signature.explicit_this && e.signature.sentinel.is_none()
            && e.signature.return_type == TypeSig::String => Some(string(vm, newline(vm))),
        "System.Environment" if vm.has_host_file_system() => environment(vm, e, args),
        "System.OperatingSystem" => Some(operating_system(vm, e, args)),
        _ => None,
    }
}

fn string(vm: &mut Runtime, s: &str) -> VmResult<Option<Value>> {
    Ok(Some(Value::Object(vm.string(s)?)))
}

fn environment(vm: &mut Runtime, e: &ExternalMethod, args: &[Value]) -> Option<VmResult<Option<Value>>> {
    let host = vm.host_fs.clone()?;
    Some(match (e.name.as_str(), args.len()) {
        ("GetEnvironmentVariable", 1 | 2) => Ok(Some(Value::Null)),
        ("SetEnvironmentVariable", 2 | 3) => Ok(None),
        ("ExpandEnvironmentVariables", 1) => Ok(Some(args[0].clone())),
        ("get_CurrentDirectory", 0) => string(vm, &host.current_dir()),
        ("set_CurrentDirectory", 1) => Ok(None),
        ("GetFolderPath", 1 | 2) => {
            let folder = match args[0].as_i32() {
                Ok(f) => f,
                Err(err) => return Some(Err(err.into())),
            };
            let path = host.special_folder(folder).unwrap_or_default();
            string(vm, &path)
        }
        ("GetCommandLineArgs", 0) => {
            let mut values = Vec::new();
            for a in host.command_line() {
                match vm.string(&a) {
                    Ok(s) => values.push(Value::Object(s)),
                    Err(err) => return Some(Err(err.into())),
                }
            }
            let ty = vm.builtin_type("System.String");
            vm.make_array(ty, values).map(|a| Some(Value::Object(a))).map_err(Into::into)
        }
        ("get_CommandLine", 0) => {
            let line = host.command_line().join(" ");
            string(vm, &line)
        }
        ("get_UserName", 0) => string(vm, "Player"),
        ("get_UserDomainName" | "get_MachineName", 0) => string(vm, "PLAYER"),
        ("get_UserInteractive", 0) => Ok(Some(Value::I32(1))),
        ("get_SystemDirectory", 0) => string(vm, "C:/Windows/System32"),
        ("get_OSVersion", 0) => os_version(vm).map(Some).map_err(Into::into),
        ("get_Version", 0) => core_identity::version_object(vm, [4, 0, 30319, 42000]).map(Some).map_err(Into::into),
        ("get_Is64BitProcess" | "get_Is64BitOperatingSystem", 0) => Ok(Some(Value::I32(1))),
        ("GetLogicalDrives", 0) => {
            let drive = match vm.string("C:\\") {
                Ok(s) => s,
                Err(err) => return Some(Err(err.into())),
            };
            let ty = vm.builtin_type("System.String");
            vm.make_array(ty, vec![Value::Object(drive)]).map(|a| Some(Value::Object(a))).map_err(Into::into)
        }
        _ => return None,
    })
}

fn os_version(vm: &mut Runtime) -> Result<Value> {
    let ty = vm.builtin_type("System.OperatingSystem");
    let version = core_identity::version_object(vm, [10, 0, 19041, 0])?;
    let fields = [(field(&ty, PLATFORM), Value::I32(2)), (field(&ty, VERSION), version)].into_iter().collect();
    let value = Value::Object(vm.heap.allocate(ObjectData::Instance { ty, fields })?);
    Ok(value)
}

fn operating_system(vm: &mut Runtime, e: &ExternalMethod, args: &[Value]) -> VmResult<Option<Value>> {
    let this = args.first().cloned().unwrap_or(Value::Null);
    let get = |vm: &Runtime, token: u32| -> Result<Value> {
        match vm.heap.get(this.as_object()?)? {
            ObjectData::Instance { ty, fields } => fields.get(&field(ty, token)).cloned().ok_or_else(|| Error::InvalidProgram("uninitialized OperatingSystem".into())),
            _ => Err(Error::InvalidProgram("OperatingSystem receiver".into())),
        }
    };
    match (e.name.as_str(), args.len()) {
        (".ctor", 3) => {
            let ty = vm.builtin_type("System.OperatingSystem");
            let object = this.as_object()?;
            if let ObjectData::Instance { fields, .. } = vm.heap.get_mut(object)? {
                fields.insert(field(&ty, PLATFORM), args[1].clone());
                fields.insert(field(&ty, VERSION), args[2].clone());
            }
            Ok(None)
        }
        ("get_Platform", 1) => Ok(Some(get(vm, PLATFORM)?)),
        ("get_Version", 1) => Ok(Some(get(vm, VERSION)?)),
        ("get_ServicePack", 1) => string(vm, ""),
        ("get_VersionString" | "ToString", 1) => {
            let platform = get(vm, PLATFORM)?.as_i32()?;
            let version = get(vm, VERSION)?;
            let v = core_identity::version_text(vm, &version)?;
            let name = match platform {
                2 => "Microsoft Windows NT",
                4 => "Unix",
                6 => "Mac OS X",
                _ => "<unknown>",
            };
            string(vm, &format!("{name} {v}"))
        }
        ("Clone", 1) => Ok(Some(this)),
        _ => Err(Error::Unsupported(format!("OperatingSystem::{}", e.name)).into()),
    }
}
