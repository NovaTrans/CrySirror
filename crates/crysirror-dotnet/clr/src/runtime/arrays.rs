//! CLR array assignment, collection interfaces and the selected CoreCLR 8 Array surface.
//! Managed values remain in the real array (or explicit transient roots) across callbacks.
use super::*;
mod algorithms;
mod copying;
mod interfaces;
mod mono;
mod sorting;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod dev29_tests;

const ARRAY: &str = "System.Array";
const ENUMERATOR: &str = "UnityClr.TypedArrayEnumerator`1";
const OWNER: u32 = 0xf870_0001;
const POSITION: u32 = 0xf870_0002;
const EMPTY: u32 = 0xf870_0003;

pub(crate) enum ArrayCreationShape {
    Scalar,
    Lengths,
    LongLengths,
    ExplicitBounds,
    MonoInternal,
}

fn field(ty: &TypeHandle, token: u32) -> FieldHandle {
    FieldHandle::new(usize::MAX, token, ty.clone())
}
fn unsupported(e: &ExternalMethod) -> Trap {
    Error::Unsupported(format!("array member {} {:?}", e.name, e.signature)).into()
}
fn bounds() -> Error {
    managed(
        "System.IndexOutOfRangeException",
        "array index outside bounds",
    )
}
fn mismatch() -> Error {
    managed(
        "System.ArrayTypeMismatchException",
        "array element types are incompatible",
    )
}
fn argument() -> Error {
    managed(
        "System.ArgumentException",
        "array range or element type is invalid",
    )
}
fn fixed() -> Error {
    managed(
        "System.NotSupportedException",
        "collection has a fixed size",
    )
}
fn rank() -> Error {
    managed(
        "System.RankException",
        "only a one dimensional array is supported",
    )
}

#[derive(Clone)]
enum Shape {
    Ty(TypeHandle),
    Vector(TypeHandle),
    ArrayRef(TypeHandle),
    ByRef(TypeHandle),
}
fn ty(token: u32) -> Shape {
    Shape::Ty(TypeHandle::builtin(token))
}
#[derive(Clone)]
struct ArrayInfo {
    object: ObjectRef,
    element: TypeHandle,
    lengths: Vec<usize>,
    lower: Vec<isize>,
    len: usize,
}

impl Runtime {
    /// The public Array.Copy range contract, shared by array-backed adapters.
    pub(crate) fn array_copy_slice(
        &mut self,
        source: &Value,
        source_index: i32,
        destination: &Value,
        destination_index: i32,
        count: i32,
    ) -> VmResult<()> {
        let source = self.arr_info(source, "sourceArray")?;
        let destination = self.arr_info(destination, "destinationArray")?;
        self.arr_copy_range(
            &source,
            i64::from(source_index),
            &destination,
            i64::from(destination_index),
            i64::from(count),
            false,
        )
    }

    /// Share the real Array.Copy assignment and partial-copy contract with
    /// collection adapters without exposing host array storage.
    pub(crate) fn array_copy_into(
        &mut self,
        source: ObjectRef,
        destination: ObjectRef,
        destination_index: i32,
    ) -> VmResult<()> {
        let source = self.arr_info_object(source)?;
        let destination = self.arr_info_object(destination)?;
        self.arr_copy_range(
            &source,
            source.lower[0] as i64,
            &destination,
            i64::from(destination_index),
            source.len as i64,
            false,
        )
    }

    /// Reduced-type equivalence is an array-only conversion. Boolean and Char
    /// remain distinct, as do native integers and fixed-width integers.
    pub(crate) fn array_reduced_type_match(
        &mut self,
        left: &TypeHandle,
        right: &TypeHandle,
    ) -> Result<bool> {
        if left == right {
            return Ok(true);
        }
        let left = self
            .enum_storage_type(left)?
            .unwrap_or_else(|| left.clone());
        let right = self
            .enum_storage_type(right)?
            .unwrap_or_else(|| right.clone());
        let reduced = |t: &TypeHandle| {
            if !t.is_builtin() {
                return None;
            }
            Some(match t.token {
                4 | 5 => 4,
                6 | 7 => 6,
                8 | 9 => 8,
                10 | 11 => 10,
                24 | 25 => 24,
                _ => return None,
            })
        };
        Ok(reduced(&left).is_some() && reduced(&left) == reduced(&right))
    }

