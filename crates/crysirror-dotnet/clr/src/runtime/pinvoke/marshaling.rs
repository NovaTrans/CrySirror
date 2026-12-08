//! DllImport argument preparation, guaranteed handle publication and cleanup.
//! Validate the complete signature before library constructors can execute.
use super::text_arrays::{ArrayPlan, ArraySlot, OwnedPointer, TextEncoding, TextSlot};
use super::*;
use crate::heap::NativeValueLayout;
use crate::heap::RootedObject;

struct Parameter {
    kind: NativeKind,
    ty: TypeHandle,
    byref: bool,
    input: bool,
    output: bool,
    constructor: Option<MethodHandle>,
    layout: Option<NativeValueLayout>,
    text: Option<TextEncoding>,
    array: Option<ArrayPlan>,
    custom: Option<custom::CustomPlan>,
}

struct StructSlot {
    reference: ManagedByRef,
    ty: TypeHandle,
    layout: NativeValueLayout,
    block: layout::Block,
    output: bool,
    blittable: bool,
}

struct HandleSlot {
    reference: ManagedByRef,
    family: Family,
    input: bool,
    original: isize,
    output: Option<ObjectRef>,
    cell: Box<isize>,
}

struct DelegateSlot {
    reference: ManagedByRef,
    ty: TypeHandle,
    cell: Box<usize>,
    output: bool,
}

impl Runtime {
    fn pinvoke_reservation(
        &self,
        plans: &[Parameter],
        args: &[Value],
        result: Option<&NativeValueLayout>,
    ) -> Result<usize> {
        use crate::resource_limits::{check_limit, checked_add};
        let mut bytes = 0usize;
        let limits = self.resource_limits();
        for (plan, value) in plans.iter().zip(args) {
            let current = if plan.byref && (plan.text.is_some() || plan.array.is_some()) {
                if plan.input {
                    let Value::ByRef(reference) = value else {
                        return Err(invalid("native reference parameter"));
                    };
                    self.read_byref(reference)?
                } else {
                    Value::Null
                }
            } else {
                value.clone()
            };
            let storage = if plan.kind == NativeKind::Builder {
                self.pinvoke_builder_size(&current, plan.text.expect("builder encoding"))?
                    .checked_mul(2).ok_or_else(||invalid("StringBuilder reservation overflow"))?
            } else if let Some(encoding) = plan.text {
                self.native_text_size(&current, encoding)?
                    .checked_mul(2)
                    .ok_or_else(|| invalid("native string reservation overflow"))?
            } else if let Some(array) = &plan.array {
                if matches!(current, Value::Null) {
                    0
                } else {
                    let ObjectData::Array { elements, .. } = self.heap.get(current.as_object()?)?
                    else {
                        return Err(invalid("native array parameter"));
                    };
                    elements
                        .len()
                        .checked_mul(array.layout.size)
                        .ok_or_else(|| invalid("native array reservation overflow"))?
                        .max(1)
                }
            } else if let Some(layout) = &plan.layout {
                layout.size.max(1)
            } else if plan.byref {
                match plan.kind {
                    NativeKind::I8 | NativeKind::U8 => 1,
                    NativeKind::I16 | NativeKind::U16 | NativeKind::VariantBool => 2,
                    NativeKind::I32 | NativeKind::U32 | NativeKind::Bool32 | NativeKind::F32 => 4,
                    _ => 8,
                }
            } else {
                0
            };
            let argument = if !plan.byref {
                plan.layout
                    .as_ref()
                    .map_or(if plan.kind == NativeKind::F32 { 4 } else { 8 }, |layout| {
                        layout.size
                    })
            } else {
                8
            };
            let align = if plan.byref {
                8
            } else {
                plan.layout
                    .as_ref()
                    .map_or(8, |layout| layout.align.max(8).min(16))
            };
            let stack = argument
                .checked_add(7)
                .map(|n| n & !7)
                .and_then(|n| n.checked_add(align - 8))
                .ok_or_else(|| invalid("native stack reservation overflow"))?;
            check_limit(
                "single native marshaling allocation",
                limits.max_native_allocation_bytes,
                storage.max(argument),
            )?;
            // Include owned storage, ABI argument bytes and worst-case outgoing
            // stack preparation, including aggregate alignment gaps. This upper
            // bound stays charged while nested native callbacks are executing.
            for amount in [storage, argument, stack] {
                bytes = checked_add(bytes, amount, "native marshaling")?;
            }
        }
        if let Some(layout) = result {
            check_limit(
                "single native marshaling allocation",
                limits.max_native_allocation_bytes,
                layout.size.max(1),
            )?;
            bytes = checked_add(bytes, layout.size, "native marshaling return")?;
        }
        Ok(bytes)
    }

    fn pinvoke_handle_constructor(
        &mut self,
        ty: &TypeHandle,
        output: bool,
    ) -> VmResult<MethodHandle> {
        if output
            && (ty.is_builtin()
                || self.assembly(ty.assembly)?.type_def(ty.token)?.flags & 0x80 != 0)
        {
            return Err(managed(
                "System.Runtime.InteropServices.MarshalDirectiveException",
                "An abstract SafeHandle or CriticalHandle cannot be an output parameter or return value.",
            ).into());
        }
        // Runtime DllImport accepts a parameterless constructor of any visibility.
        // This is different from the LibraryImport source generator's public rule.
        let ctor = match self.find_method_by_signature(ty, ".ctor", &[]) {
            Ok(ctor) => ctor,
            Err(Error::MissingMethod(message)) => {
                return Err(managed("System.MissingMethodException", &message).into());
            }
            Err(error) => return Err(error.into()),
        };
        let method = self.assembly(ctor.assembly)?.method(ctor.token)?;
        if !method.signature.has_this || !method.signature.return_type.is_void() {
            return Err(managed("System.MissingMethodException", ".ctor()").into());
        }
        Ok(ctor)
    }

