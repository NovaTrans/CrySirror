// SPDX-License-Identifier: MPL-2.0
//! Rust implementations of guest DLL exports. A component is resolved by the
//! assembly's ImplMap (module and entry point), independently of its C# wrapper.
use super::*;

#[derive(Clone, Copy)]
pub enum I32Export {
    Nullary(fn() -> i32),
    Unary(fn(i32) -> i32),
    Binary(fn(i32, i32) -> i32),
}

impl I32Export {
    fn arity(self) -> usize {
        match self {
            Self::Nullary(_) => 0,
            Self::Unary(_) => 1,
            Self::Binary(_) => 2,
        }
    }

    fn call(self, args: &[Value]) -> Result<Option<Value>> {
        if args.len() != self.arity() {
            return Err(invalid("native component argument count"));
        }
        Ok(Some(Value::I32(match self {
            Self::Nullary(f) => f(),
            Self::Unary(f) => f(args[0].as_i32()?),
            Self::Binary(f) => f(args[0].as_i32()?, args[1].as_i32()?),
        })))
    }
}

pub struct NativeComponent {
    /// Bare library name, with or without the Windows DLL suffix.
    pub library: &'static str,
    /// Symbol names are case-sensitive. Signed 32-bit enums share the i32 ABI.
    pub exports: &'static [(&'static str, I32Export)],
}

// The Windows plugin snapshots SYSTEM_INFO.dwNumberOfProcessors during
// initialization, with a minimum of one. Win64 reports one processor group.
fn max_system_concurrency() -> i32 {
    static COUNT: std::sync::OnceLock<i32> = std::sync::OnceLock::new();
    *COUNT
        .get_or_init(|| std::thread::available_parallelism().map_or(1, |n| n.get().min(64) as i32))
}

pub static ONI_SYSTEM: NativeComponent = NativeComponent {
    library: "libOni",
    exports: &[(
        "GetMaxSystemConcurrency",
        I32Export::Nullary(max_system_concurrency),
    )],
};

const GROUP_MASK: i32 = 0x00ff_ffff;
/// libOni particle phases pack the group into 24 bits. MakePhase ORs the entire
/// flags operand, including any low bits passed by the caller.
pub static ONI_PARTICLE_PHASES: NativeComponent = NativeComponent {
    library: "libOni",
    exports: &[
        (
            "MakePhase",
            I32Export::Binary(|group, flags| (group & GROUP_MASK) | flags),
        ),
        (
            "GetGroupFromPhase",
            I32Export::Unary(|phase| phase & GROUP_MASK),
        ),
        (
            "GetFlagsFromPhase",
            I32Export::Unary(|phase| phase & !GROUP_MASK),
        ),
    ],
};

fn library_name(name: &str) -> Option<&str> {
    if name.is_empty()
        || !name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'-'))
    {
        return None;
    }
    let stem = if name.len() > 4 && name[name.len() - 4..].eq_ignore_ascii_case(".dll") {
        &name[..name.len() - 4]
    } else {
        name
    };
    (!stem.starts_with('.')).then_some(stem)
}

impl Runtime {
    /// Register a component for this CLR domain. Duplicate export names are
    /// rejected before changing any binding in the domain.
    pub fn register_native_component(&mut self, component: &'static NativeComponent) -> Result<()> {
        library_name(component.library).ok_or_else(|| invalid("invalid component library name"))?;
        for (idx, &(symbol, _)) in component.exports.iter().enumerate() {
            if symbol.is_empty()
                || component.exports[..idx].iter().any(|(s, _)| *s == symbol)
                || self.native_export(component.library, symbol).is_some()
            {
                return Err(invalid("empty or duplicate native component export"));
            }
        }
        self.native_components.push(component);
        Ok(())
    }

    /// Bind a DLL export to a host implementation with full domain access,
    /// for imports whose ABI passes references, handles or strings. The
    /// callback receives the managed arguments as the P/Invoke declares them
    /// (byrefs for `ref`/`out`), and its result is the declared return.
    pub fn bind_native_export(
        &mut self,
        library: &str,
        symbol: &str,
        callback: impl Fn(&mut Runtime, &[Value]) -> Result<Option<Value>> + Send + Sync + 'static,
    ) -> Result<()> {
        let stem = library_name(library).ok_or_else(|| invalid("invalid native export library name"))?;
        if symbol.is_empty() || self.native_export(library, symbol).is_some() {
            return Err(invalid("empty or duplicate native export"));
        }
        self.host_exports.insert((stem.to_ascii_lowercase(), symbol.to_owned()), Arc::new(callback));
        Ok(())
    }

    pub(super) fn host_export(&self, library: &str, symbol: &str) -> Option<HostCallback> {
        let stem = library_name(library)?.to_ascii_lowercase();
        self.host_exports.get(&(stem, symbol.to_owned())).cloned()
    }

    fn native_export(&self, library: &str, symbol: &str) -> Option<I32Export> {
        let name = library_name(library)?;
        self.native_components
            .iter()
            .filter(|c| library_name(c.library).is_some_and(|s| s.eq_ignore_ascii_case(name)))
            .flat_map(|c| c.exports)
            .find_map(|&(s, f)| (s == symbol).then_some(f))
    }

    /// Link a validated scalar P/Invoke to this domain's registered implementation.
    pub fn bind_component_i32(
        &mut self,
        library: &str,
        symbol: &str,
        arity: usize,
    ) -> Result<MethodHandle> {
        let export = self.native_export(library, symbol).ok_or_else(|| {
            Error::Unsupported(format!("unregistered native component {library}!{symbol}"))
        })?;
        if export.arity() != arity {
            return Err(invalid("native component export signature mismatch"));
        }
        self.define_scalar_callback(
            arity,
            true,
            std::sync::Arc::new(move |_, args| export.call(args)),
        )
    }

    pub(super) fn call_component(
        &mut self,
        method: &ExternalMethod,
        map: &ImplMap,
        args: &[Value],
    ) -> Result<Option<Value>> {
        let Some(export) = self.native_export(&map.module_name, &map.import_name) else {
            return Ok(None);
        };
        let sig = &method.signature;
        let unsupported = || {
            Error::Unsupported(format!(
                "native component ABI {}!{}",
                map.module_name, map.import_name
            ))
        };
        let arity = export.arity();
        if sig.has_this
            || sig.explicit_this
            || sig.calling_convention != 0
            || sig.generic_arity != 0
            || sig.sentinel.is_some()
            || !method.method_args.is_empty()
            || !method.owner.generic_args.is_empty()
            || sig.return_type != TypeSig::I4
            || sig.params.len() != arity
            || args.len() != arity
            || !matches!(map.flags & !1, 0x0100 | 0x0200 | 0x0300)
        {
            return Err(unsupported());
        }
        let asm = self.assembly(method.assembly)?;
        if asm.params.iter().any(|p| {
            p.method == map.member
                && (p.flags & 0x2000 != 0 || asm.field_marshals.iter().any(|m| m.parent == p.token))
        }) {
            return Err(unsupported());
        }
        for param in &sig.params {
            match param {
                TypeSig::I4 => (),
                TypeSig::ValueType(token) => {
                    let ty = self.resolve_type(method.assembly, *token, &[], &[])?;
                    if self.enum_storage_type(&ty)? != Some(TypeHandle::builtin(8)) {
                        return Err(unsupported());
                    }
                }
                _ => return Err(unsupported()),
            }
        }
        export.call(args)
    }
}
