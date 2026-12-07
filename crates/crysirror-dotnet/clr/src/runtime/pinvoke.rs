//! Native imports with explicit argument, ownership and ABI contracts.
//!
//! Linux x86-64 has a compiled System V integer/FP/aggregate bridge and fixed
//! reverse-call thunks. The original 64-bit word backend remains available on
//! its existing Unix/Windows x86-64/AArch64 targets. No executable code is
//! generated at runtime. SafeHandle/CriticalHandle, native last-error capture,
//! platform-allocated UTF-8/UTF-16 strings, primitive/record arrays and scoped
//! managed-storage aliases have real conversion and cleanup paths. Unsupported
//! signatures/architectures fail explicitly; see docs/dev25-native-interop.md.

use super::native_library::{self, NativeLibrary};
use super::safe_handles::Family;
use super::*;

mod abi;
mod builders;
mod callbacks;
mod contracts;
mod custom;
#[cfg(all(test, target_os = "linux", target_arch = "x86_64"))]
mod dev26r_tests;
mod fixed;
pub(super) use fixed::inline_descriptor;
mod last_error;
mod layout;
mod marshaling;
mod text_arrays;
use std::collections::HashMap;
use std::ffi::CString;
use std::sync::{Arc, Mutex, OnceLock};

const CHARSET_MASK: u16 = 0x0006;
const CHARSET_UNICODE: u16 = 0x0004;
const CHARSET_AUTO: u16 = 0x0006;
const SET_LAST_ERROR: u16 = 0x0040;
const CALLCONV_MASK: u16 = 0x0700;
const CALLCONV_WINAPI: u16 = 0x0100;
const CALLCONV_CDECL: u16 = 0x0200;
const CALLCONV_STDCALL: u16 = 0x0300;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NativeKind {
    Void,
    Bool32,
    I8,
    U8,
    I16,
    U16,
    I32,
    U32,
    I64,
    F32,
    F64,
    VariantBool,
    Structure,
    NativeInt,
    String,
    Builder,
    Array,
    Handle(Family),
    Delegate,
}

// Native pointees have their real size, alignment and signedness. A Box<usize>
// used for every type loses sign extension on writeback and is endian-sensitive.
#[derive(Debug)]
enum NativeCell {
    I8(Box<i8>),
    U8(Box<u8>),
    I16(Box<i16>),
    U16(Box<u16>),
    I32(Box<i32>),
    U32(Box<u32>),
    I64(Box<i64>),
    F32(Box<f32>),
    F64(Box<f64>),
    NativeInt(Box<isize>),
}
impl NativeCell {
    fn new(value: &Value, kind: NativeKind) -> Result<Self> {
        let word = marshal_word(value, kind)?;
        Ok(match kind {
            NativeKind::I8 => Self::I8(Box::new(word as i8)),
            NativeKind::U8 => Self::U8(Box::new(word as u8)),
            NativeKind::I16 | NativeKind::VariantBool => Self::I16(Box::new(word as i16)),
            NativeKind::U16 => Self::U16(Box::new(word as u16)),
            NativeKind::I32 | NativeKind::Bool32 => Self::I32(Box::new(word as i32)),
            NativeKind::U32 => Self::U32(Box::new(word as u32)),
            NativeKind::I64 => Self::I64(Box::new(word as i64)),
            NativeKind::F32 => Self::F32(Box::new(f32::from_bits(word as u32))),
            NativeKind::F64 => Self::F64(Box::new(f64::from_bits(word as u64))),
            NativeKind::NativeInt => Self::NativeInt(Box::new(word as isize)),
            _ => return Err(invalid("unsupported native byref cell")),
        })
    }
    fn ptr(&mut self) -> usize {
        match self {
            Self::I8(v) => (&mut **v as *mut i8) as usize,
            Self::U8(v) => (&mut **v as *mut u8) as usize,
            Self::I16(v) => (&mut **v as *mut i16) as usize,
            Self::U16(v) => (&mut **v as *mut u16) as usize,
            Self::I32(v) => (&mut **v as *mut i32) as usize,
            Self::U32(v) => (&mut **v as *mut u32) as usize,
            Self::I64(v) => (&mut **v as *mut i64) as usize,
            Self::F32(v) => (&mut **v as *mut f32) as usize,
            Self::F64(v) => (&mut **v as *mut f64) as usize,
            Self::NativeInt(v) => (&mut **v as *mut isize) as usize,
        }
    }
    fn word(&self) -> usize {
        match self {
            Self::I8(v) => **v as isize as usize,
            Self::U8(v) => **v as usize,
            Self::I16(v) => **v as isize as usize,
            Self::U16(v) => **v as usize,
            Self::I32(v) => **v as isize as usize,
            Self::U32(v) => **v as usize,
            Self::I64(v) => **v as usize,
            Self::F32(v) => v.to_bits() as usize,
            Self::F64(v) => v.to_bits() as usize,
            Self::NativeInt(v) => **v as usize,
        }
    }
}