    pub(crate) fn array_reinterpret_value(
        &mut self,
        value: Value,
        to: &TypeHandle,
    ) -> Result<Value> {
        let to = self.enum_storage_type(to)?.unwrap_or_else(|| to.clone());
        if !to.is_builtin() {
            return Ok(value);
        }
        Ok(match (to.token, value) {
            (2, Value::I32(v)) => Value::I32(v & 255),
            (3 | 7, Value::I32(v)) => Value::I32(v as u16 as i32),
            (4, Value::I32(v)) => Value::I32(v as i8 as i32),
            (5, Value::I32(v)) => Value::I32(v as u8 as i32),
            (6, Value::I32(v)) => Value::I32(v as i16 as i32),
            (_, value) => value,
        })
    }

    /// Used by typed ldelem/stelem and writable ldelema. Reference stores still
    /// check the actual allocated element type, including generic stelem.any.
    pub(crate) fn array_typed_element_check(
        &mut self,
        array: ObjectRef,
        requested: &TypeHandle,
        address: bool,
        readonly: bool,
    ) -> Result<()> {
        let info = self.arr_info_object(array)?;
        if info.lengths.len() != 1 || info.lower != [0] {
            return Err(invalid("vector array instruction requires a vector"));
        }
        if self.array_reduced_type_match(&info.element, requested)? {
            return Ok(());
        }
        if !self.is_value_type(&info.element)? && !self.is_value_type(requested)? {
            if (!address || readonly) && self.type_assignable(&info.element, requested)? {
                return Ok(());
            }
        }
        Err(mismatch())
    }

    pub(crate) fn array_typed_store_value(
        &mut self,
        array: ObjectRef,
        requested: &TypeHandle,
        value: Value,
    ) -> Result<Value> {
        self.array_typed_element_check(array, requested, false, false)?;
        let element = self.arr_info_object(array)?.element;
        if !self.value_fits(&value, &element)? {
            return Err(mismatch());
        }
        self.array_reinterpret_value(value, &element)
    }

    pub(crate) fn array_completion_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> Option<VmResult<Option<Value>>> {
        let owner = self.base_type_name(&e.owner).ok()?;
        if owner == ARRAY && !e.owner.generic_args.is_empty() {
            return Some(Err(unsupported(e)));
        }
        if owner == ENUMERATOR
            || (e.signature.has_this
                && args.first().is_some_and(|v| {
                    self.deref(v)
                        .ok()
                        .and_then(|v| v.as_object().ok())
                        .and_then(|o| self.heap.get(o).ok())
                        .is_some_and(|d| {
                            self.base_type_name(&self.object_type_data(d))
                                .ok()
                                .as_deref()
                                == Some(ENUMERATOR)
                        })
                }))
        {
            return Some(self.arr_enumerator_call(e, args));
        }
        let direct = owner == ARRAY || self.array_types.contains_key(&e.owner);
        let interface = owner.starts_with("System.Collections.") || owner == "System.ICloneable";
        let receiver_array = e.signature.has_this && args.first().is_some_and(|v| {
            matches!(v,Value::Object(o) if matches!(self.heap.get(*o),Ok(ObjectData::Array{..})))
        });
        if !direct && !(interface && receiver_array) {
            return None;
        }
        if owner == ARRAY && e.name == "CreateInstance" {
            return None;
        }
        let mark = self.transient_roots.len();
        self.transient_roots.extend_from_slice(args);
        let result = if !direct {
            self.arr_interface_call(e, args, &owner)
        } else if e.name == ".ctor" {
            self.arr_construct(e, args)
        } else if e.signature.has_this {
            self.arr_instance_call(e, args)
        } else if matches!(e.name.as_str(), "Copy" | "ConstrainedCopy" | "Clear") {
            self.arr_copy_api(e, args)
        } else {
            self.arr_algorithm_call(e, args)
        };
        self.transient_roots.truncate(mark);
        Some(result)
    }

