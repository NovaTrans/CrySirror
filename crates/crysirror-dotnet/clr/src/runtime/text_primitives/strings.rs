use super::*;
impl Runtime {
    pub(super) fn text_enumerator(&mut self, text: Value) -> Value {
        let ty = self.builtin_type(ENUMERATOR);
        let current = self.rune_value(0);
        Value::Struct(Box::new(StructValue {
            ty: ty.clone(),
            fields: crate::value::FieldMap::from_iter([
                (field(&ty, TEXT), text),
                (field(&ty, CURRENT), current),
                (field(&ty, NEXT), Value::I32(0)),
            ]),
        }))
    }
    pub(super) fn text_enumerator_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        p: &[&str],
        r: &str,
        owner: &str,
    ) -> VmResult<Option<Value>> {
        if !e.signature.has_this || !p.is_empty() {
            return Err(unsupported(e));
        }
        let direct = owner == ENUMERATOR;
        let generic = matches!(
            owner,
            "System.Collections.Generic.IEnumerable`1" | "System.Collections.Generic.IEnumerator`1"
        );
        if generic && e.owner.generic_args != [self.builtin_type(RUNE)] {
            return Err(unsupported(e));
        }
        let shape_valid = match e.name.as_str() {
            "get_Current" => {
                direct && r == RUNE
                    || owner == "System.Collections.Generic.IEnumerator`1" && r == RUNE
                    || owner == "System.Collections.IEnumerator" && r == "System.Object"
            }
            "MoveNext" => {
                r == "System.Boolean" && (direct || owner == "System.Collections.IEnumerator")
            }
            "GetEnumerator" => {
                direct && r == ENUMERATOR
                    || owner == "System.Collections.IEnumerable"
                        && r == "System.Collections.IEnumerator"
                    || owner == "System.Collections.Generic.IEnumerable`1"
                        && r == "System.Collections.Generic.IEnumerator`1[System.Text.Rune]"
            }
            "Reset" => owner == "System.Collections.IEnumerator" && r == "System.Void",
            "Dispose" => owner == "System.IDisposable" && r == "System.Void",
            _ => false,
        };
        if !shape_valid {
            return Err(unsupported(e));
        }
        let mut record = self.text_record(&args[0])?;
        if !record.ty.is_builtin()
            || self.base_type_name(&record.ty)? != ENUMERATOR
            || !record.ty.generic_args.is_empty()
        {
            return Err(invalid("expected StringRuneEnumerator").into());
        }
        let ty = record.ty.clone();
        match e.name.as_str() {
            "Dispose" => Ok(None),
            "GetEnumerator" => {
                let value = Value::Struct(Box::new(record));
                if direct {
                    Ok(Some(value))
                } else {
                    Ok(Some(self.box_for_type(value, &ty)?))
                }
            }
            "get_Current" => {
                let value = record
                    .fields
                    .get(&field(&ty, CURRENT))
                    .cloned()
                    .unwrap_or_else(|| self.rune_value(0));
                if r == "System.Object" {
                    let rune = self.builtin_type(RUNE);
                    Ok(Some(self.box_for_type(value, &rune)?))
                } else {
                    Ok(Some(value))
                }
            }
            "Reset" => {
                record.fields.insert(field(&ty, NEXT), Value::I32(0));
                record
                    .fields
                    .insert(field(&ty, CURRENT), self.rune_value(0));
                self.text_write(&args[0], Value::Struct(Box::new(record)))?;
                Ok(None)
            }
            "MoveNext" => {
                let text = record
                    .fields
                    .get(&field(&ty, TEXT))
                    .cloned()
                    .unwrap_or(Value::Null);
                if matches!(text, Value::Null) {
                    return Err(managed(
                        "System.NullReferenceException",
                        "default rune enumerator has no string",
                    )
                    .into());
                }
                let text = self.text_units(text.as_object()?)?;
                let next = record
                    .fields
                    .get(&field(&ty, NEXT))
                    .map(Value::as_i32)
                    .transpose()?
                    .unwrap_or(0) as u32 as usize;
                let exists = next < text.len();
                let point = if exists {
                    let p = at(&text, next);
                    if valid(p) {
                        p
                    } else {
                        0xfffd
                    }
                } else {
                    0
                };
                if exists {
                    record.fields.insert(
                        field(&ty, NEXT),
                        Value::I32((next + if point > 0xffff { 2 } else { 1 }) as i32),
                    );
                }
                record
                    .fields
                    .insert(field(&ty, CURRENT), self.rune_value(point));
                self.text_write(&args[0], Value::Struct(Box::new(record)))?;
                Ok(Some(Value::I32(i32::from(exists))))
            }
            _ => Err(unsupported(e)),
        }
    }
    pub(super) fn text_string_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        p: &[&str],
        r: &str,
    ) -> VmResult<Option<Value>> {
        if !e.owner.generic_args.is_empty() {
            return Err(unsupported(e));
        }
        let name = e.name.as_str();
        if matches!(
            name,
            "Contains" | "IndexOf" | "LastIndexOf" | "IndexOfAny" | "LastIndexOfAny"
        ) {
            return self.text_search_call(e, args, p, r);
        }
        if name == "Split" {
            return self.text_split_call(e, args, p, r);
        }
        if e.signature.has_this
            && matches!(name, "StartsWith" | "EndsWith")
            && r == "System.Boolean"
        {
            let character = p == ["System.Char"];
            if !character
                && p != ["System.String"]
                && p != ["System.String", "System.StringComparison"]
                && p != [
                    "System.String",
                    "System.Boolean",
                    "System.Globalization.CultureInfo",
                ]
            {
                return Err(unsupported(e));
            }
            if matches!(args[0], Value::Null) {
                return Err(
                    managed("System.NullReferenceException", "string receiver is null").into(),
                );
            }
            if !character && matches!(args[1], Value::Null) {
                return Err(
                    self.completion_parameter_error("System.ArgumentNullException", "value")
                );
            }
            let text = self.string_value(&args[0])?;
            let suffix = name == "EndsWith";
            if character {
                let unit = args[1].as_i32()? as u16;
                return Ok(Some(Value::I32(i32::from(
                    if suffix { text.last() } else { text.first() } == Some(&unit),
                ))));
            }
            let pattern = self.string_value(&args[1])?;
            let kind = if p.len() == 2 {
                args[2].as_i32()?
            } else if p.len() == 3 {
                i32::from(args[2].as_i32()? != 0)
            } else {
                0
            };
            let culture = if p.len() == 3 && !matches!(args[3], Value::Null) {
                Some(&args[3])
            } else {
                None
            };
            let found = self.globalization_has_affix(&text, &pattern, kind, culture, suffix)?;
            return Ok(Some(Value::I32(i32::from(found))));
        }
        if !e.signature.has_this {
            if name != "IsNullOrWhiteSpace" || p != ["System.String"] || r != "System.Boolean" {
                return Err(unsupported(e));
            }
            let result = if matches!(args[0], Value::Null) {
                true
            } else {
                let text = self.string_value(&args[0])?;
                self.text_work(text.len())?;
                text.iter().all(|&unit| whitespace(u32::from(unit)))
            };
            return Ok(Some(Value::I32(i32::from(result))));
        }
        let trim = matches!(name, "Trim" | "TrimStart" | "TrimEnd")
            && r == "System.String"
            && (p.is_empty() || p == ["System.Char"] || p == ["System.Char[]"]);
        let pad = matches!(name, "PadLeft" | "PadRight")
            && r == "System.String"
            && (p == ["System.Int32"] || p == ["System.Int32", "System.Char"]);
        let insert =
            name == "Insert" && r == "System.String" && p == ["System.Int32", "System.String"];
        let remove = name == "Remove"
            && r == "System.String"
            && (p == ["System.Int32"] || p == ["System.Int32", "System.Int32"]);
        let copy = name == "CopyTo"
            && r == "System.Void"
            && p == [
                "System.Int32",
                "System.Char[]",
                "System.Int32",
                "System.Int32",
            ];
        let enumerate = name == "EnumerateRunes" && r == ENUMERATOR && p.is_empty();
        if !trim && !pad && !insert && !remove && !copy && !enumerate {
            return Err(unsupported(e));
        }
        if matches!(args[0], Value::Null) {
            return Err(managed("System.NullReferenceException", "string receiver is null").into());
        }
        if enumerate {
            return Ok(Some(self.text_enumerator(args[0].clone())));
        }
        let text = self.string_value(&args[0])?;
        self.text_work(text.len())?;
        if trim {
            let chars = if p.is_empty() || p == ["System.Char[]"] && matches!(args[1], Value::Null)
            {
                Vec::new()
            } else if p == ["System.Char"] {
                vec![args[1].as_i32()? as u16]
            } else {
                match self.heap.get(args[1].as_object()?)? {
                    ObjectData::Array {
                        element_type,
                        lengths,
                        lower_bounds,
                        elements,
                    } if *element_type == TypeHandle::builtin(3)
                        && lengths.len() == 1
                        && lower_bounds == &[0] =>
                    {
                        elements
                            .iter()
                            .map(|v| v.as_i32().map(|n| n as u16))
                            .collect::<Result<Vec<_>>>()?
                    }
                    _ => return Err(invalid("trim requires char[]").into()),
                }
            };
            self.text_work(text.len().saturating_mul(chars.len().max(1)))?;
            let trim_unit = |unit: u16| {
                if chars.is_empty() {
                    whitespace(u32::from(unit))
                } else {
                    chars.contains(&unit)
                }
            };
            let mut start = 0;
            let mut end = text.len();
            if name != "TrimEnd" {
                while start < end && trim_unit(text[start]) {
                    start += 1
                }
            }
            if name != "TrimStart" {
                while end > start && trim_unit(text[end - 1]) {
                    end -= 1
                }
            }
            if start == 0 && end == text.len() {
                return Ok(Some(args[0].clone()));
            }
            if start == end {
                return Ok(Some(Value::Object(self.text_empty_string()?)));
            }
            return Ok(Some(Value::Object(
                self.string_utf16(text[start..end].to_vec())?,
            )));
        }
        if pad {
            let width = args[1].as_i32()?;
            if width < 0 {
                return Err(self.completion_parameter_error(
                    "System.ArgumentOutOfRangeException",
                    "totalWidth",
                ));
            }
            let width = width as usize;
            if width <= text.len() {
                return Ok(Some(args[0].clone()));
            }
            self.heap.check_string_allocation(width)?;
            self.text_work(width)?;
            let fill = if p.len() == 2 {
                args[2].as_i32()? as u16
            } else {
                32
            };
            let mut output = Vec::new();
            output
                .try_reserve_exact(width)
                .map_err(|_| managed("System.OutOfMemoryException", "string padding"))?;
            if name == "PadLeft" {
                output.resize(width - text.len(), fill);
                output.extend_from_slice(&text)
            } else {
                output.extend_from_slice(&text);
                output.resize(width, fill)
            }
            return Ok(Some(Value::Object(self.string_utf16(output)?)));
        }
        if insert {
            if matches!(args[2], Value::Null) {
                return Err(
                    self.completion_parameter_error("System.ArgumentNullException", "value")
                );
            }
            let index = args[1].as_i32()?;
            if index < 0 || index as usize > text.len() {
                return Err(self.completion_parameter_error(
                    "System.ArgumentOutOfRangeException",
                    "startIndex",
                ));
            }
            let value = self.string_value(&args[2])?;
            if value.is_empty() {
                return Ok(Some(args[0].clone()));
            }
            if text.is_empty() {
                return Ok(Some(args[2].clone()));
            }
            let len = text
                .len()
                .checked_add(value.len())
                .ok_or_else(|| managed("System.OutOfMemoryException", "string insert"))?;
            self.heap.check_string_allocation(len)?;
            self.text_work(value.len())?;
            let mut output = Vec::new();
            output
                .try_reserve_exact(len)
                .map_err(|_| managed("System.OutOfMemoryException", "string insert"))?;
            output.extend_from_slice(&text[..index as usize]);
            output.extend_from_slice(&value);
            output.extend_from_slice(&text[index as usize..]);
            return Ok(Some(Value::Object(self.string_utf16(output)?)));
        }
        if remove {
            let start = args[1].as_i32()?;
            if start < 0 {
                return Err(self.completion_parameter_error(
                    "System.ArgumentOutOfRangeException",
                    "startIndex",
                ));
            }
            let count = if p.len() == 2 {
                args[2].as_i32()?
            } else {
                if start as usize > text.len() {
                    return Err(self.completion_parameter_error(
                        "System.ArgumentOutOfRangeException",
                        "startIndex",
                    ));
                }
                (text.len() - start as usize) as i32
            };
            if count < 0 {
                return Err(
                    self.completion_parameter_error("System.ArgumentOutOfRangeException", "count")
                );
            }
            if start as usize > text.len() || count as usize > text.len() - start as usize {
                return Err(
                    self.completion_parameter_error("System.ArgumentOutOfRangeException", "count")
                );
            }
            if count == 0 {
                return Ok(Some(args[0].clone()));
            }
            let mut output = text[..start as usize].to_vec();
            output.extend_from_slice(&text[start as usize + count as usize..]);
            if output.is_empty() {
                return Ok(Some(Value::Object(self.text_empty_string()?)));
            }
            return Ok(Some(Value::Object(self.string_utf16(output)?)));
        }
        if matches!(args[2], Value::Null) {
            return Err(
                self.completion_parameter_error("System.ArgumentNullException", "destination")
            );
        }
        let source = args[1].as_i32()?;
        let dest = args[3].as_i32()?;
        let count = args[4].as_i32()?;
        let object = args[2].as_object()?;
        let length = match self.heap.get(object)? {
            ObjectData::Array {
                element_type,
                lengths,
                lower_bounds,
                elements,
            } if *element_type == TypeHandle::builtin(3)
                && lengths.len() == 1
                && lower_bounds == &[0] =>
            {
                elements.len()
            }
            _ => return Err(invalid("String.CopyTo requires char[]").into()),
        };
        if count < 0 {
            return Err(
                self.completion_parameter_error("System.ArgumentOutOfRangeException", "count")
            );
        }
        if source < 0
            || source as usize > text.len()
            || count as usize > text.len() - source as usize
        {
            return Err(self
                .completion_parameter_error("System.ArgumentOutOfRangeException", "sourceIndex"));
        }
        if dest < 0 || dest as usize > length || count as usize > length - dest as usize {
            return Err(self.completion_parameter_error(
                "System.ArgumentOutOfRangeException",
                "destinationIndex",
            ));
        }
        for i in 0..count as usize {
            self.write_byref(
                &ManagedByRef::ArrayElement {
                    array: object,
                    index: dest as usize + i,
                },
                Value::I32(i32::from(text[source as usize + i])),
            )?;
        }
        Ok(None)
    }
    pub(in crate::runtime) fn text_work(&mut self, size: usize) -> VmResult<()> {
        self.steps = self
            .steps
            .checked_add(size as u64)
            .and_then(|n| n.checked_add(1))
            .ok_or_else(|| Error::ResourceLimit("text work overflow".into()))?;
        if self
            .config
            .max_steps
            .is_some_and(|limit| self.steps > limit)
        {
            return Err(Error::ResourceLimit("text execution budget exhausted".into()).into());
        }
        self.thread_safepoint()?;
        Ok(())
    }
}