#[derive(Debug)]
struct ByRefSlot {
    reference: ManagedByRef,
    kind: NativeKind,
    cell: NativeCell,
    output: bool,
    boolean: bool,
}

// Cache owned handles for process lifetime: managed domains can retain native
// pointers independently, so per-domain unloading would invalidate them.
static LIBRARIES: OnceLock<Mutex<HashMap<String, Arc<NativeLibrary>>>> = OnceLock::new();

impl Runtime {
    /// Register a deployment-selected native asset without loading it. The
    /// runtime retains an exact file path and never changes process search paths.
    pub fn register_native_library_path(
        &mut self,
        path: impl AsRef<std::path::Path>,
    ) -> Result<()> {
        let path = std::fs::canonicalize(path.as_ref())?;
        if !path.is_file() {
            return Err(Error::Host("native library asset is not a file".into()));
        }
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| Error::Host("native library asset filename is not Unicode".into()))?
            .to_owned();
        let path = path
            .to_str()
            .ok_or_else(|| Error::Host("native library asset path is not Unicode".into()))?
            .to_owned();
        native_library::validate_module_name(&name).map_err(Error::Host)?;
        if let Some(existing) = self.native_import_paths.get(&name) {
            if existing != &path {
                return Err(Error::Host(format!(
                    "conflicting native library asset {name}"
                )));
            }
            return Ok(());
        }
        self.native_import_paths
            .try_reserve(1)
            .map_err(|e| Error::ResourceLimit(e.to_string()))?;
        self.native_import_paths.insert(name, path);
        Ok(())
    }

    pub(super) fn native_import_path(&self, module: &str) -> String {
        if module.is_empty() || module.as_bytes().contains(&0) {
            return module.to_owned();
        }
        if !module.contains('/') && !module.contains('\\') {
            for candidate in
                library_candidates(module, cfg!(windows), cfg!(target_vendor = "apple"))
            {
                if let Some(path) = self.native_import_paths.get(&candidate) {
                    return path.clone();
                }
            }
        }
        module.to_owned()
    }

    pub(super) fn pinvoke_map(&self, e: &ExternalMethod) -> Result<Option<ImplMap>> {
        let Some(token) = e.method_token else {
            return Ok(None);
        };
        if token >> 24 != 6 {
            return Ok(None);
        }
        Ok(self
            .assembly(e.assembly)?
            .impl_maps
            .iter()
            .find(|map| map.member == token)
            .cloned())
    }

    fn native_kind(
        &mut self,
        assembly: usize,
        sig: &TypeSig,
        type_args: &[TypeHandle],
        method_args: &[TypeHandle],
        wide_strings: bool,
    ) -> Result<NativeKind> {
        // resolve_sig erases some modifiers, notably byrefs; reject unsupported
        // shape before resolution so a return-byref cannot become an integer.
        if matches!(
            sig,
            TypeSig::ByRef(_) | TypeSig::Pinned(_) | TypeSig::Modified { .. }
        ) {
            return Err(Error::Unsupported(
                "P/Invoke pointer/byref return or modified signature".into(),
            ));
        }
        if matches!(sig, TypeSig::Ptr(_)) {
            return Ok(NativeKind::NativeInt);
        }
        if matches!(sig, TypeSig::SzArray(_) | TypeSig::Array(_, _)) {
            return Ok(NativeKind::Array);
        }
        let ty = self.resolve_sig(assembly, sig, type_args, method_args)?;
        let storage = self.enum_storage_type(&ty)?.unwrap_or_else(|| ty.clone());
        let name = self.base_type_name(&storage)?;
        Ok(match name.as_str() {
            "System.Void" => NativeKind::Void,
            "System.Boolean" => NativeKind::Bool32,
            "System.SByte" => NativeKind::I8,
            "System.Byte" => NativeKind::U8,
            "System.Int16" => NativeKind::I16,
            "System.UInt16" => NativeKind::U16,
            "System.Char" if wide_strings => NativeKind::U16,
            "System.Char" => {
                return Err(Error::Unsupported(
                    "P/Invoke ANSI char conversion; use CharSet.Unicode".into(),
                ))
            }
            "System.Int32" => NativeKind::I32,
            "System.UInt32" => NativeKind::U32,
            "System.Int64" | "System.UInt64" => NativeKind::I64,
            "System.IntPtr" | "System.UIntPtr" => NativeKind::NativeInt,
            "System.String" if cfg!(windows) && !wide_strings => {
                return Err(Error::Unsupported(
                    "P/Invoke Windows ANSI code-page string conversion; use CharSet.Unicode".into(),
                ))
            }
            "System.String" => NativeKind::String,
            "System.Text.StringBuilder" => NativeKind::Builder,
            "System.Single" => NativeKind::F32,
            "System.Double" => NativeKind::F64,
            _ => match self.native_handle_family(&ty)? {
                Some(kind) => NativeKind::Handle(kind),
                None if self.delegate_type(&ty)? => NativeKind::Delegate,
                None if !ty.is_builtin() && self.is_value_type(&ty)? => NativeKind::Structure,
                None => {
                    return Err(Error::Unsupported(format!(
                        "P/Invoke marshaling for {name}"
                    )))
                }
            },
        })
    }
}