    fn arr_type(&mut self, name: &str, arguments: &[TypeHandle]) -> TypeHandle {
        let mut result = self.builtin_type(name);
        result.generic_args = (arguments.to_vec()).into();
        result
    }
    fn arr_signature(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        this: bool,
        arity: usize,
        parameters: &[Shape],
        result: &Shape,
    ) -> bool {
        if this && arity == 0 && e.method_args.len() == parameters.len() + 1 {
            // Collection adapters use the same private, fully resolved bridge
            // as async consumers. Admit every supported shape only after the
            // complete descriptor is checked; guest MemberRefs still take the
            // ordinary metadata/signature path below.
            let resolved = &e.method_args[..parameters.len()];
            let returned = &e.method_args[parameters.len()];
            if self.collection_internal_signature(e, args, resolved, returned)
                && resolved.iter().zip(parameters).all(|(ty, shape)| self.arr_resolved_shape(ty, shape))
                && self.arr_resolved_shape(returned, result)
            {
                return true;
            }
        }
        let s = &e.signature;
        s.has_this == this
            && !s.explicit_this
            && s.calling_convention == 0
            && s.sentinel.is_none()
            && s.generic_arity == arity as u32
            && e.method_args.len() == arity
            && s.params.len() == parameters.len()
            && args.len() == parameters.len() + usize::from(this)
            && s.params
                .iter()
                .zip(parameters)
                .all(|(a, b)| self.arr_shape(e, a, b))
            && self.arr_shape(e, &s.return_type, result)
    }
    fn arr_resolved_shape(&self, actual: &TypeHandle, expected: &Shape) -> bool {
        match expected {
            Shape::Ty(ty) => actual == ty,
            Shape::Vector(element) => matches!(
                self.compound_elements.get(actual),
                Some((ty, CompoundTypeKind::Vector)) if ty == element
            ),
            Shape::ByRef(element) => matches!(
                self.compound_elements.get(actual),
                Some((ty, CompoundTypeKind::ByRef)) if ty == element
            ),
            Shape::ArrayRef(element) => match self.compound_elements.get(actual) {
                Some((vector, CompoundTypeKind::ByRef)) => self.arr_resolved_shape(vector, &Shape::Vector(element.clone())),
                _ => false,
            },
        }
    }
    fn arr_shape(&mut self, e: &ExternalMethod, actual: &TypeSig, expected: &Shape) -> bool {
        let (actual, expected) = match (expected, actual) {
            (Shape::Ty(t), a) => (a, t),
            (Shape::Vector(t), TypeSig::SzArray(a)) | (Shape::ByRef(t), TypeSig::ByRef(a)) => {
                (&**a, t)
            }
            (Shape::ArrayRef(t), TypeSig::ByRef(a)) => {
                return self.arr_shape(e, a, &Shape::Vector(t.clone()))
            }
            _ => return false,
        };
        let resolved = if e.assembly == usize::MAX {
            match actual {
                TypeSig::Class(t) | TypeSig::ValueType(t)
                    if expected.is_builtin() && *t == expected.token =>
                {
                    Some(expected.clone())
                }
                _ => self
                    .resolve_sig(e.assembly, actual, &e.owner.generic_args, &e.method_args)
                    .ok(),
            }
        } else {
            self.resolve_sig(e.assembly, actual, &e.owner.generic_args, &e.method_args)
                .ok()
        };
        if resolved.as_ref() != Some(expected) {
            return false;
        }
        match actual {
            TypeSig::Class(_) => self.is_value_type(expected) == Ok(false),
            TypeSig::ValueType(_) => self.is_value_type(expected) == Ok(true),
            TypeSig::GenericInst {
                is_value_type,
                args,
                ..
            } => {
                self.is_value_type(expected) == Ok(*is_value_type)
                    && args.len() == expected.generic_args.len()
                    && args
                        .iter()
                        .zip(&expected.generic_args)
                        .all(|(s, t)| self.arr_shape(e, s, &Shape::Ty(t.clone())))
            }
            _ => true,
        }
    }
    fn arr_info(&mut self, value: &Value, parameter: &str) -> VmResult<ArrayInfo> {
        if matches!(value, Value::Null) {
            return Err(self.completion_parameter_error("System.ArgumentNullException", parameter));
        }
        Ok(self.arr_info_object(value.as_object()?)?)
    }
    fn arr_info_object(&self, object: ObjectRef) -> Result<ArrayInfo> {
        match self.heap.get(object)? {
            ObjectData::Array {
                element_type,
                lengths,
                lower_bounds,
                elements,
            } => Ok(ArrayInfo {
                object,
                element: element_type.clone(),
                lengths: lengths.clone(),
                lower: lower_bounds.clone(),
                len: elements.len(),
            }),
            _ => Err(argument()),
        }
    }
    fn arr_get(&mut self, array: ObjectRef, index: usize, element: &TypeHandle) -> Result<Value> {
        let value = match self.heap.get(array)? {
            ObjectData::Array { elements, .. } => {
                elements.get(index).ok_or_else(bounds)?
            }
            _ => return Err(argument()),
        };
        self.array_reinterpret_value(value, element)
    }

