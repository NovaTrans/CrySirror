//! Bounded Int32 CIL produced by a host translator. Definitions live
//! with this domain, outside guest assembly binding and AppDomain enumeration.
use super::*;

pub(super) const ASSEMBLY: usize = usize::MAX - 1;
const OWNER: u32 = 0x0200_0001;
const MAX_METHODS: usize = 8192;
const MAX_FIELDS: usize = 65536;
const MAX_BODY: usize = 64 * 1024;
const MAX_DOMAIN_BYTES: usize = 16 * 1024 * 1024;

#[derive(Default)]
pub(super) struct Storage {
    pub(super) image: Option<std::sync::Arc<Assembly>>,
    pub(super) bytes: usize,
    pub(super) intrinsics: HashMap<u32, HostCallback>,
}

fn new_image() -> std::sync::Arc<Assembly> {
    let mut image = Assembly::empty_metadata();
    image.name = "CrySirror.ScalarIL".into();
    image.cli_flags = 1; // IL only
    image.types.push(TypeDef {
        token: OWNER,
        flags: 0x0010_0180, // BeforeFieldInit | Abstract | Sealed
        namespace: "CrySirror".into(),
        name: "ScalarMethods".into(),
        extends: None,
        fields: Vec::new(),
        methods: Vec::new(),
        interfaces: Vec::new(),
    });
    std::sync::Arc::new(image)
}

fn merge_depth(depths: &mut [Option<u16>], offset: usize, depth: u16) -> Result<()> {
    let slot = depths
        .get_mut(offset)
        .ok_or_else(|| invalid("scalar IL control flow falls outside body"))?;
    if slot.is_some_and(|previous| previous != depth) {
        return Err(invalid(format!("inconsistent scalar IL stack at {offset}")));
    }
    *slot = Some(depth);
    Ok(())
}

fn validate(
    args: usize,
    returns_value: bool,
    max_stack: u16,
    code: &[u8],
    image: Option<&Assembly>,
    locals: u8,
) -> Result<()> {
    if args > 32 || max_stack > 1024 || code.len() > MAX_BODY {
        return Err(Error::ResourceLimit(
            "scalar IL signature or body exceeds limit".into(),
        ));
    }
    // All edges go forward, so instruction order is also topological order.
    // Each processed offset has received every possible incoming stack depth.
    let mut depths = vec![None; code.len()];
    merge_depth(&mut depths, 0, 0)?;
    let mut pc = 0;
    while pc < code.len() {
        let offset = pc;
        let depth = depths[pc].ok_or_else(|| invalid(format!("unreachable scalar IL at {pc}")))?;
        let op = code[pc];
        pc += 1;
        let operand_len = match op {
            0x0e | 0x11 | 0x13 | 0x1f => 1,
            0x20 | 0x28 | 0x3b..=0x44 | 0x7e | 0x80 => 4,
            _ => 0,
        };
        let end = pc + operand_len;
        let operands = code
            .get(pc..end)
            .ok_or_else(|| invalid("truncated scalar IL operand"))?;
        if depths[pc..end].iter().any(Option::is_some) {
            return Err(invalid("scalar IL branch lands inside an instruction"));
        }
        pc = end;
        let (pops, pushes) = match op {
            0x02..=0x05 => {
                if usize::from(op - 2) >= args {
                    return Err(invalid(format!("invalid scalar IL argument at {offset}")));
                }
                (0, 1)
            }
            0x0e => {
                if usize::from(operands[0]) >= args {
                    return Err(invalid("scalar IL argument index outside method"));
                }
                (0, 1)
            }
            0x11 | 0x13 => {
                if operands[0] >= locals {
                    return Err(invalid("scalar IL local index outside method"));
                }
                if op == 0x11 { (0, 1) } else { (1, 0) }
            }
            0x28 => {
                let token =
                    u32::from_le_bytes(operands.try_into().expect("four-byte method token"));
                let def = image.and_then(|a| a.method(token).ok()).ok_or_else(|| {
                    invalid(format!("unpublished scalar IL call target {token:#x}"))
                })?;
                (
                    def.signature.params.len() as u16,
                    u16::from(!def.signature.return_type.is_void()),
                )
            }
            0x15..=0x20 => (0, 1),
            0x58..=0x5a | 0x5f..=0x61 => (2, 1),
            0x7e | 0x80 => {
                let token =
                    u32::from_le_bytes(operands.try_into().expect("four-byte field operand"));
                let fields = image.map_or(0, |a| a.fields.len());
                if token >> 24 != 4 || !(1..=fields).contains(&((token & 0x00ff_ffff) as usize)) {
                    return Err(invalid(format!(
                        "unknown scalar IL image byte 0x{token:08x}"
                    )));
                }
                if op == 0x7e { (0, 1) } else { (1, 0) }
            }
            0x3b..=0x44 => (2, 0),
            0x2a if depth == u16::from(returns_value) => continue,
            0x2a => return Err(invalid("invalid scalar IL return stack")),
            _ => {
                return Err(Error::Unsupported(format!(
                    "scalar IL opcode 0x{op:02x} at {offset}"
                )));
            }
        };
        let next_depth = depth
            .checked_sub(pops)
            .ok_or_else(|| invalid(format!("scalar IL stack underflow at {offset}")))?
            + pushes;
        if next_depth > max_stack {
            return Err(invalid("scalar IL exceeds its declared max stack"));
        }
        if matches!(op, 0x3b..=0x44) {
            let rel = i32::from_le_bytes(operands.try_into().expect("four-byte branch operand"));
            let forward =
                usize::try_from(rel).map_err(|_| invalid("scalar IL requires forward branches"))?;
            let target = pc
                .checked_add(forward)
                .ok_or_else(|| invalid("scalar IL branch overflow"))?;
            merge_depth(&mut depths, target, next_depth)?;
        }
        merge_depth(&mut depths, pc, next_depth)?;
    }
    Ok(())
}