fn marshal_word(value: &Value, kind: NativeKind) -> Result<usize> {
    Ok(match kind {
        NativeKind::Bool32 => usize::from(value.as_i32()? != 0),
        NativeKind::VariantBool => {
            if value.as_i32()? == 0 {
                0
            } else {
                (-1isize) as usize
            }
        }
        NativeKind::F32 => match value {
            Value::F64(value) => (*value as f32).to_bits() as usize,
            _ => value.as_f32()?.to_bits() as usize,
        },
        NativeKind::F64 => match value {
            Value::F32(value) => f64::from(*value).to_bits() as usize,
            _ => value.as_f64()?.to_bits() as usize,
        },
        NativeKind::I8 => value.as_i32()? as i8 as isize as usize,
        NativeKind::U8 => value.as_i32()? as u8 as usize,
        NativeKind::I16 => value.as_i32()? as i16 as isize as usize,
        NativeKind::U16 => value.as_i32()? as u16 as usize,
        NativeKind::I32 => value.as_i32()? as isize as usize,
        NativeKind::U32 => value.as_i32()? as u32 as usize,
        NativeKind::I64 => value.as_i64()? as u64 as usize,
        NativeKind::NativeInt => match value {
            Value::NativeInt(v) => *v as usize,
            Value::Null => 0,
            _ => {
                return Err(invalid(format!(
                    "expected native int, received {}",
                    value.kind()
                )))
            }
        },
        NativeKind::Void
        | NativeKind::String
        | NativeKind::Builder
        | NativeKind::Array
        | NativeKind::Handle(_)
        | NativeKind::Structure
        | NativeKind::Delegate => return Err(invalid("invalid blittable native word kind")),
    })
}

fn unmarshal_word(word: usize, kind: NativeKind) -> Result<Value> {
    Ok(match kind {
        NativeKind::Bool32 => Value::I32(i32::from(word as u32 != 0)),
        NativeKind::VariantBool => Value::I32(i32::from(word as i16 != 0)),
        NativeKind::F32 => Value::F32(f32::from_bits(word as u32)),
        NativeKind::F64 => Value::F64(f64::from_bits(word as u64)),
        NativeKind::I8 => Value::I32(word as i8 as i32),
        NativeKind::U8 => Value::I32(word as u8 as i32),
        NativeKind::I16 => Value::I32(word as i16 as i32),
        NativeKind::U16 => Value::I32(word as u16 as i32),
        NativeKind::I32 | NativeKind::U32 => Value::I32(word as u32 as i32),
        NativeKind::I64 => Value::I64(word as u64 as i64),
        NativeKind::NativeInt => Value::NativeInt(word as isize),
        NativeKind::Void
        | NativeKind::String
        | NativeKind::Builder
        | NativeKind::Array
        | NativeKind::Handle(_)
        | NativeKind::Structure
        | NativeKind::Delegate => return Err(invalid("invalid native return word kind")),
    })
}