    fn arr_check_boxable_element(&self, element: &TypeHandle) -> Result<()> {
        if matches!(self.compound_elements.get(element), Some((_, CompoundTypeKind::Pointer))) {
            return Err(managed("System.NotSupportedException", "pointer array elements cannot be boxed"));
        }
        Ok(())
    }
    fn arr_put(&mut self, array: ObjectRef, index: usize, value: Value) -> Result<()> {
        let element = self.arr_info_object(array)?.element;
        if !self.value_fits(&value, &element)? {
            return Err(mismatch());
        }
        let value = self.array_reinterpret_value(value, &element)?;
        if let ObjectData::Array { elements, .. } = self.heap.get_mut(array)? {
            elements.set(index, value).map_err(|_| bounds())?;

        }
        Ok(())
    }
    fn arr_tick(&mut self) -> VmResult<()> {
        self.steps = self
            .steps
            .checked_add(1)
            .ok_or_else(|| Error::ResourceLimit("array execution budget overflow".into()))?;
        if self.config.max_steps.is_some_and(|m| self.steps > m) {
            return Err(Error::ResourceLimit("array execution budget exhausted".into()).into());
        }
        self.thread_safepoint()?;
        Ok(())
    }
    fn arr_range_error(&mut self, parameter: &str) -> Trap {
        self.completion_parameter_error("System.ArgumentOutOfRangeException", parameter)
    }
    fn arr_flat_index(&self, info: &ArrayInfo, indices: &[Value]) -> Result<usize> {
        if indices.len() != info.lengths.len() {
            return Err(argument());
        }
        let mut at = 0usize;
        for ((value, &length), &lower) in indices.iter().zip(&info.lengths).zip(&info.lower) {
            let index = match value {
                Value::I32(v) => i64::from(*v),
                Value::I64(v) => *v,
                _ => return Err(argument()),
            };
            if !(i32::MIN as i64..=i32::MAX as i64).contains(&index) {
                return Err(managed("System.ArgumentOutOfRangeException", "index"));
            }
            let offset = index - lower as i64;
            if offset < 0 || offset as u64 >= length as u64 {
                return Err(bounds());
            }
            at = at
                .checked_mul(length)
                .and_then(|v| v.checked_add(offset as usize))
                .ok_or_else(bounds)?;
        }
        Ok(at)
    }
}
