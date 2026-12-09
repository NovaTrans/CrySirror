use super::*;

impl Runtime {
    pub(crate) fn write_struct_field(
        &mut self,
        record: &mut StructValue,
        field: &FieldHandle,
        value: Value,
    ) -> Result<()> {
        if !record.ty.is_builtin()
            && self
                .assembly(record.ty.assembly)?
                .type_def(record.ty.token)?
                .flags
                & 0x18
                == 0x10
            && !self.type_contains_references(&record.ty, &mut HashSet::default())?
        {
            let layout = self.reference_free_value_layout(&record.ty)?;
            let NativeValueKind::Fields(fields) = &layout.kind else {
                return Err(invalid("explicit value layout"));
            };
            let (_, offset, field_layout) = fields
                .iter()
                .find(|(candidate, _, _)| candidate == field)
                .ok_or_else(|| invalid("explicit field missing"))?;
            let mut raw = bytes(layout.size)?;
            let mut whole = Value::Struct(Box::new(record.clone()));
            encode_native_value(&layout, &whole, &mut raw)?;
            encode_native_value(
                field_layout,
                &value,
                &mut raw[*offset..*offset + field_layout.size],
            )?;
            decode_native_value(&layout, &raw, &mut whole)?;
            let Value::Struct(updated) = whole else {
                unreachable!()
            };
            *record = *updated;
            return Ok(());
        }
        let slot = record
            .fields
            .get_mut(field)
            .ok_or_else(|| invalid("struct field missing"))?;
        *slot = value;
        Ok(())
    }

    pub(crate) fn validate_address_bytes(
        &self,
        address: &ManagedByRef,
        count: usize,
    ) -> Result<()> {
        match address {
            ManagedByRef::Native { address, .. } => self.native_memory_validate(*address, count),
            ManagedByRef::MemoryView {
                owner,
                source_element,
                byte_offset,
                ..
            } => self.memory_view_range(*owner, source_element, *byte_offset, count),
            ManagedByRef::Reinterpreted {
                base,
                source_element,
                byte_offset,
                ..
            } => {
                let size = self.cached_memory_view_layout(source_element)?.layout.size;
                let offset = usize::try_from(*byte_offset)
                    .map_err(|_| invalid("negative managed byte offset"))?;
                if offset.checked_add(count).is_none_or(|end| end > size) {
                    return Err(invalid("managed byte range exceeds source"));
                }
                self.read_byref(base)?;
                Ok(())
            }
            _ => Err(invalid("unprepared byte address")),
        }
    }

    pub(crate) fn writable_address(&self, address: ManagedByRef) -> ManagedByRef {
        match address {
            ManagedByRef::Native {
                address, element, ..
            } => ManagedByRef::Native {
                address,
                element,
                read_only: false,
            },
            ManagedByRef::MemoryView {
                owner,
                source_element,
                target_element,
                byte_offset,
                ..
            } => ManagedByRef::MemoryView {
                owner,
                source_element,
                target_element,
                byte_offset,
                read_only: false,
            },
            ManagedByRef::Reinterpreted {
                base,
                source_element,
                target_element,
                byte_offset,
                ..
            } => ManagedByRef::Reinterpreted {
                base: Box::new(self.writable_address(*base)),
                source_element,
                target_element,
                byte_offset,
                read_only: false,
            },
            ManagedByRef::StringElement { string, index } => ManagedByRef::MemoryView {
                owner: string,
                source_element: TypeHandle::builtin(3),
                target_element: TypeHandle::builtin(3),
                byte_offset: index * 2,
                read_only: false,
            },
            ManagedByRef::StructField { parent, field } => ManagedByRef::StructField {
                parent: Box::new(self.writable_address(*parent)),
                field,
            },
            other => other,
        }
    }

    pub(crate) fn span_reference(&self, span: &Value) -> Result<ManagedByRef> {
        self.span_validate(span)?;
        let (ty, owner, start, _) = self.span_parts(span)?;
        let element = &ty.generic_args[0];
        Ok(match owner {
            Value::Null => ManagedByRef::Native {
                address: 0,
                element: element.clone(),
                read_only: false,
            },
            Value::Object(owner) => {
                if matches!(self.heap.get(owner)?, ObjectData::String(_)) {
                    ManagedByRef::StringElement {
                        string: owner,
                        index: start as usize,
                    }
                } else {
                    ManagedByRef::ArrayElement {
                        array: owner,
                        index: start as usize,
                    }
                }
            }
            Value::ByRef(address) => {
                let width = self.cached_memory_view_layout(element)?.layout.size;
                let delta = (start as usize)
                    .checked_mul(width)
                    .and_then(|n| isize::try_from(n).ok())
                    .ok_or_else(|| invalid("span reference overflow"))?;
                self.address_view_cached(address, element, element, delta, false)?
            }
            _ => return Err(invalid("span has no address")),
        })
    }

