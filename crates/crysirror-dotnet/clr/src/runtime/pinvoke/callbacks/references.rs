//! Reference-shaped reverse arguments use separate managed homes. Incoming
//! native memory stays owned by the caller; an In/Out pointer replacement
//! releases the old task-memory allocation and transfers a fresh allocation.
//! By-value arrays and builders copy back into the original caller buffer.
use super::super::text_arrays::OwnedPointer;
use super::*;
#[cfg(all(
    test,
    target_arch = "x86_64",
    target_os = "linux",
    target_pointer_width = "64"
))]
mod dev28_tests;
#[cfg(all(test, target_arch = "x86_64", target_os = "linux", target_pointer_width = "64"))]
mod dev33_tests;

pub(super) struct ReferenceHome {
    part: Part,
    value: Value,
    address: usize,
    pointer: usize,
}

impl Runtime {
    unsafe fn callback_array_length(
        &mut self,
        plan: &ArrayPlan,
        signature: &Signature,
        arguments: &[Vec<u8>],
    ) -> Result<usize> { unsafe {
        let mut values = vec![Value::Null; signature.parameters.len()];
        if let Some(index) = plan.count.parameter {
            let part = &signature.parameters[index];
            let mut raw = arguments[index].clone();
            if part.by_ref {
                let pointer = usize::from_ne_bytes(raw[..8].try_into().unwrap());
                if pointer == 0 {
                    return Err(managed(
                        "System.NullReferenceException",
                        "Null native array count home.",
                    ));
                }
                let width = layout::scalar_layout(part.kind)?.size;
                raw.resize(width, 0);
                std::ptr::copy_nonoverlapping(pointer as *const u8, raw.as_mut_ptr(), width);
            }
            values[index] = self.callback_decode(part, &raw)?;
        }
        self.native_array_count(plan.count, &values)
    }}

    fn callback_builder_new(&mut self, capacity: usize, text: Vec<u16>) -> VmResult<Value> {
        let capacity = i32::try_from(capacity).map_err(|_| {
            Error::ResourceLimit("reverse StringBuilder capacity exceeds Int32".into())
        })?;
        let ty = self.builtin_type("System.Text.StringBuilder");
        let object = self.new_object(&ty)?;
        self.transient_roots.push(Value::Object(object));
        let constructor = ExternalMethod {
            owner: ty,
            name: ".ctor".into(),
            signature: MethodSig {
                has_this: true,
                explicit_this: false,
                generic_arity: 0,
                return_type: TypeSig::Void,
                params: vec![TypeSig::I4],
                calling_convention: 0,
                sentinel: None,
            },
            assembly: usize::MAX,
            method_args: vec![],
            method_token: None,
        };
        self.call_external(&constructor, &[Value::Object(object), Value::I32(capacity)])?;
        self.pinvoke_replace_builder_text(object, text)?;
        Ok(Value::Object(object))
    }

    pub(super) unsafe fn native_callback_reference_input(
        &mut self,
        part: &Part,
        raw: &[u8],
        signature: &Signature,
        arguments: &[Vec<u8>],
        dynamic: &mut usize,
    ) -> VmResult<(Value, ReferenceHome)> { unsafe {
        let address = usize::from_ne_bytes(raw[..8].try_into().unwrap());
        if part.by_ref && address == 0 {
            return Err(managed(
                "System.NullReferenceException",
                "Null native reference home.",
            )
            .into());
        }
        let pointer = if part.by_ref {
            // Out-only homes may be uninitialized. Never read their old word.
            if part.input {
                std::ptr::read_unaligned(address as *const usize)
            } else {
                0
            }
        } else {
            address
        };
        let mut value = if pointer == 0 || part.by_ref && !part.input {
            Value::Null
        } else if let Some(encoding) = part.text {
            if part.kind == NativeKind::String {
                if part.input {
                    self.native_text_decode(pointer, encoding, dynamic)?
                } else {
                    Value::Null
                }
            } else {
                let (text, capacity) = if part.input {
                    let (text, bytes) =
                        self.native_text_decode_counted(pointer, encoding, dynamic)?;
                    self.transient_roots.push(text.clone());
                    (self.string_value(&text)?, bytes / encoding.width())
                } else {
                    (vec![], 0)
                };
                self.callback_builder_new(capacity, text)?
            }
        } else if let Some(plan) = &part.array {
            let length = self.callback_array_length(plan, signature, arguments)?;
            let values = if part.input {
                self.native_array_decode(plan, pointer, length, None, dynamic)?
            } else {
                let bytes = length
                    .checked_mul(plan.layout.size)
                    .ok_or_else(|| Error::ResourceLimit("reverse array size overflow".into()))?;
                self.native_dynamic_reserve(bytes, dynamic)?;
                let default = self.default_value(&plan.element)?;
                self.heap
                    .check_array_allocation_for_type(&plan.element, length, 1, &default)?;
                let mut values = Vec::new();
                values
                    .try_reserve_exact(length)
                    .map_err(|e| Error::ResourceLimit(e.to_string()))?;
                values.resize(length, default);
                values
            };
            Value::Object(self.heap.allocate(ObjectData::Array {
                element_type: plan.element.clone(),
                lengths: vec![length],
                lower_bounds: vec![0],
                elements: values.into(),
            })?)
        } else if part.kind == NativeKind::Delegate {
            if part.input {
                self.native_delegate_from_pointer(pointer, &part.ty)?
            } else {
                Value::Null
            }
        } else {
            return Err(invalid("reverse reference plan kind").into());
        };
        self.transient_roots.push(value.clone());
        if part.kind == NativeKind::Delegate && !self.assignable(&value, &part.ty)? {
            return Err(managed(
                "System.InvalidCastException",
                "Native callback pointer belongs to an incompatible managed delegate type.",
            )
            .into());
        }
        if part.by_ref {
            let array = self.heap.allocate(ObjectData::Array {
                element_type: part.ty.clone(),
                lengths: vec![1],
                lower_bounds: vec![0],
                elements: vec![value].into(),
            })?;
            value = Value::ByRef(ManagedByRef::ArrayElement { array, index: 0 });
            self.transient_roots.push(value.clone());
        }
        Ok((
            value.clone(),
            ReferenceHome {
                part: part.clone(),
                value,
                address,
                pointer,
            },
        ))
    }}