pub(super) fn native_symbol(module: &str, symbol: &str) -> Result<usize> {
    // Validate both names before opening anything. Native constructors must not
    // run for a malformed symbol, and Windows must not silently truncate a NUL.
    native_library::validate_module_name(module)
        .map_err(|message| managed("System.DllNotFoundException", &message))?;
    let name = CString::new(symbol).map_err(|_| {
        managed(
            "System.EntryPointNotFoundException",
            "native symbol contains NUL",
        )
    })?;
    if symbol.is_empty() {
        return Err(managed(
            "System.EntryPointNotFoundException",
            "native symbol name is empty",
        ));
    }
    if !native_library::AVAILABLE {
        return Err(Error::Unsupported(
            "native dynamic-library loading is not implemented on this platform".into(),
        ));
    }
    let libraries = LIBRARIES.get_or_init(|| Mutex::new(HashMap::default()));
    let cached = libraries
        .lock()
        .map_err(|_| Error::Host("native library cache is poisoned".into()))?
        .get(module)
        .cloned();
    let library = match cached {
        Some(library) => library,
        None => {
            // Native constructors, destructors and symbol resolvers can reenter
            // a host. None may run while the cache mutex is held.
            let opened = Arc::new(
                open_native_library(module)
                    .map_err(|message| managed("System.DllNotFoundException", &message))?,
            );
            let selected = {
                let mut cache = libraries
                    .lock()
                    .map_err(|_| Error::Host("native library cache is poisoned".into()))?;
                cache
                    .entry(module.to_owned())
                    .or_insert_with(|| opened.clone())
                    .clone()
            };
            // A concurrent winner may already be cached. Drop this extra loader
            // reference only after releasing the lock; selected stays alive.
            selected
        }
    };
    library
        .symbol(&name)
        .map_err(|message| managed("System.EntryPointNotFoundException", &message))
}

pub(super) fn open_native_library(module: &str) -> std::result::Result<NativeLibrary, String> {
    if module == "__Internal" {
        return NativeLibrary::current_process();
    }
    let mut last = None;
    for candidate in library_candidates(module, cfg!(windows), cfg!(target_vendor = "apple")) {
        match NativeLibrary::open(&candidate) {
            Ok(library) => return Ok(library),
            Err(message) => last = Some(message),
        }
    }
    Err(last.unwrap_or_else(|| format!("native library '{module}' was not found")))
}

pub(super) fn library_candidates(module: &str, windows: bool, apple: bool) -> Vec<String> {
    let mut result = vec![module.to_owned()];
    // An explicit path is not a request to search unrelated names or locations.
    if module.contains('/') || module.contains('\\') {
        return result;
    }
    if windows {
        if !module.to_ascii_lowercase().ends_with(".dll") {
            result.push(format!("{module}.dll"));
        }
        return result;
    }
    let suffix = if apple { ".dylib" } else { ".so" };
    let stem = module
        .strip_suffix(".dll")
        .or_else(|| module.strip_suffix(suffix))
        .unwrap_or(module);
    if !module.ends_with(suffix) {
        result.push(format!("{module}{suffix}"));
    }
    if !stem.starts_with("lib") {
        result.push(format!("lib{stem}{suffix}"));
    }
    result.dedup();
    result
}