    /// Canonical provenance plus byte offset. Readonly and target type do not
    /// change a physical location; the actual owner and live frame identity do.
    pub(crate) fn address_identity(&self, address: &ManagedByRef) -> Result<(ManagedByRef, isize)> {
        match address {
            ManagedByRef::Native { address, .. } => Ok((
                ManagedByRef::Native {
                    address: 0,
                    element: TypeHandle::builtin(5),
                    read_only: false,
                },
                *address as isize,
            )),
            ManagedByRef::MemoryView {
                owner, byte_offset, ..
            } => Ok((ManagedByRef::Boxed(*owner), *byte_offset as isize)),
            ManagedByRef::ArrayElement { array, index } => {
                let ObjectData::Array { element_type, .. } = self.heap.get(*array)? else {
                    return Err(invalid("address identity array"));
                };
                let width = self.cached_memory_view_layout(element_type)?.layout.size;
                Ok((
                    ManagedByRef::Boxed(*array),
                    index
                        .checked_mul(width)
                        .ok_or_else(|| invalid("address identity overflow"))?
                        as isize,
                ))
            }
            ManagedByRef::StringElement { string, index } => Ok((
                ManagedByRef::Boxed(*string),
                index
                    .checked_mul(2)
                    .ok_or_else(|| invalid("address identity overflow"))? as isize,
            )),
            ManagedByRef::Reinterpreted {
                base, byte_offset, ..
            } => {
                let (base, offset) = self.address_identity(base)?;
                Ok((base, offset.wrapping_add(*byte_offset)))
            }
            other => Ok((other.clone(), 0)),
        }
    }

    pub(crate) fn address_is_readonly(address: &ManagedByRef) -> bool {
        match address {
            ManagedByRef::StringElement { .. } => true,
            ManagedByRef::MemoryView { read_only, .. } | ManagedByRef::Native { read_only, .. } => {
                *read_only
            }
            ManagedByRef::Reinterpreted {
                base, read_only, ..
            } => *read_only || Self::address_is_readonly(base),
            ManagedByRef::StructField { parent, .. } => Self::address_is_readonly(parent),
            ManagedByRef::Static(field) => field.owner.is_builtin(),
            _ => false,
        }
    }

    /// CIL pointer arithmetic uses byte offsets while preserving the managed owner.
    pub(crate) fn offset_managed_pointer(&mut self, address: ManagedByRef, offset: isize, subtract: bool) -> Result<Value> {
        let element = self.address_element_type(&address)?;
        let offset = if subtract { offset.wrapping_neg() } else { offset };
        Ok(Value::ByRef(self.address_view(address, &element, &element, offset, false)?))
    }

    pub(crate) fn address_view(
        &mut self,
        address: ManagedByRef,
        source: &TypeHandle,
        target: &TypeHandle,
        delta: isize,
        readonly: bool,
    ) -> Result<ManagedByRef> {
        self.memory_view_layout(source)?;
        self.memory_view_layout(target)?;
        if let ManagedByRef::StructField { parent, field } = &address {
            let parent_type = self.address_element_type(parent)?;
            let layout = self.memory_view_layout(&parent_type)?;
            let NativeValueKind::Fields(fields) = &layout.layout.kind else {
                return Err(invalid("struct byte field parent"));
            };
            let offset = fields
                .iter()
                .find(|(candidate, ..)| candidate == field)
                .map(|(_, offset, _)| *offset)
                .ok_or_else(|| invalid("struct byte field offset"))?;
            let offset = isize::try_from(offset)
                .ok()
                .and_then(|offset| offset.checked_add(delta))
                .ok_or_else(|| invalid("struct byte offset overflow"))?;
            return self.address_view(*parent.clone(), &parent_type, target, offset, readonly);
        }
        self.address_view_cached(address, source, target, delta, readonly)
    }

    pub(crate) fn address_view_cached(
        &self,
        address: ManagedByRef,
        source: &TypeHandle,
        target: &TypeHandle,
        delta: isize,
        readonly: bool,
    ) -> Result<ManagedByRef> {
        let add = |left: usize| {
            left.checked_add_signed(delta)
                .ok_or_else(|| invalid("managed byte address overflow"))
        };
        Ok(match address {
            ManagedByRef::Native {
                address, read_only, ..
            } => ManagedByRef::Native {
                address: address.wrapping_add_signed(delta),
                element: target.clone(),
                read_only: readonly || read_only,
            },
            ManagedByRef::MemoryView {
                owner,
                source_element,
                byte_offset,
                read_only,
                ..
            } => ManagedByRef::MemoryView {
                owner,
                source_element,
                target_element: target.clone(),
                byte_offset: add(byte_offset)?,
                read_only: readonly || read_only,
            },
            ManagedByRef::ArrayElement { array, index } => {
                let ObjectData::Array { element_type, .. } = self.heap.get(array)? else {
                    return Err(invalid("byte reference owner is not array"));
                };
                if element_type != source {
                    return Err(invalid("byte reference source element identity"));
                }
                let width = self.cached_memory_view_layout(source)?.layout.size;
                let offset = index
                    .checked_mul(width)
                    .ok_or_else(|| invalid("array byte offset overflow"))?;
                ManagedByRef::MemoryView {
                    owner: array,
                    source_element: source.clone(),
                    target_element: target.clone(),
                    byte_offset: add(offset)?,
                    read_only: readonly,
                }
            }
            ManagedByRef::StringElement { string, index } => {
                if source != &TypeHandle::builtin(3) {
                    return Err(invalid("string byte source must be Char"));
                }
                let offset = index
                    .checked_mul(2)
                    .ok_or_else(|| invalid("string byte offset overflow"))?;
                ManagedByRef::MemoryView {
                    owner: string,
                    source_element: source.clone(),
                    target_element: target.clone(),
                    byte_offset: add(offset)?,
                    read_only: true,
                }
            }
            ManagedByRef::Reinterpreted {
                base,
                source_element,
                byte_offset,
                read_only,
                ..
            } => ManagedByRef::Reinterpreted {
                base,
                source_element,
                target_element: target.clone(),
                byte_offset: byte_offset
                    .checked_add(delta)
                    .ok_or_else(|| invalid("byte address offset overflow"))?,
                read_only: readonly || read_only,
            },
            other => ManagedByRef::Reinterpreted {
                base: Box::new(other),
                source_element: source.clone(),
                target_element: target.clone(),
                byte_offset: delta,
                read_only: readonly,
            },
        })
    }

