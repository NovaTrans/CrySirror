//! A module-level intrinsic family keeps its constants separate from the
//! Runtime impl home code-generation unit. This avoids the PPC32 ELF small-GOT
//! overflow in unoptimized builds; the checked linker enforces the object limit.
use super::*;

pub(super) fn call(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
) -> VmResult<Option<Value>> {
    if e.name == "CreateInstance" {
        return vm.array_create_instance(e, args);
    }
    if e.name == "Empty" && args.is_empty() && e.method_args.len() == 1 {
        return Ok(Some(Value::Object(
            vm.make_array(e.method_args[0].clone(), vec![])?,
        )));
    }
    if e.name == ".ctor" {
        if vm.compound_elements.get(&e.owner).map(|(_, kind)| *kind)
            == Some(CompoundTypeKind::Array(1))
        {
            return Err(Error::Unsupported(
                "rank-one multidimensional array construction requires distinct vector storage metadata"
                    .into(),
            )
            .into());
        }
        let (element, rank) = vm
            .array_types
            .get(&e.owner)
            .cloned()
            .ok_or_else(|| invalid("unknown array constructor type"))?;
        let dimensions = &args[1..];
        let dimension = |value: &Value| -> Result<usize> {
            usize::try_from(value.as_i32()?)
                .map_err(|_| managed("System.OverflowException", "negative array dimension"))
        };
        let mut lengths = Vec::new();
        let mut lower_bounds = Vec::new();
        if dimensions.len() == rank {
            for length in dimensions {
                lengths.push(dimension(length)?);
                lower_bounds.push(0);
            }
        } else if dimensions.len() == rank * 2 {
            for pair in dimensions.chunks_exact(2) {
                lower_bounds.push(pair[0].as_i32()? as isize);
                lengths.push(dimension(&pair[1])?);
            }
        } else {
            return Err(unsupported(e));
        }
        let count = lengths
            .iter()
            .try_fold(1usize, |n, v| n.checked_mul(*v))
            .ok_or_else(|| managed("System.OutOfMemoryException", "array dimensions overflow"))?;
        let initial = vm.default_value(&element)?;
        vm.heap.check_array_replacement_for_type(
            args[0].as_object()?,
            &element,
            count,
            lengths.len(),
            &initial,
        )?;
        let mut elements = Vec::new();
        elements
            .try_reserve_exact(count)
            .map_err(|_| managed("System.OutOfMemoryException", "array allocation failed"))?;
        elements.resize(count, initial);
        vm.heap.replace_data(
            args[0].as_object()?,
            ObjectData::Array {
                element_type: element,
                lengths,
                lower_bounds,
                elements: elements.into(),
            },
        )?;
        return Ok(None);
    }
    if matches!(e.name.as_str(), "Copy" | "ConstrainedCopy") && !e.signature.has_this {
        let (source, source_index, destination, destination_index, count) = match args {
            [source, destination, count] => {
                (source, 0isize, destination, 0isize, native_count(count)?)
            }
            [source, si, destination, di, count] => (
                source,
                native_signed(si)?,
                destination,
                native_signed(di)?,
                native_count(count)?,
            ),
            _ => return Err(unsupported(e)),
        };
        let (st, sl, sb, source_values) = vm.array_shape(source)?;
        let (dt, dl, db, destination_values) = vm.array_shape(destination)?;
        if sl.len() != dl.len() {
            return Err(managed(
                "System.RankException",
                "source and destination ranks differ",
            )
            .into());
        }
        let si = if args.len() == 3 {
            0
        } else {
            usize::try_from(
                source_index
                    .checked_sub(sb[0])
                    .ok_or_else(|| range("sourceIndex"))?,
            )
            .map_err(|_| range("sourceIndex"))?
        };
        let di = if args.len() == 3 {
            0
        } else {
            usize::try_from(
                destination_index
                    .checked_sub(db[0])
                    .ok_or_else(|| range("destinationIndex"))?,
            )
            .map_err(|_| range("destinationIndex"))?
        };
        let end = si
            .checked_add(count)
            .filter(|n| *n <= source_values.len())
            .ok_or_else(|| argument("source range exceeds array"))?;
        di.checked_add(count)
            .filter(|n| *n <= destination_values.len())
            .ok_or_else(|| argument("destination range exceeds array"))?;
        let mut values = Vec::with_capacity(count);
        for value in &source_values[si..end] {
            values.push(vm.array_convert(value.clone(), &st, &dt)?);
        }
        if let ObjectData::Array { elements, .. } = vm.heap.get_mut(destination.as_object()?)? {
            for (offset, value) in values.into_iter().enumerate() {
                elements.set(di + offset, value)?;
            }
        }
        return Ok(None);
    }
    if e.name == "Clear" && !e.signature.has_this && args.len() == 3 {
        let (element, _, lower, values) = vm.array_shape(&args[0])?;
        let start = native_signed(&args[1])?
            .checked_sub(lower[0])
            .and_then(|i| usize::try_from(i).ok())
            .ok_or_else(|| range("index"))?;
        let end = start
            .checked_add(native_count(&args[2])?)
            .filter(|n| *n <= values.len())
            .ok_or_else(|| argument("range exceeds array"))?;
        let default = vm.default_value(&element)?;
        if let ObjectData::Array { elements, .. } = vm.heap.get_mut(args[0].as_object()?)? {
            elements.fill(start, end - start, &default)?;
        }
        return Ok(None);
    }
    if !e.signature.has_this {
        return Err(unsupported(e));
    }
    let object = args[0].as_object()?;
    let (element, lengths, lower_bounds, values) = vm.array_shape(&args[0])?;
    match e.name.as_str() {
        "get_Length" if args.len() == 1 => Ok(Some(Value::I32(count_i32(values.len())?))),
        "get_LongLength" if args.len() == 1 => Ok(Some(Value::I64(values.len() as i64))),
        "get_Rank" if args.len() == 1 => Ok(Some(Value::I32(count_i32(lengths.len())?))),
        "GetLength" | "GetLongLength" | "GetLowerBound" | "GetUpperBound" if args.len() == 2 => {
            let dim = index(&args[1])
                .map_err(|_| managed("System.IndexOutOfRangeException", "invalid dimension"))?;
            if dim >= lengths.len() {
                return Err(managed("System.IndexOutOfRangeException", "invalid dimension").into());
            }
            let n = match e.name.as_str() {
                "GetLowerBound" => lower_bounds[dim] as i64,
                "GetUpperBound" => lower_bounds[dim] as i64 + lengths[dim] as i64 - 1,
                _ => lengths[dim] as i64,
            };
            if e.name == "GetUpperBound" {
                // An empty array at Int32.MinValue has a wrapped upper
                // bound of Int32.MaxValue in the CLR array contract.
                Ok(Some(Value::I32(n as i32)))
            } else if e.name == "GetLongLength" {
                Ok(Some(Value::I64(n)))
            } else {
                Ok(Some(Value::I32(i32::try_from(n).map_err(|_| {
                    managed("System.OverflowException", "dimension exceeds Int32")
                })?)))
            }
        }
        "Get" | "Set" | "Address" | "GetValue" | "SetValue" => {
            let set = e.name == "Set" || e.name == "SetValue";
            let (indices, value) = if e.name == "SetValue" {
                (&args[2..], Some(args[1].clone()))
            } else if e.name == "Set" {
                (&args[1..args.len() - 1], args.last().cloned())
            } else {
                (&args[1..], None)
            };
            let indices = if indices.len() == 1 && matches!(indices[0], Value::Object(_)) {
                vm.array_elements(&indices[0])?
            } else {
                indices.to_vec()
            };
            let at = flat_index(&lengths, &lower_bounds, &indices)?;
            if set {
                let mut value = value.ok_or_else(|| invalid("array setter missing value"))?;
                if e.name == "SetValue" {
                    value = vm.unbox_for_type(value, &element)?;
                }
                if !vm.value_fits(&value, &element)? {
                    return Err(managed(
                        "System.ArrayTypeMismatchException",
                        "array element type mismatch",
                    )
                    .into());
                }
                if let ObjectData::Array { elements, .. } = vm.heap.get_mut(object)? {
                    elements.set(at, value)?;
                }
                Ok(None)
            } else if e.name == "Address" {
                Ok(Some(Value::ByRef(ManagedByRef::ArrayElement {
                    array: object,
                    index: at,
                })))
            } else if e.name == "GetValue" {
                Ok(Some(vm.box_for_type(values[at].clone(), &element)?))
            } else {
                Ok(Some(values[at].clone()))
            }
        }
        "Clone" if args.len() == 1 => {
            let copy = vm.heap.allocate(ObjectData::Array {
                element_type: element,
                lengths,
                lower_bounds,
                elements: values.into(),
            })?;
            Ok(Some(Value::Object(copy)))
        }
        "GetEnumerator" if args.len() == 1 => vm.new_enumerator(e, object, false),
        _ => Err(unsupported(e)),
    }
}