/// Invoke a function using the integer/pointer portion of the platform C ABI.
/// This bridge is gated to 64-bit x86-64/AArch64 Unix and Windows ABIs;
/// arbitrary pointer widths or architectures must not opt in by word size alone.
/// On these ABIs, narrow integer arguments occupy integer register slots and
/// the callee consumes the declared low bits. We explicitly reject floating-point and aggregate
/// signatures before reaching this helper.
unsafe fn invoke_word_abi(symbol: usize, args: &[usize], void_return: bool) -> Result<usize> { unsafe {
    let value = match (void_return, args) {
        (false, []) => {
            let f: unsafe extern "C" fn() -> usize = std::mem::transmute(symbol);
            f()
        }
        (false, [a]) => {
            let f: unsafe extern "C" fn(usize) -> usize = std::mem::transmute(symbol);
            f(*a)
        }
        (false, [a, b]) => {
            let f: unsafe extern "C" fn(usize, usize) -> usize = std::mem::transmute(symbol);
            f(*a, *b)
        }
        (false, [a, b, c]) => {
            let f: unsafe extern "C" fn(usize, usize, usize) -> usize = std::mem::transmute(symbol);
            f(*a, *b, *c)
        }
        (false, [a, b, c, d]) => {
            let f: unsafe extern "C" fn(usize, usize, usize, usize) -> usize =
                std::mem::transmute(symbol);
            f(*a, *b, *c, *d)
        }
        (false, [a, b, c, d, e]) => {
            let f: unsafe extern "C" fn(usize, usize, usize, usize, usize) -> usize =
                std::mem::transmute(symbol);
            f(*a, *b, *c, *d, *e)
        }
        (false, [a, b, c, d, e, f0]) => {
            let f: unsafe extern "C" fn(usize, usize, usize, usize, usize, usize) -> usize =
                std::mem::transmute(symbol);
            f(*a, *b, *c, *d, *e, *f0)
        }
        (false, [a, b, c, d, e, f0, g]) => {
            let f: unsafe extern "C" fn(usize, usize, usize, usize, usize, usize, usize) -> usize =
                std::mem::transmute(symbol);
            f(*a, *b, *c, *d, *e, *f0, *g)
        }
        (false, [a, b, c, d, e, f0, g, h]) => {
            let f: unsafe extern "C" fn(
                usize,
                usize,
                usize,
                usize,
                usize,
                usize,
                usize,
                usize,
            ) -> usize = std::mem::transmute(symbol);
            f(*a, *b, *c, *d, *e, *f0, *g, *h)
        }
        (true, []) => {
            let f: unsafe extern "C" fn() = std::mem::transmute(symbol);
            f();
            0
        }
        (true, [a]) => {
            let f: unsafe extern "C" fn(usize) = std::mem::transmute(symbol);
            f(*a);
            0
        }
        (true, [a, b]) => {
            let f: unsafe extern "C" fn(usize, usize) = std::mem::transmute(symbol);
            f(*a, *b);
            0
        }
        (true, [a, b, c]) => {
            let f: unsafe extern "C" fn(usize, usize, usize) = std::mem::transmute(symbol);
            f(*a, *b, *c);
            0
        }
        (true, [a, b, c, d]) => {
            let f: unsafe extern "C" fn(usize, usize, usize, usize) = std::mem::transmute(symbol);
            f(*a, *b, *c, *d);
            0
        }
        (true, [a, b, c, d, e]) => {
            let f: unsafe extern "C" fn(usize, usize, usize, usize, usize) =
                std::mem::transmute(symbol);
            f(*a, *b, *c, *d, *e);
            0
        }
        (true, [a, b, c, d, e, f0]) => {
            let f: unsafe extern "C" fn(usize, usize, usize, usize, usize, usize) =
                std::mem::transmute(symbol);
            f(*a, *b, *c, *d, *e, *f0);
            0
        }
        (true, [a, b, c, d, e, f0, g]) => {
            let f: unsafe extern "C" fn(usize, usize, usize, usize, usize, usize, usize) =
                std::mem::transmute(symbol);
            f(*a, *b, *c, *d, *e, *f0, *g);
            0
        }
        (true, [a, b, c, d, e, f0, g, h]) => {
            let f: unsafe extern "C" fn(usize, usize, usize, usize, usize, usize, usize, usize) =
                std::mem::transmute(symbol);
            f(*a, *b, *c, *d, *e, *f0, *g, *h);
            0
        }
        _ => {
            return Err(Error::Unsupported(
                "native call has too many arguments".into(),
            ))
        }
    };
    Ok(value)
}}

#[cfg(all(
    test,
    target_os = "linux",
    target_env = "gnu",
    target_pointer_width = "64",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
mod tests {
    use super::*;

    fn ext(params: Vec<TypeSig>, result: TypeSig) -> ExternalMethod {
        ExternalMethod {
            owner: TypeHandle::builtin(28),
            name: "native".into(),
            signature: MethodSig {
                has_this: false,
                explicit_this: false,
                generic_arity: 0,
                params,
                return_type: result,
                calling_convention: 0,
                sentinel: None,
            },
            assembly: 0,
            method_args: vec![],
            method_token: None,
        }
    }