impl Runtime {
    /// Publish a no-argument runtime operation that only translated scalar
    /// methods in this domain can reference. Resolve it by private MethodDef
    /// identity so a similarly named user assembly cannot override it.
    pub fn define_scalar_action(
        &mut self,
        action: impl Fn() -> Result<()> + Send + Sync + 'static,
    ) -> Result<MethodHandle> {
        self.define_scalar_runtime_action(move |_| action())
    }

    /// A translated runtime helper can invoke managed code in the calling
    /// domain, preserving its instruction budget and exception boundary.
    pub fn define_scalar_runtime_action(
        &mut self,
        action: impl Fn(&mut Runtime) -> Result<()> + Send + Sync + 'static,
    ) -> Result<MethodHandle> {
        self.define_scalar_callback(
            0,
            false,
            Arc::new(move |vm, _| {
                action(vm)?;
                Ok(None)
            }),
        )
    }

    /// Produce one domain-local I4 result. Translators must preserve any
    /// stronger result type, such as an opaque object reference, at the call site.
    pub fn define_scalar_factory(
        &mut self,
        action: impl Fn(&mut Runtime) -> Result<i32> + Send + Sync + 'static,
    ) -> Result<MethodHandle> {
        self.define_scalar_callback(
            0,
            true,
            Arc::new(move |vm, _| Ok(Some(Value::I32(action(vm)?)))),
        )
    }

    pub fn define_scalar_callback(
        &mut self,
        args: usize,
        returns: bool,
        callback: HostCallback,
    ) -> Result<MethodHandle> {
        self.scalar_il
            .intrinsics
            .try_reserve(1)
            .map_err(|e| Error::ResourceLimit(e.to_string()))?;
        let (depth, body) = if returns {
            (1, vec![0x16, 0x2a])
        } else {
            (0, vec![0x2a])
        };
        let method = self.define_scalar_il(args, returns, depth, body)?;
        let def = std::sync::Arc::make_mut(self
            .scalar_il
            .image
            .as_mut()
            .expect("registered scalar image"))
            .methods
            .last_mut()
            .expect("registered scalar action");
        def.impl_flags = 0x1000; // InternalCall
        def.body = None;
        self.scalar_il.intrinsics.insert(method.token, callback);
        self.prepared_calls.remove(&method);
        Ok(method)
    }

    /// Release this domain while a translated initializer is running on
    /// another managed thread. Callers recheck their predicate on wakeup.
    pub fn wait_for_scalar_action(&mut self) -> Result<()> {
        self.thread_park(None)
    }

    pub fn notify_scalar_waiters(&self) {
        self.thread_notify();
    }

    /// Register mutable byte storage for one translated image location. Tokens
    /// are local to this domain. A subsequent definition always gets a new cell.
    pub fn define_image_byte(&mut self, initial: u8) -> Result<u32> {
        self.define_scalar_storage(TypeSig::U1, Constant::U1(initial), i32::from(initial))
    }

    /// Allocate a distinct zero-initialized 32-bit field in this translation domain.
    pub fn define_scalar_field(&mut self) -> Result<u32> {
        self.define_scalar_storage(TypeSig::I4, Constant::I4(0), 0)
    }

