use super::*;

impl Runtime {
    pub(super) fn rune_value(&mut self, point: u32) -> Value {
        let ty = self.builtin_type(RUNE);
        Value::Struct(Box::new(StructValue {
            ty: ty.clone(),
            fields: crate::value::FieldMap::from_iter([(
                field(&ty, SCALAR),
                Value::I32(point as i32),
            )]),
        }))
    }
    fn rune_point(&self, value: &Value) -> Result<u32> {
        let record = self.text_record(value)?;
        if !record.ty.is_builtin()
            || self.base_type_name(&record.ty)? != RUNE
            || !record.ty.generic_args.is_empty()
        {
            return Err(invalid("expected Rune"));
        }
        let point = record
            .fields
            .get(&field(&record.ty, SCALAR))
            .map(Value::as_i32)
            .transpose()?
            .unwrap_or(0) as u32;
        if !valid(point) {
            return Err(invalid("Rune contains invalid scalar"));
        }
        Ok(point)
    }
    pub(super) fn text_rune_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        p: &[&str],
        r: &str,
    ) -> VmResult<Option<Value>> {
        let mut method = e.name.as_str();
        let this = e.signature.has_this;
        let offset = usize::from(this);
        let declared = self.base_type_name(&e.owner)?;
        if declared != RUNE {
            // Explicit interface implementations format a single scalar. The original
            // ignores the format and provider and uses the same atomic span encoding.
            let accepted = match declared.as_str() {
                "System.IFormattable" if method == "ToString" => {
                    p == ["System.String", "System.IFormatProvider"] && r == "System.String"
                }
                "System.ISpanFormattable" | "System.IUtf8SpanFormattable"
                    if method == "TryFormat" =>
                {
                    let wide = declared == "System.ISpanFormattable";
                    method = if wide {
                        "TryEncodeToUtf16"
                    } else {
                        "TryEncodeToUtf8"
                    };
                    p == [
                        if wide {
                            "System.Span`1[System.Char]"
                        } else {
                            "System.Span`1[System.Byte]"
                        },
                        "System.Int32&",
                        "System.ReadOnlySpan`1[System.Char]",
                        "System.IFormatProvider",
                    ] && r == "System.Boolean"
                }
                "System.IComparable" => method == "CompareTo" && p == ["System.Object"],
                "System.IComparable`1" => {
                    method == "CompareTo" && e.owner.generic_args == [self.builtin_type(RUNE)]
                }
                "System.IEquatable`1" => {
                    method == "Equals" && e.owner.generic_args == [self.builtin_type(RUNE)]
                }
                _ => false,
            };
            if !this || !accepted {
                return Err(unsupported(e));
            }
        }
        let constructor = this && method == ".ctor" && r == "System.Void";
        let create = !this && method == "op_Explicit" && r == RUNE;
        let try_create = !this && method == "TryCreate" && r == "System.Boolean";
        let inputs = if try_create && p.last() == Some(&"System.Text.Rune&") {
            &p[..p.len() - 1]
        } else {
            p
        };
        if (constructor || create || try_create)
            && (inputs == ["System.Char"]
                || inputs == ["System.Int32"]
                || inputs == ["System.UInt32"]
                || inputs == ["System.Char", "System.Char"] && !create)
        {
            if try_create && inputs.len() == p.len() {
                return Err(unsupported(e));
            }
            let point = if inputs.len() == 2 {
                let a = args[offset].as_i32()? as u16;
                let b = args[offset + 1].as_i32()? as u16;
                if try_create {
                    pair(a, b)
                } else {
                    Some(self.text_pair(a, b)?)
                }
            } else {
                let point = if inputs[0] == "System.Char" {
                    u32::from(args[offset].as_i32()? as u16)
                } else {
                    args[offset].as_i32()? as u32
                };
                if valid(point) {
                    Some(point)
                } else if try_create {
                    None
                } else {
                    return Err(self.completion_parameter_error(
                        "System.ArgumentOutOfRangeException",
                        if inputs[0] == "System.Char" {
                            "ch"
                        } else {
                            "value"
                        },
                    ));
                }
            };
            let value = self.rune_value(point.unwrap_or(0));
            if constructor {
                self.text_write(&args[0], value)?;
                return Ok(None);
            }
            if try_create {
                self.text_out(args.last().unwrap(), value)?;
                return Ok(Some(Value::I32(i32::from(point.is_some()))));
            }
            return Ok(Some(value));
        }
        if !this {
            if method == "get_ReplacementChar" && p.is_empty() && r == RUNE {
                return Ok(Some(self.rune_value(0xfffd)));
            }
            if method == "IsValid"
                && (p == ["System.Int32"] || p == ["System.UInt32"])
                && r == "System.Boolean"
            {
                return Ok(Some(Value::I32(i32::from(valid(args[0].as_i32()? as u32)))));
            }
            if matches!(method, "GetRuneAt" | "TryGetRuneAt")
                && (p == ["System.String", "System.Int32"] && method == "GetRuneAt" && r == RUNE
                    || p == ["System.String", "System.Int32", "System.Text.Rune&"]
                        && method == "TryGetRuneAt"
                        && r == "System.Boolean")
            {
                let (object, index) = self.text_index(&args[0], args[1].as_i32()?, "input")?;
                let point = at(self.text_units(object)?, index);
                if method == "TryGetRuneAt" {
                    let value = self.rune_value(if valid(point) { point } else { 0 });
                    self.text_out(&args[2], value)?;
                    return Ok(Some(Value::I32(i32::from(valid(point)))));
                }
                if !valid(point) {
                    return Err(
                        self.completion_parameter_error("System.ArgumentException", "index")
                    );
                }
                return Ok(Some(self.rune_value(point)));
            }
            if p == [RUNE, RUNE] && r == "System.Boolean" {
                let a = self.rune_point(&args[0])?;
                let b = self.rune_point(&args[1])?;
                let value = match method {
                    "op_Equality" => a == b,
                    "op_Inequality" => a != b,
                    "op_LessThan" => a < b,
                    "op_LessThanOrEqual" => a <= b,
                    "op_GreaterThan" => a > b,
                    "op_GreaterThanOrEqual" => a >= b,
                    _ => return Err(unsupported(e)),
                };
                return Ok(Some(Value::I32(i32::from(value))));
            }
            if p == [RUNE]
                && (method == "GetUnicodeCategory" && r == CATEGORY
                    || method == "GetNumericValue" && r == "System.Double"
                    || r == "System.Boolean"
                        && matches!(
                            method,
                            "IsControl"
                                | "IsDigit"
                                | "IsLetter"
                                | "IsLetterOrDigit"
                                | "IsLower"
                                | "IsNumber"
                                | "IsPunctuation"
                                | "IsSeparator"
                                | "IsSymbol"
                                | "IsUpper"
                                | "IsWhiteSpace"
                        ))
            {
                let point = self.rune_point(&args[0])?;
                return Ok(Some(match method {
                    "GetUnicodeCategory" => Value::I32(i32::from(unicode_data::category(point))),
                    "GetNumericValue" => Value::F64(unicode_data::numeric(point)),
                    _ => Value::I32(i32::from(classify(method, point).unwrap())),
                }));
            }
            if r == RUNE
                && (matches!(method, "ToUpperInvariant" | "ToLowerInvariant") && p == [RUNE]
                    || matches!(method, "ToUpper" | "ToLower")
                        && p == [RUNE, "System.Globalization.CultureInfo"])
            {
                let culture = if p.len() == 2 { Some(&args[1]) } else { None };
                if culture.is_some_and(|v| matches!(v, Value::Null)) {
                    return Err(
                        self.completion_parameter_error("System.ArgumentNullException", "culture")
                    );
                }
                let point = self.rune_point(&args[0])?;
                let result = self.globalization_change_case_scalar(
                    point,
                    method.starts_with("ToUpper"),
                    culture,
                    method.ends_with("Invariant"),
                )?;
                return Ok(Some(self.rune_value(result)));
            }
            if r == STATUS
                && p.len() == 3
                && p[1..] == ["System.Text.Rune&", "System.Int32&"]
                && matches!(
                    method,
                    "DecodeFromUtf16"
                        | "DecodeLastFromUtf16"
                        | "DecodeFromUtf8"
                        | "DecodeLastFromUtf8"
                )
            {
                let wide = method.ends_with("Utf16");
                let last = method.starts_with("DecodeLast");
                if p[0]
                    != if wide {
                        "System.ReadOnlySpan`1[System.Char]"
                    } else {
                        "System.ReadOnlySpan`1[System.Byte]"
                    }
                {
                    return Err(unsupported(e));
                }
                let rune = self.builtin_type(RUNE);
                self.text_span_output(&args[1], &rune)?;
                self.text_span_output(&args[2], &TypeHandle::builtin(8))?;
                let input = self.text_span_read(&args[0], if wide { 3 } else { 5 }, last)?;
                let (status, point, consumed) = if wide {
                    encoding::decode_utf16(
                        &input.iter().map(|&v| v as u16).collect::<Vec<_>>(),
                        last,
                    )
                } else {
                    let bytes = input.iter().map(|&v| v as u8).collect::<Vec<_>>();
                    if last {
                        encoding::decode_last_utf8(&bytes)
                    } else {
                        encoding::decode_utf8(&bytes)
                    }
                };
                let value = self.rune_value(point);
                self.text_out(&args[1], value)?;
                self.text_out(&args[2], Value::I32(consumed as i32))?;
                return Ok(Some(Value::I32(status)));
            }
            return Err(unsupported(e));
        }
        // Validate the complete member shape before reading or changing a receiver.
        let p = match declared.as_str() {
            "System.IFormattable" => &p[..0],
            "System.ISpanFormattable" | "System.IUtf8SpanFormattable" => &p[..2],
            _ => p,
        };
        let property = p.is_empty()
            && (r == "System.Int32"
                && matches!(
                    method,
                    "get_Value"
                        | "get_Plane"
                        | "get_Utf16SequenceLength"
                        | "get_Utf8SequenceLength"
                        | "GetHashCode"
                )
                || r == "System.Boolean" && matches!(method, "get_IsAscii" | "get_IsBmp")
                || r == "System.String" && method == "ToString");
        let compare = matches!(method, "Equals" | "CompareTo")
            && (p == [RUNE] || p == ["System.Object"])
            && r == if method == "Equals" {
                "System.Boolean"
            } else {
                "System.Int32"
            };
        let encode = matches!(
            method,
            "EncodeToUtf16" | "EncodeToUtf8" | "TryEncodeToUtf16" | "TryEncodeToUtf8"
        ) && (p.len() == 1 && r == "System.Int32" && !method.starts_with("Try")
            || p.len() == 2
                && p[1] == "System.Int32&"
                && r == "System.Boolean"
                && method.starts_with("Try"))
            && p[0]
                == if method.ends_with("Utf16") {
                    "System.Span`1[System.Char]"
                } else {
                    "System.Span`1[System.Byte]"
                };
        if !property && !compare && !encode {
            return Err(unsupported(e));
        }
        let point = self.rune_point(&args[0])?;
        if property {
            return Ok(Some(match method {
                "get_Value" | "GetHashCode" => Value::I32(point as i32),
                "get_Plane" => Value::I32((point >> 16) as i32),
                "get_Utf16SequenceLength" => Value::I32(if point < 0x10000 { 1 } else { 2 }),
                "get_Utf8SequenceLength" => Value::I32(encoding::utf8(point).len() as i32),
                "get_IsAscii" => Value::I32(i32::from(point < 0x80)),
                "get_IsBmp" => Value::I32(i32::from(point < 0x10000)),
                "ToString" => Value::Object(self.string_utf16(encoding::utf16(point))?),
                _ => return Err(unsupported(e)),
            }));
        }
        if compare {
            let other = if p[0] == RUNE {
                Some(self.rune_point(&args[1])?)
            } else if matches!(args[1], Value::Null) {
                None
            } else {
                let ty = self.value_type(&args[1])?;
                if ty.is_builtin() && self.base_type_name(&ty)? == RUNE {
                    Some(self.rune_point(&args[1])?)
                } else {
                    if method == "CompareTo" {
                        return Err(
                            managed("System.ArgumentException", "Object must be a Rune.").into(),
                        );
                    }
                    None
                }
            };
            return Ok(Some(Value::I32(if method == "Equals" {
                i32::from(other == Some(point))
            } else {
                other.map(|v| point as i32 - v as i32).unwrap_or(1)
            })));
        }
        if method.starts_with("Try") {
            self.text_span_output(&args[2], &TypeHandle::builtin(8))?;
        }
        let wide = method.ends_with("Utf16");
        let units = if wide {
            encoding::utf16(point)
                .into_iter()
                .map(u32::from)
                .collect::<Vec<_>>()
        } else {
            encoding::utf8(point).into_iter().map(u32::from).collect()
        };
        let success = self.text_span_write(&args[1], if wide { 3 } else { 5 }, &units)?;
        if method.starts_with("Try") {
            self.text_out(
                &args[2],
                Value::I32(if success { units.len() as i32 } else { 0 }),
            )?;
            return Ok(Some(Value::I32(i32::from(success))));
        }
        if !success {
            return Err(self.completion_parameter_error("System.ArgumentException", "destination"));
        }
        Ok(Some(Value::I32(units.len() as i32)))
    }
}