    fn map(name: &str) -> ImplMap {
        ImplMap {
            flags: CALLCONV_CDECL,
            member: 0,
            import_name: name.into(),
            module_name: "libc.so.6".into(),
        }
    }

    #[test]
    fn calls_integer_native_function() {
        let mut runtime = Runtime::new();
        let result = runtime
            .call_pinvoke(
                &ext(vec![TypeSig::I4], TypeSig::I4),
                &map("abs"),
                &[Value::I32(-17)],
            )
            .unwrap();
        assert_eq!(result, Some(Value::I32(17)));
    }

    #[test]
    fn marshals_utf8_input_string() {
        let mut runtime = Runtime::new();
        let text = Value::Object(runtime.string("héllo").unwrap());
        let result = runtime
            .call_pinvoke(
                &ext(vec![TypeSig::String], TypeSig::U),
                &map("strlen"),
                &[text],
            )
            .unwrap();
        assert_eq!(
            result,
            Some(Value::NativeInt("héllo".as_bytes().len() as isize))
        );
    }

    #[test]
    fn writes_back_integral_byref() {
        let mut runtime = Runtime::new();
        // libc time(time_t*) returns the same time_t it writes through the pointer.
        // Use ordinary managed array storage, without inventing a writable
        // builtin static field or requiring an interpreter frame.
        let element_type = runtime.builtin_type("System.Int64");
        let array = runtime
            .heap
            .allocate(ObjectData::Array {
                element_type,
                lengths: vec![1],
                lower_bounds: vec![0],
                elements: vec![Value::I64(0)],
            })
            .unwrap();
        let reference = ManagedByRef::ArrayElement { array, index: 0 };
        let result = runtime
            .call_pinvoke(
                &ext(vec![TypeSig::ByRef(Box::new(TypeSig::I8))], TypeSig::I8),
                &map("time"),
                &[Value::ByRef(reference.clone())],
            )
            .unwrap()
            .unwrap();
        let value = runtime.read_byref(&reference).unwrap();
        assert_eq!(value, result);
        assert!(value.as_i64().unwrap() > 0);
    }
}

#[cfg(test)]
mod platform_tests {
    use super::*;

    #[cfg(not(all(
        target_pointer_width = "64",
        any(target_arch = "x86_64", target_arch = "aarch64"),
        any(unix, windows)
    )))]
    #[test]
    fn unsupported_native_abi_refuses_a_valid_import_before_loading() {
        assert!(!crate::platform::supports_integer_pinvoke());
        let mut runtime = Runtime::new();
        let assembly = runtime
            .load_assembly(include_bytes!("../../tests/fixtures/NativeInterop.dll"))
            .unwrap();
        let error = runtime
            .invoke_static(assembly, "NativeInterop.Cases", "TypedRefOut", &[])
            .unwrap_err();
        assert!(
            matches!(error, Error::Unsupported(ref message) if message.contains("typed native-call backend")),
            "{error:?}"
        );
    }

    #[test]
    fn library_names_follow_the_target_family_and_preserve_paths() {
        assert_eq!(
            library_candidates("sample", true, false),
            ["sample", "sample.dll"]
        );
        assert_eq!(
            library_candidates("sample.DLL", true, false),
            ["sample.DLL"]
        );
        assert_eq!(
            library_candidates("sample", false, true),
            ["sample", "sample.dylib", "libsample.dylib"]
        );
        assert_eq!(
            library_candidates("sample", false, false),
            ["sample", "sample.so", "libsample.so"]
        );
        for path in ["/private/sample", "./sample", "C:\\native\\sample"] {
            assert_eq!(library_candidates(path, true, false), [path]);
            assert_eq!(library_candidates(path, false, true), [path]);
        }
    }

    #[test]
    fn malformed_symbol_fails_before_loading_missing_library() {
        for symbol in ["", "function\0different"] {
            let error =
                native_symbol("unity_clr_module_that_does_not_exist_8b65d4", symbol).unwrap_err();
            assert!(
                matches!(error, Error::Managed { ref type_name, .. } if type_name == "System.EntryPointNotFoundException"),
                "{error:?}"
            );
        }
        for module in ["", "some_library\0.dll"] {
            let error = native_symbol(module, "function").unwrap_err();
            assert!(
                matches!(error, Error::Managed { ref type_name, .. } if type_name == "System.DllNotFoundException"),
                "{error:?}"
            );
        }
    }
}
