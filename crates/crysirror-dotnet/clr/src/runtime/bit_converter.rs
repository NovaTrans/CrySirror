//! Native-endian scalar bit conversion over managed arrays and spans. Floating
//! conversions preserve payload bits; these are reinterpretations, not casts.
use super::*;

fn scalar(sig: &TypeSig) -> Option<(u32, usize)> {
    Some(match sig {
        TypeSig::Bool => (2, 1),
        TypeSig::Char => (3, 2),
        TypeSig::I2 => (6, 2),
        TypeSig::U2 => (7, 2),
        TypeSig::I4 => (8, 4),
        TypeSig::U4 => (9, 4),
        TypeSig::I8 => (10, 8),
        TypeSig::U8 => (11, 8),
        TypeSig::R4 => (12, 4),
        TypeSig::R8 => (13, 8),
        _ => return None,
    })
}
fn named_scalar(name: &str) -> Option<TypeSig> {
    Some(match name {
        "ToBoolean" => TypeSig::Bool,
        "ToChar" => TypeSig::Char,
        "ToInt16" => TypeSig::I2,
        "ToUInt16" => TypeSig::U2,
        "ToInt32" => TypeSig::I4,
        "ToUInt32" => TypeSig::U4,
        "ToInt64" => TypeSig::I8,
        "ToUInt64" => TypeSig::U8,
        "ToSingle" => TypeSig::R4,
        "ToDouble" => TypeSig::R8,
        _ => return None,
    })
}
fn byte_array(sig: &TypeSig) -> bool {
    *sig == TypeSig::SzArray(Box::new(TypeSig::U1))
}
fn unsupported(e: &ExternalMethod) -> Trap {
    Error::Unsupported(format!(
        "BitConverter overload {} {:?}",
        e.name, e.signature
    ))
    .into()
}
fn encoded(token: u32, value: &Value) -> Result<Vec<u8>> {
    Ok(match token {
        2 => vec![u8::from(value.as_i32()? != 0)],
        3 | 6 | 7 => (value.as_i32()? as u16).to_ne_bytes().to_vec(),
        8 | 9 => (value.as_i32()? as u32).to_ne_bytes().to_vec(),
        10 | 11 => (value.as_i64()? as u64).to_ne_bytes().to_vec(),
        12 => match value {
            Value::F32(n) => n.to_ne_bytes().to_vec(),
            Value::F64(n) => (*n as f32).to_ne_bytes().to_vec(),
            _ => return Err(invalid("Single bits require a floating value")),
        },
        13 => match value {
            Value::F64(n) => n.to_ne_bytes().to_vec(),
            Value::F32(n) => f64::from(*n).to_ne_bytes().to_vec(),
            _ => return Err(invalid("Double bits require a floating value")),
        },
        _ => return Err(invalid("unknown BitConverter scalar")),
    })
}
fn decoded(token: u32, bytes: &[u8]) -> Value {
    match token {
        2 => Value::I32(i32::from(bytes[0] != 0)),
        3 | 7 => Value::I32(u16::from_ne_bytes(bytes.try_into().unwrap()) as i32),
        6 => Value::I32(i16::from_ne_bytes(bytes.try_into().unwrap()) as i32),
        8 | 9 => Value::I32(i32::from_ne_bytes(bytes.try_into().unwrap())),
        10 | 11 => Value::I64(i64::from_ne_bytes(bytes.try_into().unwrap())),
        12 => Value::F32(f32::from_ne_bytes(bytes.try_into().unwrap())),
        13 => Value::F64(f64::from_ne_bytes(bytes.try_into().unwrap())),
        _ => unreachable!(),
    }
}
impl Runtime {
    pub(crate) fn bit_converter_field(
        &mut self,
        owner: &TypeHandle,
        name: &str,
    ) -> Result<Option<(FieldHandle, TypeHandle)>> {
        if self.base_type_name(owner)? != "System.BitConverter" || name != "IsLittleEndian" {
            return Ok(None);
        }
        let handle = FieldHandle::new(usize::MAX, 0xf990_0001, owner.clone());
        self.statics.insert(
            handle.clone(),
            Value::I32(i32::from(cfg!(target_endian = "little"))),
        );
        Ok(Some((handle, TypeHandle::builtin(2))))
    }
    fn bit_span_signature(&mut self, e: &ExternalMethod, sig: &TypeSig, read_only: bool) -> bool {
        if !matches!(sig,TypeSig::GenericInst{is_value_type:true,args,..} if args == &[TypeSig::U1])
        {
            return false;
        }
        self.resolve_sig(e.assembly, sig, &[], &[])
            .ok()
            .is_some_and(|ty| {
                ty.is_builtin()
                    && self.base_type_name(&ty).ok().as_deref()
                        == Some(if read_only {
                            "System.ReadOnlySpan`1"
                        } else {
                            "System.Span`1"
                        })
                    && ty.generic_args == [TypeHandle::builtin(5)]
            })
    }
    fn bit_half_signature(&mut self, e: &ExternalMethod, sig: &TypeSig) -> bool {
        matches!(sig, TypeSig::ValueType(_))
            && self.resolve_sig(e.assembly, sig, &[], &[]).ok().is_some_and(|ty| {
                ty.is_builtin() && self.base_type_name(&ty).ok().as_deref() == Some("System.Half")
            })
    }
    fn bit_decode_half(&mut self, bytes: &[u8]) -> Result<Value> {
        let bits = u16::from_ne_bytes([bytes[0], bytes[1]]);
        numeric_types::scalar_bits(self, "System.Half", u128::from(bits))
    }
    fn bit_byte_elements(&self, array: &Value) -> Result<&crate::value::Elements> {
        match self.heap.get(array.as_object()?)? {
            ObjectData::Array {
                element_type,
                lengths,
                lower_bounds,
                elements,
            } if *element_type == TypeHandle::builtin(5)
                && lengths.len() == 1
                && lower_bounds == &[0] =>
            {
                Ok(elements)
            }
            _ => Err(invalid("BitConverter requires Byte[]")),
        }
    }
    pub(crate) fn bit_converter_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> Option<VmResult<Option<Value>>> {
        if !e.owner.is_builtin()
            || self.base_type_name(&e.owner).ok()?.as_str() != "System.BitConverter"
        {
            return None;
        }
        Some((|| {
            if e.signature.has_this
                || e.signature.explicit_this
                || e.signature.generic_arity != 0
                || e.signature.calling_convention != 0
                || e.signature.sentinel.is_some()
                || !e.method_args.is_empty()
                || !e.owner.generic_args.is_empty()
                || args.len() != e.signature.params.len()
            {
                return Err(unsupported(e));
            }
            let p = &e.signature.params;
            let result = &e.signature.return_type;
            if e.name == "GetBytes" && p.len() == 1 && byte_array(result) {
                let bytes = if self.bit_half_signature(e, &p[0]) {
                    numeric_types::half_bits(self, &args[0])?.to_ne_bytes().to_vec()
                } else {
                    let (token, _) = scalar(&p[0]).ok_or_else(|| unsupported(e))?;
                    encoded(token, &args[0])?
                };
                let values = bytes
                    .into_iter()
                    .map(|b| Value::I32(i32::from(b)))
                    .collect();
                return Ok(Some(Value::Object(
                    self.make_array(TypeHandle::builtin(5), values)?,
                )));
            }
            if e.name == "TryWriteBytes"
                && p.len() == 2
                && *result == TypeSig::Bool
                && self.bit_span_signature(e, &p[0], false)
            {
                let half = self.bit_half_signature(e, &p[1]);
                let (token, width) = if half { (0, 2) } else {
                    scalar(&p[1]).ok_or_else(|| unsupported(e))?
                };
                let (_, _, _, length) = self.span_parts(&args[0])?;
                if (length as usize) < width {
                    return Ok(Some(Value::I32(0)));
                }
                let bytes = if half {
                    numeric_types::half_bits(self, &args[1])?.to_ne_bytes().to_vec()
                } else {
                    encoded(token, &args[1])?
                };
                let values = bytes
                    .into_iter()
                    .map(|byte| Value::I32(i32::from(byte)))
                    .collect::<Vec<_>>();
                self.span_write_values(&args[0], 0, &values)?;
                return Ok(Some(Value::I32(1)));
            }
            let to_half = e.name == "ToHalf" && self.bit_half_signature(e, result);
            if let Some((token, width)) = if to_half {
                Some((0, 2))
            } else {
                named_scalar(&e.name)
                    .filter(|sig| sig == result)
                    .and_then(|sig| scalar(&sig))
            } {
                let mut buffer = [0; 8];
                let bytes = &mut buffer[..width];
                if p.len() == 2 && byte_array(&p[0]) && p[1] == TypeSig::I4 {
                    if matches!(args[0], Value::Null) {
                        return Err(self
                            .completion_parameter_error("System.ArgumentNullException", "value"));
                    }
                    let data = self.bit_byte_elements(&args[0])?;
                    let start = args[1].as_i32()?;
                    if start < 0 || start as usize >= data.len() {
                        return Err(self.completion_parameter_error(
                            "System.ArgumentOutOfRangeException",
                            "startIndex",
                        ));
                    }
                    if data.len() - (start as usize) < width {
                        return Err(
                            self.completion_parameter_error("System.ArgumentException", "value")
                        );
                    }
                    for (offset, byte) in bytes.iter_mut().enumerate() {
                        *byte = data.get(start as usize + offset).ok_or_else(|| invalid("BitConverter array offset"))?.as_i32()? as u8;
                    }
                } else if p.len() == 1 && self.bit_span_signature(e, &p[0], true) {
                    self.span_validate(&args[0])?;
                    let (span_type, _, _, length) = self.span_parts(&args[0])?;
                    if span_type.generic_args != [TypeHandle::builtin(5)] { return Err(invalid("BitConverter byte span type").into()); }
                    if (length as usize) < width {
                        return Err(self.completion_parameter_error(
                            "System.ArgumentOutOfRangeException",
                            "value",
                        ));
                    }
                    for (offset, byte) in bytes.iter_mut().enumerate() {
                        let address = self.span_element_address(&args[0], offset as i32)?;
                        *byte = self.read_byref(&address)?.as_i32()? as u8;
                    }
                } else {
                    return Err(unsupported(e));
                };
                return Ok(Some(if to_half {
                    self.bit_decode_half(&bytes)?
                } else {
                    decoded(token, &bytes)
                }));
            }
            let bits = match (e.name.as_str(), p.as_slice(), result) {
                ("DoubleToInt64Bits", [TypeSig::R8], TypeSig::I8) => Some((13, 10)),
                ("Int64BitsToDouble", [TypeSig::I8], TypeSig::R8) => Some((10, 13)),
                ("DoubleToUInt64Bits", [TypeSig::R8], TypeSig::U8) => Some((13, 11)),
                ("UInt64BitsToDouble", [TypeSig::U8], TypeSig::R8) => Some((11, 13)),
                ("SingleToInt32Bits", [TypeSig::R4], TypeSig::I4) => Some((12, 8)),
                ("Int32BitsToSingle", [TypeSig::I4], TypeSig::R4) => Some((8, 12)),
                ("SingleToUInt32Bits", [TypeSig::R4], TypeSig::U4) => Some((12, 9)),
                ("UInt32BitsToSingle", [TypeSig::U4], TypeSig::R4) => Some((9, 12)),
                _ => None,
            };
            if let Some((from, to)) = bits {
                return Ok(Some(decoded(to, &encoded(from, &args[0])?)));
            }
            if e.name == "ToString"
                && *result == TypeSig::String
                && (1..=3).contains(&p.len())
                && byte_array(&p[0])
                && p[1..].iter().all(|s| *s == TypeSig::I4)
            {
                if matches!(args[0], Value::Null) {
                    return Err(
                        self.completion_parameter_error("System.ArgumentNullException", "value")
                    );
                }
                let bytes = self.bit_byte_elements(&args[0])?;
                let start = if args.len() > 1 { args[1].as_i32()? } else { 0 };
                if start < 0 || (start as usize >= bytes.len() && start > 0) {
                    return Err(self.completion_parameter_error(
                        "System.ArgumentOutOfRangeException",
                        "startIndex",
                    ));
                }
                let count = if args.len() == 3 {
                    args[2].as_i32()?
                } else {
                    (bytes.len() - start as usize) as i32
                };
                if count < 0 {
                    return Err(self.completion_parameter_error(
                        "System.ArgumentOutOfRangeException",
                        "length",
                    ));
                }
                if count as usize > bytes.len() - start as usize {
                    return Err(
                        self.completion_parameter_error("System.ArgumentException", "value")
                    );
                }
                let mut text = Vec::new();
                let length = (count as usize).checked_mul(3).ok_or_else(|| Error::ResourceLimit("BitConverter string size".into()))?.saturating_sub(1);
                text.try_reserve_exact(length).map_err(|e| Error::ResourceLimit(e.to_string()))?;
                const HEX: &[u8;16] = b"0123456789ABCDEF";
                for offset in 0..count as usize {
                    let byte = bytes.get(start as usize + offset).ok_or_else(|| invalid("BitConverter array offset"))?.as_i32()? as u8;
                    if offset != 0 { text.push(u16::from(b'-')); }
                    text.push(u16::from(HEX[usize::from(byte >> 4)]));
                    text.push(u16::from(HEX[usize::from(byte & 15)]));
                }
                return Ok(Some(Value::Object(self.string_utf16(text)?)));
            }
            Err(unsupported(e))
        })())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn platform_bit_converter_agrees_with_native_memory_endian() {
        let expected = if cfg!(target_endian = "little") {
            [0x78, 0x56, 0x34, 0x12]
        } else {
            [0x12, 0x34, 0x56, 0x78]
        };
        assert_eq!(encoded(8, &Value::I32(0x1234_5678)).unwrap(), expected);
        assert_eq!(decoded(8, &expected), Value::I32(0x1234_5678));
        let nan_bits = 0x7ff8_1234_5678_abcd;
        let bytes = encoded(13, &Value::F64(f64::from_bits(nan_bits))).unwrap();
        let Value::F64(nan) = decoded(13, &bytes) else {
            unreachable!();
        };
        assert_eq!(nan.to_bits(), nan_bits);
        let mut vm = Runtime::new();
        let owner = vm.builtin_type("System.BitConverter");
        let (field, _) = vm
            .bit_converter_field(&owner, "IsLittleEndian")
            .unwrap()
            .unwrap();
        assert_eq!(
            vm.statics[&field],
            Value::I32(i32::from(cfg!(target_endian = "little")))
        );
    }
    #[test]
    fn malformed_bit_converter_overloads_do_not_allocate_or_write() {
        let mut vm = Runtime::new();
        let a = vm
            .load_assembly(include_bytes!(
                "../../tests/fixtures/BitConverterCompletion.dll"
            ))
            .unwrap();
        let tokens: Vec<_> = vm.assemblies[a]
            .member_refs
            .iter()
            .map(|m| m.token)
            .collect();
        let mut count = 0;
        for token in tokens {
            let Ok(CallTarget::External(good)) = vm.resolve_method(a, token, &[], &[]) else {
                continue;
            };
            if vm.base_type_name(&good.owner).unwrap() != "System.BitConverter" {
                continue;
            }
            for variation in 0..10 {
                let mut bad = good.clone();
                match variation {
                    0 => bad.signature.has_this = true,
                    1 => bad.signature.explicit_this = true,
                    2 => bad.signature.generic_arity = 1,
                    3 => bad.method_args.push(TypeHandle::builtin(8)),
                    4 => bad.signature.calling_convention = 5,
                    5 => bad.signature.sentinel = Some(0),
                    6 => bad.owner.generic_args.push(TypeHandle::builtin(8)),
                    7 => bad.signature.return_type = TypeSig::Void,
                    8 => {
                        bad.signature.params[0] =
                            TypeSig::ByRef(Box::new(bad.signature.params[0].clone()))
                    }
                    9 => {
                        bad.signature.params.pop();
                    }
                    _ => unreachable!(),
                }
                let args = vec![Value::Null; good.signature.params.len()];
                let before = vm.heap.stats();
                assert!(
                    matches!(
                        vm.bit_converter_call(&bad, &args),
                        Some(Err(Trap::Error(Error::Unsupported(_))))
                    ),
                    "{bad:?}"
                );
                assert_eq!(vm.heap.stats(), before);
                assert!(vm.transient_roots.is_empty());
                count += 1;
            }
        }
        assert!(count >= 350, "only {count} forged calls were checked");
    }
}
