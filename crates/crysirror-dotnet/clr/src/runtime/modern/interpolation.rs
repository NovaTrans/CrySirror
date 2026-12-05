//! UTF-16 interpolation handler used by current Roslyn with modern references,
//! even when older source language syntax is explicitly selected.
use super::*;

const HANDLER_TEXT: u32 = 0xfb00_0501;

impl Runtime {
    pub(super) fn interpolation_default_value(&self, ty: &TypeHandle) -> Value {
        Value::Struct(Box::new(StructValue {
            ty: ty.clone(),
            fields: crate::value::FieldMap::from_iter([(field(ty, HANDLER_TEXT), Value::Null)]),
        }))
    }

    pub(super) fn interpolation_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> VmResult<Option<Value>> {
        if !e.signature.has_this || args.is_empty() {
            return Err(unsupported(e));
        }
        if e.name == ".ctor" && args.len() == 3 {
            if args[1].as_i32()? < 0 || args[2].as_i32()? < 0 {
                return Err(range_error("interpolation capacity").into());
            }
            let value = self.interpolation_default_value(&e.owner);
            self.write_modern_value(&args[0], value)?;
            return Ok(None);
        }
        let mut record = self.modern_record(&args[0])?;
        let stored = record
            .fields
            .get(&field(&record.ty, HANDLER_TEXT))
            .ok_or_else(|| invalid("uninitialized interpolation handler"))?;
        let mut text = if matches!(stored, Value::Null) {
            vec![]
        } else {
            self.string_value(stored)?
        };
        match e.name.as_str() {
            "AppendLiteral" if args.len() == 2 => text.extend(self.string_value(&args[1])?),
            "AppendFormatted" if (2..=4).contains(&args.len()) => {
                let key = self.external_key(e)?;
                let mut formatted = if let Some(ty) = e.method_args.first() {
                    self.modern_text(&args[1], ty)?
                } else if key
                    .parameter_types
                    .first()
                    .is_some_and(|name| name.starts_with("System.ReadOnlySpan"))
                {
                    self.span_char_text(&args[1])?
                } else {
                    self.intrinsic_text(&args[1], true)?
                };
                let mut alignment = 0i32;
                for (index, parameter) in key.parameter_types.iter().enumerate().skip(1) {
                    if parameter == "System.Int32" {
                        alignment = args[index + 1].as_i32()?;
                    } else if parameter == "System.String" {
                        if !matches!(args[index + 1], Value::Null)
                            && !self.string_value(&args[index + 1])?.is_empty()
                        {
                            return Err(Error::Unsupported("interpolation format specifiers require additional IFormattable support".into()).into());
                        }
                    } else {
                        return Err(unsupported(e));
                    }
                }
                let width = alignment.unsigned_abs() as usize;
                if width > i32::MAX as usize {
                    return Err(range_error("alignment").into());
                }
                let padding = width.saturating_sub(formatted.len());
                text.try_reserve(formatted.len().saturating_add(padding))
                    .map_err(|_| {
                        managed(
                            "System.OutOfMemoryException",
                            "interpolated string allocation",
                        )
                    })?;
                if alignment > 0 {
                    text.extend(std::iter::repeat_n(32, padding));
                }
                text.append(&mut formatted);
                if alignment < 0 {
                    text.extend(std::iter::repeat_n(32, padding));
                }
            }
            "ToStringAndClear" | "ToString" if args.len() == 1 => {
                let object = self.string_utf16(text)?;
                if e.name == "ToStringAndClear" {
                    let value = self.interpolation_default_value(&e.owner);
                    self.write_modern_value(&args[0], value)?;
                }
                return Ok(Some(Value::Object(object)));
            }
            _ => return Err(unsupported(e)),
        }
        let value = Value::Object(self.string_utf16(text)?);
        record.fields.insert(field(&record.ty, HANDLER_TEXT), value);
        self.write_modern_value(&args[0], Value::Struct(Box::new(record)))?;
        Ok(None)
    }
}
