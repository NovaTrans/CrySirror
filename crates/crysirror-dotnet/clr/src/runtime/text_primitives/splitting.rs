use super::*;

enum Separators {
    White,
    Units(Vec<u16>),
    Strings(Vec<Vec<u16>>),
}

impl Runtime {
    pub(super) fn text_split_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        p: &[&str],
        r: &str,
    ) -> VmResult<Option<Value>> {
        const OPTIONS: &str = "System.StringSplitOptions";
        if !e.signature.has_this
            || r != "System.String[]"
            || !matches!(
                p,
                ["System.Char", OPTIONS]
                    | ["System.Char", "System.Int32", OPTIONS]
                    | ["System.Char[]"]
                    | ["System.Char[]", "System.Int32"]
                    | ["System.Char[]", OPTIONS]
                    | ["System.Char[]", "System.Int32", OPTIONS]
                    | ["System.String", OPTIONS]
                    | ["System.String", "System.Int32", OPTIONS]
                    | ["System.String[]", OPTIONS]
                    | ["System.String[]", "System.Int32", OPTIONS]
            )
        {
            return Err(unsupported(e));
        }
        if matches!(args[0], Value::Null) {
            return Err(managed("System.NullReferenceException", "string receiver is null").into());
        }
        let count = if p.get(1) == Some(&"System.Int32") {
            args[2].as_i32()?
        } else {
            i32::MAX
        };
        if count < 0 {
            return Err(
                self.completion_parameter_error("System.ArgumentOutOfRangeException", "count")
            );
        }
        let options = if p.last() == Some(&OPTIONS) {
            args.last().unwrap().as_i32()?
        } else {
            0
        };
        if options & !3 != 0 {
            return Err(self.completion_parameter_error("System.ArgumentException", "options"));
        }
        let text = self.string_value(&args[0])?;
        self.text_work(text.len())?;
        let trim = |mut start: usize, mut end: usize| {
            if options & 2 != 0 {
                while start < end && whitespace(u32::from(text[start])) {
                    start += 1
                }
                while end > start && whitespace(u32::from(text[end - 1])) {
                    end -= 1
                }
            }
            (start, end)
        };
        let remove_empty = options & 1 != 0;
        let mut ranges = Vec::new();
        let mut matched_separator = false;
        if count == 0 {
            return self
                .arr_empty(&TypeHandle::builtin(14))
                .map(Some)
                .map_err(Into::into);
        }
        if count == 1 || text.is_empty() {
            let range = trim(0, text.len());
            if range.0 != range.1 || !remove_empty {
                ranges.push(range)
            }
        } else {
            let separators = match p[0] {
                "System.Char" => Separators::Units(vec![args[1].as_i32()? as u16]),
                "System.String" => Separators::Strings(if matches!(args[1], Value::Null) {
                    Vec::new()
                } else {
                    let text = self.string_value(&args[1])?;
                    if text.is_empty() {
                        Vec::new()
                    } else {
                        vec![text]
                    }
                }),
                "System.Char[]" | "System.String[]" => {
                    if matches!(args[1], Value::Null) {
                        Separators::White
                    } else {
                        let element =
                            TypeHandle::builtin(if p[0] == "System.Char[]" { 3 } else { 14 });
                        let values = match self.heap.get(args[1].as_object()?)? {
                            ObjectData::Array {
                                element_type,
                                lengths,
                                lower_bounds,
                                elements,
                            } if *element_type == element
                                && lengths.len() == 1
                                && lower_bounds == &[0] =>
                            {
                                elements.to_vec()
                            }
                            _ => return Err(invalid("split separator array type").into()),
                        };
                        if values.is_empty() {
                            Separators::White
                        } else if p[0] == "System.Char[]" {
                            Separators::Units(
                                values
                                    .iter()
                                    .map(|v| v.as_i32().map(|n| n as u16))
                                    .collect::<Result<Vec<_>>>()?,
                            )
                        } else {
                            let mut strings = Vec::new();
                            for value in values.iter() {
                                if !matches!(value, Value::Null) {
                                    let units = self.string_value(&value)?;
                                    if !units.is_empty() {
                                        strings.push(units)
                                    }
                                }
                            }
                            Separators::Strings(strings)
                        }
                    }
                }
                _ => return Err(unsupported(e)),
            };
            let factor = match &separators {
                Separators::White => 1,
                Separators::Units(units) => units.len().max(1),
                Separators::Strings(values) => values.iter().map(Vec::len).sum::<usize>().max(1),
            };
            self.text_work(text.len().saturating_mul(factor))?;
            let mut positions = Vec::new();
            let mut at = 0;
            while at < text.len() {
                let length = match &separators {
                    Separators::White => usize::from(whitespace(u32::from(text[at]))),
                    Separators::Units(units) => usize::from(units.contains(&text[at])),
                    Separators::Strings(values) => values
                        .iter()
                        .find(|value| text[at..].starts_with(value))
                        .map(Vec::len)
                        .unwrap_or(0),
                };
                if length != 0 {
                    positions.try_reserve(1).map_err(|_| {
                        managed("System.OutOfMemoryException", "split separator positions")
                    })?;
                    positions.push((at, length));
                    at += length
                } else {
                    at += 1
                }
            }
            matched_separator = !positions.is_empty();
            let mut current = 0;
            let mut i = 0;
            while i < positions.len() {
                let (position, length) = positions[i];
                let range = trim(current, position);
                if range.0 != range.1 || !remove_empty {
                    ranges.try_reserve(1).map_err(|_| {
                        managed("System.OutOfMemoryException", "split result ranges")
                    })?;
                    ranges.push(range)
                }
                current = position + length;
                i += 1;
                if ranges.len() == count as usize - 1 {
                    if remove_empty {
                        while i < positions.len() {
                            let (position, length) = positions[i];
                            let range = trim(current, position);
                            if range.0 != range.1 {
                                break;
                            }
                            current = position + length;
                            i += 1;
                        }
                    }
                    break;
                }
            }
            let range = trim(current, text.len());
            if range.0 != range.1 || !remove_empty {
                ranges
                    .try_reserve(1)
                    .map_err(|_| managed("System.OutOfMemoryException", "split result ranges"))?;
                ranges.push(range)
            }
        }
        // CoreCLR's single-value/zero-count fast paths reuse Array.Empty, but
        // post-processing real splits resizes an allocated array. Even if
        // every entry is removed, that zero-length result has its own identity.
        if ranges.is_empty() && !matched_separator {
            return self
                .arr_empty(&TypeHandle::builtin(14))
                .map(Some)
                .map_err(Into::into);
        }
        self.heap.check_array_allocation_for_type(
            &TypeHandle::builtin(14),
            ranges.len(),
            1,
            &Value::Null,
        )?;
        let mut values = Vec::new();
        values
            .try_reserve_exact(ranges.len())
            .map_err(|_| managed("System.OutOfMemoryException", "split array"))?;
        for (start, end) in ranges {
            let value = if start == 0 && end == text.len() {
                args[0].clone()
            } else if start == end {
                Value::Object(self.text_empty_string()?)
            } else {
                Value::Object(self.string_utf16(text[start..end].to_vec())?)
            };
            self.transient_roots.push(value.clone());
            values.push(value);
        }
        Ok(Some(Value::Object(
            self.make_array(TypeHandle::builtin(14), values)?,
        )))
    }
}