    pub(crate) fn address_read_bytes(
        &self,
        address: &ManagedByRef,
        count: usize,
    ) -> Result<Vec<u8>> {
        match address {
            ManagedByRef::MemoryView {
                owner,
                source_element,
                byte_offset,
                ..
            } => self.memory_view_read_bytes(*owner, source_element, *byte_offset, count),
            ManagedByRef::Native { address, .. } => self.native_memory_snapshot(*address, count),
            ManagedByRef::Reinterpreted {
                base,
                source_element,
                byte_offset,
                ..
            } => {
                let layout = self.cached_memory_view_layout(source_element)?;
                let start = usize::try_from(*byte_offset)
                    .map_err(|_| invalid("negative managed byte offset"))?;
                let end = start
                    .checked_add(count)
                    .filter(|&end| end <= layout.layout.size)
                    .ok_or_else(|| invalid("managed byte access exceeds source value"))?;
                let value = self.read_byref(base)?;
                let mut raw = bytes(layout.layout.size)?;
                encode_native_value(&layout.layout, &value, &mut raw)?;
                Ok(raw[start..end].to_vec())
            }
            _ => Err(invalid("byte read requires a prepared typed address")),
        }
    }

    pub(crate) fn address_write_bytes(
        &mut self,
        address: &ManagedByRef,
        input: &[u8],
    ) -> Result<()> {
        if Self::address_is_readonly(address) {
            return Err(invalid("byte write through readonly reference"));
        }
        match address {
            ManagedByRef::MemoryView {
                owner,
                source_element,
                byte_offset,
                ..
            } => self.memory_view_write_bytes(*owner, source_element, *byte_offset, input),
            ManagedByRef::Native { address, .. } => self.native_memory_write(*address, input),
            ManagedByRef::Reinterpreted {
                base,
                source_element,
                byte_offset,
                ..
            } => {
                let layout = self.memory_view_layout(source_element)?;
                let start = usize::try_from(*byte_offset)
                    .map_err(|_| invalid("negative managed byte offset"))?;
                let end = start
                    .checked_add(input.len())
                    .filter(|&end| end <= layout.layout.size)
                    .ok_or_else(|| invalid("managed byte access exceeds source value"))?;
                let mut value = self.read_byref(base)?;
                let mut raw = bytes(layout.layout.size)?;
                encode_native_value(&layout.layout, &value, &mut raw)?;
                raw[start..end].copy_from_slice(input);
                decode_native_value(&layout.layout, &raw, &mut value)?;
                self.write_byref(base, value)
            }
            _ => Err(invalid("byte write requires a prepared typed address")),
        }
    }

    pub(crate) fn extended_address_read(&self, address: &ManagedByRef) -> Result<Value> {
        let ty = match address {
            ManagedByRef::Native { element, .. } => element,
            ManagedByRef::Reinterpreted { target_element, .. } => target_element,
            _ => return Err(invalid("invalid extended address")),
        };
        let layout = self.cached_memory_view_layout(ty)?;
        let raw = self.address_read_bytes(address, layout.layout.size)?;
        let mut result = layout.default.clone();
        decode_native_value(&layout.layout, &raw, &mut result)?;
        Ok(result)
    }

    pub(crate) fn extended_address_write(
        &mut self,
        address: &ManagedByRef,
        value: Value,
    ) -> Result<()> {
        let ty = match address {
            ManagedByRef::Native { element, .. } => element,
            ManagedByRef::Reinterpreted { target_element, .. } => target_element,
            _ => return Err(invalid("invalid extended address")),
        };
        let layout = self.memory_view_layout(ty)?;
        let mut raw = bytes(layout.layout.size)?;
        encode_native_value(&layout.layout, &value, &mut raw)?;
        self.address_write_bytes(address, &raw)
    }
}