    fn define_scalar_storage(
        &mut self,
        ty: TypeSig,
        constant: Constant,
        initial: i32,
    ) -> Result<u32> {
        let count = self
            .scalar_il
            .image
            .as_ref()
            .map_or(0, |image| image.fields.len());
        if count >= MAX_FIELDS {
            return Err(Error::ResourceLimit("scalar IL field limit".into()));
        }
        let charge = std::mem::size_of::<FieldDef>()
            + std::mem::size_of::<FieldHandle>()
            + std::mem::size_of::<Value>()
            + 64;
        let total = self.scalar_il.bytes + charge;
        if total > MAX_DOMAIN_BYTES {
            return Err(Error::ResourceLimit("scalar IL domain size limit".into()));
        }
        self.check_scalar_metadata(charge, total)?;
        self.statics
            .try_reserve(1)
            .map_err(|e| Error::ResourceLimit(e.to_string()))?;
        let token = 0x0400_0001 + count as u32;
        let field = FieldDef {
            token,
            owner: OWNER,
            flags: 0x0011,
            name: format!("Field{}", count + 1),
            ty,
            constant: Some(constant),
            rva: None,
        };
        let image = std::sync::Arc::make_mut(self.scalar_il.image.get_or_insert_with(new_image));
        image
            .fields
            .try_reserve(1)
            .map_err(|e| Error::ResourceLimit(e.to_string()))?;
        image.types[0]
            .fields
            .try_reserve(1)
            .map_err(|e| Error::ResourceLimit(e.to_string()))?;
        image.fields.push(field);
        image.types[0].fields.push(token);
        // Also initialize the cell when the synthetic type was already initialized.
        let handle = FieldHandle::new(ASSEMBLY, token, TypeHandle::new(ASSEMBLY, OWNER));
        self.statics.insert(handle, Value::I32(initial));
        self.scalar_il.bytes = total;
        self.commit_scalar_metadata(charge);
        Ok(token)
    }

    /// Define a domain-local static method for execution with [`Runtime::invoke`].
    /// Accepts up to 32 Int32 arguments, and returns void or Int32. Supported
    /// instructions are ldarg.0–3, ldarg.s, ldc.i4 (including short forms), add, sub,
    /// mul, and, or, xor, forward integer comparisons, ldsfld/stsfld (registered image
    /// bytes only), calls to published scalar methods, and ret.
    pub fn define_scalar_il(
        &mut self,
        arg_count: usize,
        returns_value: bool,
        max_stack: u16,
        code: Vec<u8>,
    ) -> Result<MethodHandle> {
        self.define_scalar_il_with_locals(arg_count, returns_value, max_stack, 0, code)
    }

    /// Register a generated scalar method with zero-initialized I4 temporaries.
    /// A call can reference only a previously published method in this image.
    pub fn define_scalar_il_with_locals(
        &mut self,
        arg_count: usize,
        returns_value: bool,
        max_stack: u16,
        locals: u8,
        code: Vec<u8>,
    ) -> Result<MethodHandle> {
        validate(
            arg_count,
            returns_value,
            max_stack,
            &code,
            self.scalar_il.image.as_deref(),
            locals,
        )?;
        let old_len = self
            .scalar_il
            .image
            .as_ref()
            .map_or(0, |image| image.methods.len());
        if old_len >= MAX_METHODS {
            return Err(Error::ResourceLimit("scalar IL method limit".into()));
        }
        // Account for both the retained definition and the interpreter body cache.
        let charge = code.len() * 2
            + std::mem::size_of::<MethodDef>()
            + (arg_count + usize::from(locals)) * std::mem::size_of::<TypeSig>()
            + 64;
        let total = self.scalar_il.bytes + charge;
        if total > MAX_DOMAIN_BYTES {
            return Err(Error::ResourceLimit("scalar IL domain size limit".into()));
        }
        self.check_scalar_metadata(charge, total)?;
        let token = 0x0600_0001 + old_len as u32;
        let definition = MethodDef {
            token,
            owner: OWNER,
            flags: 0x0011,
            impl_flags: 0,
            name: format!("Method{}", old_len + 1),
            signature: MethodSig {
                has_this: false,
                explicit_this: false,
                generic_arity: 0,
                calling_convention: 0,
                sentinel: None,
                params: vec![TypeSig::I4; arg_count],
                return_type: if returns_value {
                    TypeSig::I4
                } else {
                    TypeSig::Void
                },
            },
            body: Some(MethodBody {
                max_stack,
                init_locals: locals != 0,
                locals: vec![TypeSig::I4; usize::from(locals)],
                code: code.into_boxed_slice().into_vec(),
                exception_clauses: vec![],
            }),
        };
        let image = std::sync::Arc::make_mut(self.scalar_il.image.get_or_insert_with(new_image));
        image
            .methods
            .try_reserve(1)
            .map_err(|e| Error::ResourceLimit(e.to_string()))?;
        image.types[0]
            .methods
            .try_reserve(1)
            .map_err(|e| Error::ResourceLimit(e.to_string()))?;
        image.methods.push(definition);
        image.types[0].methods.push(token);
        self.scalar_il.bytes = total;
        self.commit_scalar_metadata(charge);
        Ok(MethodHandle::new(ASSEMBLY, token))
    }
}