    fn pinvoke_new_handle(
        &mut self,
        ty: &TypeHandle,
        ctor: &MethodHandle,
        roots: &mut Vec<RootedObject>,
    ) -> VmResult<ObjectRef> {
        self.ensure_initialized(ty)?;
        let object = self.new_object(ty)?;
        roots.push(self.heap.root(object)?);
        self.invoke_target(
            CallTarget::Managed(ctor.clone()),
            vec![Value::Object(object)],
        )?;
        Ok(object)
    }

    pub(in crate::runtime) fn call_pinvoke(
        &mut self,
        e: &ExternalMethod,
        map: &ImplMap,
        args: &[Value],
    ) -> VmResult<Option<Value>> {
        self.call_native_import(e, map, args, None)
    }

    pub(super) fn call_native_import(
        &mut self,
        e: &ExternalMethod,
        map: &ImplMap,
        args: &[Value],
        direct: Option<usize>,
    ) -> VmResult<Option<Value>> {
        if e.signature.has_this {
            return Err(
                Error::Unsupported("instance P/Invoke methods are not supported".into()).into(),
            );
        }
        if e.signature.sentinel.is_some() || e.signature.calling_convention & 0x0f == 5 {
            return Err(Error::Unsupported("vararg P/Invoke is not supported".into()).into());
        }
        if e.signature.generic_arity != 0 || !e.owner.generic_args.is_empty() {
            return Err(Error::Unsupported("generic P/Invoke is not supported".into()).into());
        }
        if !crate::platform::supports_integer_pinvoke() {
            return Err(Error::Unsupported(
                "P/Invoke word calls require a 64-bit x86-64 or AArch64 Unix/Windows ABI; this target needs a separate typed native-call backend".into(),
            ).into());
        }
        let capture_error = map.flags & SET_LAST_ERROR != 0;
        if capture_error && !last_error::AVAILABLE {
            return Err(Error::Unsupported(
                "P/Invoke SetLastError native error slot on this target".into(),
            )
            .into());
        }
        if map.flags & !(0x0001 | CHARSET_MASK | CALLCONV_MASK | SET_LAST_ERROR) != 0 {
            return Err(Error::Unsupported(format!("P/Invoke flags 0x{:04x}", map.flags)).into());
        }
        match map.flags & CALLCONV_MASK {
            0 | CALLCONV_WINAPI | CALLCONV_CDECL | CALLCONV_STDCALL => {}
            value => {
                return Err(Error::Unsupported(format!(
                    "P/Invoke calling convention 0x{value:04x}"
                ))
                .into())
            }
        }
        if args.len() != e.signature.params.len() {
            return Err(invalid("P/Invoke argument count mismatch").into());
        }
        if args.len() > if abi::TYPED_AVAILABLE { 64 } else { 8 } {
            return Err(Error::Unsupported(
                "P/Invoke exceeds the native backend's argument limit".into(),
            )
            .into());
        }
        let hresult_swap = direct.is_none()
            && e.method_token
                .map(|token| {
                    self.assembly(e.assembly)?
                        .method(token)
                        .map(|m| m.impl_flags & 0x0080 == 0)
                })
                .transpose()?
                .unwrap_or(false);
        let parameters = if let Some(token) = e.method_token {
            let assembly = self.assembly(e.assembly)?;
            let parameters = assembly
                .params
                .iter()
                .filter(|p| p.method == token)
                .cloned()
                .collect::<Vec<_>>();
            parameters
        } else {
            vec![]
        };
        let wide_strings = match map.flags & CHARSET_MASK {
            CHARSET_UNICODE => true,
            CHARSET_AUTO => cfg!(windows),
            _ => false,
        };
        let mut plans = Vec::with_capacity(args.len());
        for (index, signature) in e.signature.params.iter().enumerate() {
            let (inner, byref) = match signature {
                TypeSig::ByRef(inner) => (&**inner, true),
                _ => (signature, false),
            };
            let parameter = parameters
                .iter()
                .find(|p| usize::from(p.sequence) == index + 1);
            let descriptor = parameter.and_then(|p| {
                self.assembly(e.assembly)
                    .ok()?
                    .field_marshals
                    .iter()
                    .find(|m| m.parent == p.token)
                    .map(|m| m.native_type.clone())
            });
            let custom = if descriptor
                .as_ref()
                .is_some_and(|d| d.first() == Some(&0x2c))
            {
                Some(self.native_custom_plan(e, inner, descriptor.as_deref().unwrap())?)
            } else {
                None
            };
            let mut kind = if custom.is_some() {
                NativeKind::NativeInt
            } else {
                self.native_kind(
                    e.assembly,
                    inner,
                    &e.owner.generic_args,
                    &e.method_args,
                    wide_strings || descriptor.is_some(),
                )?
            };
            let text = if matches!(kind, NativeKind::String | NativeKind::Builder) {
                Some(TextEncoding::from_descriptor(
                    wide_strings,
                    descriptor.as_deref(),
                )?)
            } else {
                None
            };
            if kind == NativeKind::Builder && byref {
                return Err(Error::Unsupported(
                    "StringBuilder ref/out pointer replacement marshaling".into(),
                )
                .into());
            }
            let array = if kind == NativeKind::Array {
                Some(self.native_array_plan(e, inner, descriptor.as_deref(), wide_strings)?)
            } else {
                None
            };
            if text.is_none() && array.is_none() && custom.is_none() {
                if let Some(descriptor) = descriptor {
                    kind = layout::descriptor_kind(kind, &descriptor)?;
                }
            }
            let ty = self.resolve_sig(e.assembly, inner, &e.owner.generic_args, &e.method_args)?;
            if kind == NativeKind::Delegate {
                if !matches!(
                    self.base_type_name(&ty)?.as_str(),
                    "System.Delegate" | "System.MulticastDelegate"
                ) {
                    self.native_callback_signature(&ty)?;
                }
            }
            if !abi::TYPED_AVAILABLE
                && !byref
                && matches!(
                    kind,
                    NativeKind::F32 | NativeKind::F64 | NativeKind::Structure
                )
            {
                return Err(Error::Unsupported("floating-point or aggregate P/Invoke needs a typed native-call backend for this target".into()).into());
            }
            if kind == NativeKind::Void {
                return Err(managed(
                    "System.Runtime.InteropServices.MarshalDirectiveException",
                    "A native parameter cannot be Void.",
                )
                .into());
            }
            let flags = parameters
                .iter()
                .find(|p| usize::from(p.sequence) == index + 1)
                .map_or(0, |p| p.flags & 3);
            let input = flags & 1 != 0 || flags & 2 == 0;
            let output = if byref {
                flags & 2 != 0 || flags & 1 == 0
            } else {
                kind == NativeKind::Array && flags & 2 != 0
                    || kind == NativeKind::Builder && (flags & 2 != 0 || flags & 1 == 0)
                    || custom.is_some() && flags & 2 != 0
            };
            let constructor = if byref && matches!(kind, NativeKind::Handle(_)) {
                Some(self.pinvoke_handle_constructor(&ty, output)?)
            } else {
                None
            };
            let native_layout = if kind == NativeKind::Structure {
                Some(self.pinvoke_struct_layout(&ty)?)
            } else {
                None
            };
            plans.push(Parameter {
                kind,
                ty,
                byref,
                input,
                output,
                constructor,
                layout: native_layout,
                text,
                array,
                custom,
            });
        }
        let return_descriptor = parameters.iter().find(|p| p.sequence == 0).and_then(|p| {
            self.assembly(e.assembly)
                .ok()?
                .field_marshals
                .iter()
                .find(|m| m.parent == p.token)
                .map(|m| m.native_type.clone())
        });
        let return_custom = if return_descriptor
            .as_ref()
            .is_some_and(|d| d.first() == Some(&0x2c))
        {
            Some(self.native_custom_plan(
                e,
                &e.signature.return_type,
                return_descriptor.as_deref().unwrap(),
            )?)
        } else {
            None
        };
        let mut return_kind = if return_custom.is_some() {
            NativeKind::NativeInt
        } else {
            self.native_kind(
                e.assembly,
                &e.signature.return_type,
                &e.owner.generic_args,
                &e.method_args,
                wide_strings || return_descriptor.is_some(),
            )?
        };
        if return_kind == NativeKind::Builder {
            return Err(Error::Unsupported("StringBuilder native return marshaling".into()).into());
        }
        if return_kind == NativeKind::Array {
            return Err(managed(
                "System.Runtime.InteropServices.MarshalDirectiveException",
                "Cannot marshal an LPArray as a native return value.",
            )
            .into());
        }
        let return_text = if return_kind == NativeKind::String {
            Some(TextEncoding::from_descriptor(
                wide_strings,
                return_descriptor.as_deref(),
            )?)
        } else {
            None
        };
        if return_text.is_none() && return_custom.is_none() {
            if let Some(descriptor) = return_descriptor {
                return_kind = layout::descriptor_kind(return_kind, &descriptor)?;
            }
        }
        if !abi::TYPED_AVAILABLE
            && matches!(
                return_kind,
                NativeKind::F32 | NativeKind::F64 | NativeKind::Structure
            )
        {
            return Err(Error::Unsupported("floating-point or aggregate P/Invoke return needs a typed native-call backend for this target".into()).into());
        }
        let return_type = self.resolve_sig(
            e.assembly,
            &e.signature.return_type,
            &e.owner.generic_args,
            &e.method_args,
        )?;
        if return_kind == NativeKind::Delegate {
            self.native_callback_signature(&return_type)?;
        }
        let return_constructor = if matches!(return_kind, NativeKind::Handle(_)) {
            Some(self.pinvoke_handle_constructor(&return_type, true)?)
        } else {
            None
        };
        let return_layout = if return_kind == NativeKind::Structure {
            Some(self.pinvoke_struct_layout(&return_type)?)
        } else {
            None
        };
        if hresult_swap && return_kind == NativeKind::Structure {
            return Err(managed(
                "System.Runtime.InteropServices.MarshalDirectiveException",
                "Method's type signature is not PInvoke compatible.",
            )
            .into());
        }
        if hresult_swap
            && return_kind != NativeKind::Void
            && args.len() == if abi::TYPED_AVAILABLE { 64 } else { 8 }
        {
            return Err(Error::Unsupported("HRESULT-swapped native argument limit".into()).into());
        }
        // A resolver is managed code and may collect before marshaling starts.
        let resolver_roots = self.transient_roots.len();
        self.transient_roots.extend(args.iter().cloned());
        let symbol = match direct {
            Some(pointer) => Ok(pointer),
            None => self.native_resolved_symbol(e, map),
        };
        self.transient_roots.truncate(resolver_roots);
        let symbol = symbol?;

        let mut reservation = self.pinvoke_reservation(&plans, args, return_layout.as_ref())?;
        if hresult_swap && return_kind != NativeKind::Void {
            reservation = reservation.checked_add(32).ok_or_else(|| {
                Error::ResourceLimit("HRESULT marshaling reservation overflow".into())
            })?;
        }
        self.native_marshaling_reserve(reservation)?;

        // Root even a direct host invocation of this helper. Byref owners must
        // survive constructor callbacks, GC and the cleanup callbacks below.
        let root_mark = self.transient_roots.len();
        self.transient_roots.extend(args.iter().cloned());
        let mut acquired = Vec::<(ObjectRef, bool)>::new();
        let mut roots = Vec::<RootedObject>::new();
        let mut pointer_lease: super::super::native_memory::NativePointerLease =
            self.begin_native_pointer_lease();
        let mut dynamic_reservation = 0usize;
        let mut custom_slots = Vec::<custom::CustomSlot>::new();
        let result = (|| -> VmResult<Option<Value>> {
            acquired
                .try_reserve_exact(args.len())
                .map_err(|x| Error::ResourceLimit(x.to_string()))?;
            roots
                .try_reserve_exact(args.len() + 1)
                .map_err(|x| Error::ResourceLimit(x.to_string()))?;
            let mut instances = Vec::new();
            for plan in &plans {
                instances.push(
                    plan.custom
                        .as_ref()
                        .map(|custom| self.native_custom_instance(custom))
                        .transpose()?,
                );
            }
            let returned_instance = return_custom
                .as_ref()
                .map(|custom| self.native_custom_instance(custom))
                .transpose()?;
            custom_slots
                .try_reserve_exact(args.len() + 1)
                .map_err(|e| Error::ResourceLimit(e.to_string()))?;
            let mut native_args = Vec::with_capacity(args.len());
            let mut buffers = Vec::<layout::Block>::new();
            let mut byrefs = Vec::<ByRefSlot>::new();
            let mut handles = Vec::<HandleSlot>::new();
            let mut structures = Vec::<StructSlot>::new();
            let mut delegates = Vec::<DelegateSlot>::new();
            let mut texts = Vec::<TextSlot>::new();
            let mut arrays = Vec::<ArraySlot>::new();
            let mut builders = Vec::<builders::BuilderSlot>::new();
            for ((plan, value), instance) in plans.iter().zip(args).zip(&instances) {
                if let Some(instance) = instance {
                    let reference = if plan.byref {
                        let Value::ByRef(reference) = value else {
                            return Err(invalid("custom marshaler ref parameter").into());
                        };
                        self.validate_memory_view_output(reference, Some(&plan.ty))?;
                        Some(reference.clone())
                    } else {
                        None
                    };
                    if !plan.byref && !plan.input {
                        return Err(Error::Unsupported("out-only by-value custom marshaler has unspecified native input storage".into()).into());
                    }
                    let original = if let Some(reference) = &reference {
                        if plan.input {
                            self.read_byref(reference)?
                        } else {
                            Value::Null
                        }
                    } else {
                        value.clone()
                    };
                    self.transient_roots.push(original.clone());
                    let pointer = if matches!(original, Value::Null) {
                        0
                    } else {
                        self.native_custom_invoke(
                            instance,
                            "MarshalManagedToNative",
                            original.clone(),
                        )?
                        .ok_or_else(|| {
                            invalid("custom marshaler returned void instead of native pointer")
                        })?
                        .as_native_int()? as usize
                    };
                    let mut slot = custom::CustomSlot {
                        marshaler: instance.clone(),
                        pointer: Box::new(pointer),
                        reference,
                        original,
                        output: plan.output,
                        result: false,
                        ty: plan.ty.clone(),
                    };
                    let pointer = if plan.byref {
                        slot.address()
                    } else {
                        *slot.pointer
                    };
                    custom_slots.push(slot);
                    native_args.push(abi::Argument::word(pointer));
                    continue;
                }
                if plan.kind == NativeKind::Builder {
                    let slot = self.pinvoke_builder_prepare(
                        value,
                        plan.text.expect("builder encoding"),
                        plan.input,
                        plan.output,
                    )?;
                    native_args.push(abi::Argument::word(slot.pointer()));
                    builders.push(slot);
                    continue;
                }
                if let Some(encoding) = plan.text {
                    let reference = if plan.byref {
                        let Value::ByRef(reference) = value else {
                            return Err(invalid("native string requires byref").into());
                        };
                        self.validate_memory_view_output(reference, Some(&plan.ty))?;
                        Some(reference)
                    } else {
                        None
                    };
                    let current = if let Some(reference) = reference {
                        if plan.input {
                            self.read_byref(reference)?
                        } else {
                            Value::Null
                        }
                    } else {
                        value.clone()
                    };
                    self.transient_roots.push(current.clone());
                    let mut pointer = if matches!(current, Value::Null) {
                        OwnedPointer::null()
                    } else {
                        let text = self.string_value(&current)?;
                        let bytes = encoding.encode(&text)?;
                        if plan.byref && plan.output {
                            OwnedPointer::input(&bytes)?
                        } else {
                            let mut block = layout::Block::new(bytes.len(), encoding.width())?;
                            block.bytes_mut().copy_from_slice(&bytes);
                            let pointer = block.pointer();
                            buffers.push(block);
                            OwnedPointer::borrowed(pointer)
                        }
                    };
                    if let Some(reference) = reference {
                        native_args.push(abi::Argument::word(pointer.address()));
                        texts.push(TextSlot {
                            reference: reference.clone(),
                            encoding,
                            pointer,
                            output: plan.output,
                        });
                    } else {
                        native_args.push(abi::Argument::word(*pointer.cell));
                    }
                    continue;
                }
                if let Some(array) = &plan.array {
                    let reference = if plan.byref {
                        let Value::ByRef(reference) = value else {
                            return Err(invalid("native array requires byref").into());
                        };
                        self.validate_memory_view_output(reference, Some(&plan.ty))?;
                        Some(reference)
                    } else {
                        None
                    };
                    let current = if let Some(reference) = reference {
                        if plan.input {
                            self.read_byref(reference)?
                        } else {
                            Value::Null
                        }
                    } else {
                        value.clone()
                    };
                    self.transient_roots.push(current.clone());
                    let input = self.native_array_input(&current, array)?;
                    let original = input.as_ref().map(|(object, _)| *object);
                    let length = input.as_ref().map_or(0, |(_, values)| values.len());
                    if !plan.byref && array.blittable {
                        let pointer = if let Some(object) = original {
                            self.lease_native_pointer(
                                &ManagedByRef::ArrayElement {
                                    array: object,
                                    index: 0,
                                },
                                &mut pointer_lease,
                            )?
                        } else {
                            0
                        };
                        if pointer != 0 {
                            self.native_memory_validate(
                                pointer,
                                length
                                    .checked_mul(array.layout.size)
                                    .ok_or_else(|| invalid("native array length overflow"))?,
                            )?;
                        }
                        native_args.push(abi::Argument::word(pointer));
                        continue;
                    }
                    let mut block = None;
                    let mut pointer = if let Some((_, values)) = input {
                        let size = length
                            .checked_mul(array.layout.size)
                            .ok_or_else(|| invalid("native array size overflow"))?;
                        if plan.byref && plan.output {
                            let pointer = OwnedPointer::allocate(size)?;
                            let bytes = unsafe {
                                std::slice::from_raw_parts_mut(*pointer.cell as *mut u8, size)
                            };
                            self.native_array_encode(array, &values, plan.input, bytes)?;
                            pointer
                        } else {
                            let mut storage = layout::Block::new(size, array.layout.align)?;
                            self.native_array_encode(
                                array,
                                &values,
                                plan.input,
                                storage.bytes_mut(),
                            )?;
                            let pointer = OwnedPointer::borrowed(storage.pointer());
                            block = Some(storage);
                            pointer
                        }
                    } else {
                        OwnedPointer::null()
                    };
                    native_args.push(abi::Argument::word(if plan.byref {
                        pointer.address()
                    } else {
                        *pointer.cell
                    }));
                    arrays.push(ArraySlot {
                        plan: array.clone(),
                        original,
                        reference: reference.cloned(),
                        pointer,
                        _block: block,
                        output: plan.output,
                        length,
                    });
                    continue;
                }
                if plan.kind == NativeKind::Delegate {
                    if plan.byref {
                        let Value::ByRef(reference) = value else {
                            return Err(invalid("P/Invoke delegate requires byref").into());
                        };
                        self.validate_memory_view_output(reference, Some(&plan.ty))?;
                        let current = if plan.input {
                            self.read_byref(reference)?
                        } else {
                            Value::Null
                        };
                        self.transient_roots.push(current.clone());
                        let pointer = self.native_callback_pointer(&current, &plan.ty)?;
                        let mut cell = Box::new(pointer);
                        native_args.push(abi::Argument::word((&mut *cell as *mut usize) as usize));
                        delegates.push(DelegateSlot {
                            reference: reference.clone(),
                            ty: plan.ty.clone(),
                            cell,
                            output: plan.output,
                        });
                    } else {
                        native_args.push(abi::Argument::word(
                            self.native_callback_pointer(value, &plan.ty)?,
                        ));
                    }
                    continue;
                } else if let NativeKind::Handle(family) = plan.kind {
                    let reference = if plan.byref {
                        let Value::ByRef(reference) = value else {
                            return Err(invalid(
                                "P/Invoke handle ref/out argument is not a managed byref",
                            )
                            .into());
                        };
                        self.validate_memory_view_output(reference, Some(&plan.ty))?;
                        Some(reference.clone())
                    } else {
                        None
                    };
                    let mut original = 0;
                    if plan.input || !plan.byref {
                        let current = reference
                            .as_ref()
                            .map(|r| self.read_byref(r))
                            .transpose()?
                            .unwrap_or_else(|| value.clone());
                        let (object, handle) =
                            self.native_handle_acquire(&current, &plan.ty, family)?;
                        if family == Family::Safe {
                            acquired.push((object, plan.byref));
                        }
                        // A ref's object may be replaced by a later callback, so
                        // root the captured input itself, not only its byref owner.
                        self.transient_roots.push(Value::Object(object));
                        original = handle;
                    }
                    if let Some(reference) = reference {
                        let output = if plan.output {
                            let object = self.pinvoke_new_handle(
                                &plan.ty,
                                plan.constructor.as_ref().expect("validated constructor"),
                                &mut roots,
                            )?;
                            if !plan.input {
                                original = self.native_handle_value(object, family)?;
                            }
                            Some(object)
                        } else {
                            None
                        };
                        let mut cell = Box::new(original);
                        native_args.push(abi::Argument::word((&mut *cell as *mut isize) as usize));
                        // Handle byrefs intentionally use distinct temporaries,
                        // even when two arguments name the same managed slot.
                        handles.push(HandleSlot {
                            reference,
                            family,
                            input: plan.input,
                            original,
                            output,
                            cell,
                        });
                    } else {
                        native_args.push(abi::Argument::word(original as usize));
                    }
                    continue;
                }
                if let Some(layout) = &plan.layout {
                    let reference = if plan.byref {
                        let Value::ByRef(reference) = value else {
                            return Err(invalid("P/Invoke structure requires byref").into());
                        };
                        self.validate_memory_view_output(reference, Some(&plan.ty))?;
                        Some(reference)
                    } else {
                        None
                    };
                    let blittable = self.pinvoke_is_blittable(&plan.ty)?;
                    if let Some(reference) = reference {
                        if blittable {
                            let pointer =
                                self.lease_native_pointer(reference, &mut pointer_lease)?;
                            self.native_memory_validate(pointer, layout.size)?;
                            native_args.push(abi::Argument::word(pointer));
                            continue;
                        }
                        if let Some(slot) = structures.iter_mut().find(|slot| {
                            slot.blittable
                                && blittable
                                && slot.ty == plan.ty
                                && slot.reference == *reference
                        }) {
                            slot.output |= plan.output;
                            native_args.push(abi::Argument::word(slot.block.pointer()));
                            continue;
                        }
                    }
                    let mut current = if let Some(reference) = reference {
                        if plan.input || blittable {
                            self.read_byref(reference)?
                        } else {
                            self.default_value(&plan.ty)?
                        }
                    } else {
                        value.clone()
                    };
                    self.pinvoke_normalize_values(&plan.ty, &mut current, false)?;
                    let mut block = layout::Block::new(layout.size, layout.align)?;
                    self.pinvoke_encode_value(&plan.ty, layout, &current, block.bytes_mut())?;
                    if let Some(reference) = reference {
                        native_args.push(abi::Argument::word(block.pointer()));
                        structures.push(StructSlot {
                            reference: reference.clone(),
                            ty: plan.ty.clone(),
                            layout: layout.clone(),
                            block,
                            output: plan.output || blittable,
                            blittable,
                        });
                    } else {
                        native_args.push(abi::Argument::structure(block.bytes().to_vec(), layout)?);
                    }
                    continue;
                }
                if plan.byref {
                    let Value::ByRef(reference) = value else {
                        return Err(
                            invalid("P/Invoke ref/out argument is not a managed byref").into()
                        );
                    };
                    self.validate_memory_view_output(reference, Some(&plan.ty))?;
                    let boolean = plan.ty == TypeHandle::builtin(2);
                    if !boolean {
                        let native_layout = layout::scalar_layout(plan.kind)?;
                        let managed_layout = self.reference_free_value_layout(&plan.ty)?;
                        if layout::same_storage(&native_layout, &managed_layout) {
                            let pointer =
                                self.lease_native_pointer(reference, &mut pointer_lease)?;
                            self.native_memory_validate(pointer, native_layout.size)?;
                            native_args.push(abi::Argument::word(pointer));
                            continue;
                        }
                    }
                    if let Some(slot) = byrefs
                        .iter_mut()
                        .find(|slot| !slot.boolean && !boolean && slot.reference == *reference)
                    {
                        if slot.kind != plan.kind {
                            return Err(
                                invalid("aliased P/Invoke byrefs have incompatible types").into()
                            );
                        }
                        slot.output |= plan.output || !boolean;
                        native_args.push(abi::Argument::word(slot.cell.ptr()));
                        continue;
                    }
                    let mut current = self.read_byref(reference)?;
                    if boolean {
                        current = Value::I32(i32::from(plan.input && current.as_i32()? != 0));
                    }
                    let mut cell = NativeCell::new(&current, plan.kind)?;
                    native_args.push(abi::Argument::word(cell.ptr()));
                    // Blittable CLR byrefs directly alias their storage, so even
                    // an [In] annotation cannot prevent a native store. Boolean
                    // conversion instead uses an independent four-byte cell.
                    byrefs.push(ByRefSlot {
                        reference: reference.clone(),
                        kind: plan.kind,
                        cell,
                        output: plan.output || !boolean,
                        boolean,
                    });
                    continue;
                }
                let normalized;
                let value = if plan.ty == TypeHandle::builtin(2) {
                    normalized = Value::I32(i32::from(value.as_i32()? != 0));
                    &normalized
                } else {
                    value
                };
                native_args.push(abi::Argument::scalar(value, plan.kind)?);
            }
            let return_custom_index = if let Some(instance) = returned_instance {
                let index = custom_slots.len();
                custom_slots.push(custom::CustomSlot {
                    marshaler: instance,
                    pointer: Box::new(0),
                    reference: None,
                    original: Value::Null,
                    output: true,
                    result: true,
                    ty: return_type.clone(),
                });
                Some(index)
            } else {
                None
            };
            let mut returned_custom_value = None;
            let returned_handle = return_constructor
                .as_ref()
                .map(|ctor| self.pinvoke_new_handle(&return_type, ctor, &mut roots))
                .transpose()?;
            let mut hresult_result = if hresult_swap && return_kind != NativeKind::Void {
                Some(layout::Block::new(8, 8)?)
            } else {
                None
            };
            if let Some(block) = &mut hresult_result {
                if let (Some(object), NativeKind::Handle(family)) = (returned_handle, return_kind) {
                    block
                        .bytes_mut()
                        .copy_from_slice(&self.native_handle_value(object, family)?.to_ne_bytes());
                }
                native_args.push(abi::Argument::word(block.pointer()));
            }
            let mut returned_structure = return_layout
                .as_ref()
                .map(|layout| layout::Block::new(layout.size, layout.align))
                .transpose()?;
            let return_classes = return_layout.as_ref().map(abi::classify).transpose()?;
            let hidden_return = if matches!(return_classes, Some(None)) {
                Some(returned_structure.as_ref().expect("return block").pointer())
            } else {
                None
            };
            let mut prepared = if abi::TYPED_AVAILABLE {
                Some(abi::Prepared::new(symbol, &native_args, hidden_return)?)
            } else {
                None
            };
            let words = if prepared.is_none() {
                native_args
                    .iter()
                    .map(|argument| {
                        usize::from_ne_bytes(
                            argument.bytes[..std::mem::size_of::<usize>()]
                                .try_into()
                                .expect("word ABI argument"),
                        )
                    })
                    .collect::<Vec<_>>()
            } else {
                vec![]
            };
            // Reserve the managed cache slot before obtaining any native resource.
            if capture_error {
                let old = self.safe_last_error()?;
                self.safe_set_last_error(old)?;
            }
            let callback_scope = callbacks::Scope::enter(self)?;
            self.heap.sync_pins_to_native()?;
            self.sync_native_mirrors_to_native()?;
            let (native_result, captured) = unsafe {
                if capture_error {
                    last_error::clear();
                }
                let value = if let Some(prepared) = &mut prepared {
                    Ok(prepared.invoke())
                } else {
                    invoke_word_abi(
                        symbol,
                        &words,
                        return_kind == NativeKind::Void && !hresult_swap,
                    )
                    .map(|word| abi::Return {
                        integer: [word as u64, 0],
                        float: [0; 2],
                    })
                };
                let error = if capture_error {
                    Some(last_error::capture())
                } else {
                    None
                };
                (value, error)
            };
            let callback_error = callback_scope.finish();
            if let Some(error) = captured {
                self.safe_set_last_error(error)?;
            }
            let native_return = native_result.map_err(Trap::from)?;
            let hresult = native_return.integer[0] as i32;
            let raw = if let Some(block) = &hresult_result {
                usize::from_ne_bytes(
                    block
                        .bytes()
                        .try_into()
                        .expect("HRESULT native return cell"),
                )
            } else {
                native_return.integer[0] as usize
            };
            if let Some(index) = return_custom_index {
                *custom_slots[index].pointer = raw;
            }
            let returned_text = return_text.map(|_| OwnedPointer::returned(raw));
            if let (Some(block), Some(Some(classes))) = (&mut returned_structure, &return_classes) {
                native_return.structure(classes, block.bytes_mut());
            }
            // Capture every newly returned resource before any fallible pin or
            // scalar writeback. Its already registered finalizer then owns it.
            if let (Some(object), NativeKind::Handle(family)) = (returned_handle, return_kind) {
                self.native_handle_set(object, family, raw as isize)?;
            }
            for slot in &handles {
                if let Some(output) = slot.output {
                    if !slot.input || *slot.cell != slot.original {
                        self.native_handle_set(output, slot.family, *slot.cell)?;
                    }
                }
            }
            let synced = self
                .heap
                .sync_pins_from_native()
                .and_then(|()| self.sync_native_mirrors_from_native())
                .map_err(Trap::from);
            let mut output_error = None;
            // Handle out publication is a guaranteed cleanup operation in the
            // CLR stub, and still happens if an unrelated scalar copyback fails.
            for slot in &handles {
                if let Some(output) = slot.output {
                    if !slot.input || *slot.cell != slot.original {
                        if let Err(error) = self.write_byref(&slot.reference, Value::Object(output))
                        {
                            if output_error.is_none() {
                                output_error = Some(Trap::from(error));
                            }
                        }
                    }
                }
            }
            synced?;
            if let Some(error) = output_error {
                return Err(error);
            }
            if hresult_swap && hresult < 0 {
                if let Some(error) = callback_error {
                    return Err(error);
                }
                return Err(Trap::Exception(self.native_hresult_exception(hresult)?));
            }
            for slot in byrefs {
                if slot.output {
                    let mut value = unmarshal_word(slot.cell.word(), slot.kind)?;
                    if slot.boolean {
                        value = Value::I32(i32::from(value.as_i32()? != 0));
                    }
                    self.write_byref(&slot.reference, value)?;
                }
            }
            for slot in structures {
                if slot.output {
                    let mut value = self.default_value(&slot.ty)?;
                    self.pinvoke_decode_value(
                        &slot.ty,
                        &slot.layout,
                        slot.block.bytes(),
                        &mut value,
                    )?;
                    self.pinvoke_normalize_values(&slot.ty, &mut value, true)?;
                    self.write_byref(&slot.reference, value)?;
                }
            }
            for slot in delegates {
                if slot.output {
                    let value = self.native_delegate_from_pointer(*slot.cell, &slot.ty)?;
                    self.write_byref(&slot.reference, value)?;
                }
            }
            for slot in &custom_slots {
                if !slot.output {
                    continue;
                }
                if slot.reference.is_some() && !matches!(slot.original, Value::Null) {
                    self.native_custom_invoke(
                        &slot.marshaler,
                        "CleanUpManagedData",
                        slot.original.clone(),
                    )?;
                }
                let value = if *slot.pointer == 0 {
                    Value::Null
                } else {
                    self.native_custom_invoke(
                        &slot.marshaler,
                        "MarshalNativeToManaged",
                        Value::NativeInt(*slot.pointer as isize),
                    )?
                    .ok_or_else(|| invalid("custom marshaler native conversion returned void"))?
                };
                self.transient_roots.push(value.clone());
                if !self.assignable(&value, &slot.ty)? {
                    return Err(managed(
                        "System.InvalidCastException",
                        "Custom marshaler returned an incompatible managed value.",
                    )
                    .into());
                }
                if let Some(reference) = &slot.reference {
                    self.write_byref(reference, value.clone())?;
                }
                if slot.result {
                    returned_custom_value = Some(value);
                }
            }
            for slot in &builders {
                self.pinvoke_builder_finish(slot)?;
            }
            for slot in &texts {
                if slot.output {
                    let value = self.native_text_decode(
                        *slot.pointer.cell,
                        slot.encoding,
                        &mut dynamic_reservation,
                    )?;
                    self.write_byref(&slot.reference, value)?;
                }
            }
            for slot in &arrays {
                if !slot.output {
                    continue;
                }
                if let Some(reference) = &slot.reference {
                    let value = if *slot.pointer.cell == 0 {
                        Value::Null
                    } else {
                        let length = self.native_array_count(slot.plan.count, args)?;
                        let elements = self.native_array_decode(
                            &slot.plan,
                            *slot.pointer.cell,
                            length,
                            None,
                            &mut dynamic_reservation,
                        )?;
                        Value::Object(self.heap.allocate(ObjectData::Array {
                            element_type: slot.plan.element.clone(),
                            lengths: vec![length],
                            lower_bounds: vec![0],
                            elements: elements.into(),
                        })?)
                    };
                    self.write_byref(reference, value)?;
                } else if let Some(object) = slot.original {
                    let values = self.native_array_decode(
                        &slot.plan,
                        *slot.pointer.cell,
                        slot.length,
                        Some(object),
                        &mut dynamic_reservation,
                    )?;
                    // Decode and validate every element before committing any
                    // converted output, so a bounded conversion cannot partly
                    // update the original managed array.
                    let values = values
                        .into_iter()
                        .map(|value| {
                            self.array_typed_store_value(object, &slot.plan.element, value)
                        })
                        .collect::<Result<Vec<_>>>()?;
                    self.heap.admit_array_value_update(object, 0, &values)?;
                    let ObjectData::Array { elements, .. } = self.heap.get_mut(object)? else {
                        unreachable!("validated native array output")
                    };
                    let n = values.len().min(elements.len());
                    elements.write_range(0, &values[..n])?;
                }
            }
            if let Some(error) = callback_error {
                return Err(error);
            }
            if let Some(value) = returned_custom_value {
                return Ok(Some(value));
            }
            if let Some(encoding) = return_text {
                let _owner = &returned_text;
                Ok(Some(self.native_text_decode(
                    raw,
                    encoding,
                    &mut dynamic_reservation,
                )?))
            } else if let Some(object) = returned_handle {
                Ok(Some(Value::Object(object)))
            } else if return_kind == NativeKind::Delegate {
                Ok(Some(self.native_delegate_from_pointer(raw, &return_type)?))
            } else if let (Some(layout), Some(block)) = (&return_layout, &returned_structure) {
                let mut value = self.default_value(&return_type)?;
                self.pinvoke_decode_value(&return_type, layout, block.bytes(), &mut value)?;
                self.pinvoke_normalize_values(&return_type, &mut value, true)?;
                Ok(Some(value))
            } else if return_kind == NativeKind::Void {
                Ok(None)
            } else {
                let mut value = if hresult_swap {
                    unmarshal_word(raw, return_kind)?
                } else {
                    native_return.scalar(return_kind)?
                };
                if return_type == TypeHandle::builtin(2) {
                    value = Value::I32(i32::from(value.as_i32()? != 0));
                }
                Ok(Some(value))
            }
        })();
        if let Err(Trap::Exception(object)) = &result {
            self.transient_roots.push(Value::Object(*object));
        }
        if let Ok(Some(value)) = &result {
            // A newly materialized delegate/string can otherwise be collected
            // by a SafeHandle.ReleaseHandle callback before it reaches CIL.
            self.transient_roots.push(value.clone());
        }
        // By-value handles have inline cleanup in argument order; ref handles
        // are registered in the CLR's LIFO cleanup worklist.
        let mut cleanup_error = None;
        for slot in &custom_slots {
            if let Err(error) = self.native_custom_cleanup(slot) {
                if let Trap::Exception(object) = &error {
                    self.transient_roots.push(Value::Object(*object));
                }
                if cleanup_error.is_none() {
                    cleanup_error = Some(error);
                }
            }
        }
        for (object, _) in acquired
            .iter()
            .filter(|(_, byref)| !*byref)
            .chain(acquired.iter().rev().filter(|(_, byref)| *byref))
        {
            if let Err(error) = self.native_handle_release(*object) {
                if let Trap::Exception(object) = &error {
                    self.transient_roots.push(Value::Object(*object));
                }
                if cleanup_error.is_none() {
                    cleanup_error = Some(error);
                }
            }
        }
        if let Err(error) = self.release_native_pointer_lease(pointer_lease) {
            if cleanup_error.is_none() {
                cleanup_error = Some(error.into());
            }
        }
        self.transient_roots.truncate(root_mark);
        self.native_marshaling_release(dynamic_reservation);
        self.native_marshaling_release(reservation);
        match cleanup_error {
            Some(error) => Err(error),
            None => result,
        }
    }
}