    fn callback_reference_text(&self, part: &Part, value: &Value) -> Result<Option<std::borrow::Cow<'_ , [u16]>>> {
        if matches!(value, Value::Null) {
            Ok(None)
        } else if part.kind == NativeKind::Builder {
            // Mutable chunk aliases can change used characters during a managed
            // callback without refreshing the flat marshaling cache. Snapshot the
            // live buffers; native encoded-byte admission still precedes encoding.
            Ok(Some(std::borrow::Cow::Owned(self.string_builder_text(value.as_object()?)?)))
        } else {
            let ObjectData::String(text) = self.heap.get(value.as_object()?)? else {
                return Err(invalid("reverse string output type"));
            };
            Ok(Some(std::borrow::Cow::Borrowed(text)))
        }
    }

    pub(super) fn native_callback_reference_return(
        &mut self,
        part: &Part,
        value: &Value,
        dynamic: &mut usize,
    ) -> VmResult<usize> {
        if matches!(value, Value::Null) {
            return Ok(0);
        }
        if part.kind == NativeKind::Delegate {
            return self.native_callback_pointer(value, &part.ty);
        }
        let encoding = part
            .text
            .ok_or_else(|| invalid("reverse reference return encoding"))?;
        let size = encoding.size(self.callback_reference_text(part, value)?.unwrap().as_ref())?;
        self.native_dynamic_reserve(size, dynamic)?;
        let raw = encoding.encode(self.callback_reference_text(part, value)?.unwrap().as_ref())?;
        Ok(OwnedPointer::input(&raw)?.into_raw())
    }

    fn callback_array_output_bytes(
        &mut self,
        plan: &ArrayPlan,
        value: &Value,
        dynamic: &mut usize,
    ) -> Result<Vec<u8>> {
        let ObjectData::Array { elements, .. } = self.heap.get(value.as_object()?)? else {
            return Err(invalid("reverse native array output"));
        };
        let size = elements
            .len()
            .checked_mul(plan.layout.size)
            .ok_or_else(|| Error::ResourceLimit("reverse array output size overflow".into()))?;
        self.native_dynamic_reserve(size, dynamic)?;
        let (_, values) = self.native_array_input(value, plan)?.unwrap();
        let mut raw = Vec::new();
        raw.try_reserve_exact(size)
            .map_err(|e| Error::ResourceLimit(e.to_string()))?;
        raw.resize(size, 0);
        self.native_array_encode(plan, &values, true, &mut raw)?;
        Ok(raw)
    }

    pub(super) unsafe fn native_callback_reference_output(
        &mut self,
        home: ReferenceHome,
        dynamic: &mut usize,
    ) -> VmResult<()> { unsafe {
        if !home.part.output {
            return Ok(());
        }
        let value = match home.value {
            Value::ByRef(reference) => self.read_byref(&reference)?,
            value => value,
        };
        self.transient_roots.push(value.clone());
        if home.part.by_ref {
            let pointer = if matches!(value, Value::Null) {
                0
            } else if let Some(plan) = &home.part.array {
                let raw = self.callback_array_output_bytes(plan, &value, dynamic)?;
                OwnedPointer::input(&raw)?.into_raw()
            } else {
                self.native_callback_reference_return(&home.part, &value, dynamic)?
            };
            if home.part.input && home.pointer != 0 && home.part.kind != NativeKind::Delegate {
                // Construct the replacement before releasing the old allocation.
                // Resource-limit failures then preserve the caller's live home
                // under this runtime's deferred callback-error host policy.
                drop(OwnedPointer::returned(home.pointer));
            }
            std::ptr::write_unaligned(home.address as *mut usize, pointer);
        } else if home.pointer != 0 && !matches!(value, Value::Null) {
            let raw = if let Some(plan) = &home.part.array {
                self.callback_array_output_bytes(plan, &value, dynamic)?
            } else if let Some(encoding) = home.part.text {
                let Some(text) = self.callback_reference_text(&home.part, &value)? else {
                    return Ok(());
                };
                let size = encoding.size(text.as_ref())?;
                drop(text);
                self.native_dynamic_reserve(size, dynamic)?;
                encoding.encode(self.callback_reference_text(&home.part, &value)?.unwrap().as_ref())?
            } else {
                // A by-value delegate cannot replace the native caller's word.
                return Ok(());
            };
            home.pointer
                .checked_add(raw.len())
                .ok_or_else(|| invalid("reverse copyback address overflow"))?;
            // The unmanaged caller supplies adequate writable output storage;
            // the callback's managed homes never expose this pointer directly.
            std::ptr::copy_nonoverlapping(raw.as_ptr(), home.pointer as *mut u8, raw.len());
        }
        Ok(())
    }}
}
