use super::*;

impl Runtime {
    pub(super) fn arr_numeric_storage(&mut self, ty: &TypeHandle) -> Result<TypeHandle> {
        Ok(self.enum_storage_type(ty)?.unwrap_or_else(|| ty.clone()))
    }
    pub(super) fn arr_can_widen(
        &mut self,
        source: &TypeHandle,
        target: &TypeHandle,
    ) -> Result<bool> {
        let source = self.arr_numeric_storage(source)?;
        let target = self.arr_numeric_storage(target)?;
        if !source.is_builtin() || !target.is_builtin() {
            return Ok(false);
        }
        let s = source.token;
        let t = target.token;
        Ok(s == t
            || match s {
                4 => matches!(t, 6 | 8 | 10 | 12 | 13),
                5 => matches!(t, 3 | 6 | 7 | 8 | 9 | 10 | 11 | 12 | 13),
                6 => matches!(t, 8 | 10 | 12 | 13),
                3 | 7 => matches!(t, 3 | 7 | 8 | 9 | 10 | 11 | 12 | 13),
                8 => matches!(t, 10 | 12 | 13),
                9 => matches!(t, 10 | 11 | 12 | 13),
                10 | 11 => matches!(t, 12 | 13),
                12 => t == 13,
                _ => false,
            })
    }
    pub(super) fn arr_widen(
        &mut self,
        value: Value,
        source: &TypeHandle,
        target: &TypeHandle,
    ) -> Result<Value> {
        let s = self.arr_numeric_storage(source)?;
        let t = self.arr_numeric_storage(target)?;
        let value = self.array_reinterpret_value(value, &s)?;
        if s == t {
            return self.array_reinterpret_value(value, &t);
        }
        let signed = match &value {
            Value::I32(v) if s.token == 9 => i128::from(*v as u32),
            Value::I32(v) => i128::from(*v),
            Value::I64(v) if s.token == 11 => i128::from(*v as u64),
            Value::I64(v) => i128::from(*v),
            _ => 0,
        };
        Ok(match t.token {
            3..=9 => Value::I32(signed as i32),
            10 | 11 => Value::I64(signed as i64),
            12 => Value::F32(match value {
                Value::F32(v) => v,
                Value::F64(v) => v as f32,
                _ => signed as f32,
            }),
            13 => Value::F64(match value {
                Value::F32(v) => v as f64,
                Value::F64(v) => v,
                _ => signed as f64,
            }),
            _ => return Err(argument()),
        })
    }
    pub(super) fn arr_is_interface(&self, ty: &TypeHandle) -> Result<bool> {
        if self.array_types.contains_key(ty) {
            return Ok(false);
        }
        self.generic_type_is_interface(ty)
    }

    /// Reflection assignment permits primitive widening, but does not use the
    /// signed/unsigned reduced array conversion to narrow boxed scalar values.
    pub(super) fn arr_set_boxed(&mut self, value: Value, target: &TypeHandle) -> VmResult<Value> {
        if matches!(value, Value::Null) {
            return Ok(self.default_value(target)?);
        }
        if !self.is_value_type(target)? {
            if self.assignable(&value, target)? {
                return Ok(value);
            }
            return Err(managed(
                "System.InvalidCastException",
                "value is not assignable to array element",
            )
            .into());
        }
        if let Some(inner) = self.nullable_inner(target)? {
            if let Value::Object(o) = &value {
                if matches!(self.heap.get(*o)?,ObjectData::Boxed{ty,..} if ty == &inner) {
                    return Ok(self.unbox_for_type(value, target)?);
                }
            }
            return Err(managed(
                "System.InvalidCastException",
                "nullable array element type mismatch",
            )
            .into());
        }
        if let Value::Object(o) = &value {
            if let ObjectData::Boxed { ty, value } = self.heap.get(*o)?.clone() {
                if ty == *target {
                    return Ok(value);
                }
                let mono = self.game_host || self.corlib_il.is_some();
                if !mono && self.enum_storage_type(target)?.is_some() {
                    return Err(managed(
                        "System.InvalidCastException",
                        "boxed type does not match enum array element",
                    )
                    .into());
                }
                if self.arr_can_widen(&ty, target)? {
                    return Ok(self.arr_widen(value, &ty, target)?);
                }
                let src = self.arr_numeric_storage(&ty)?;
                let dst = self.arr_numeric_storage(target)?;
                if src.is_builtin() && dst.is_builtin() {
                    if !mono { return Err(argument().into()); }
                    if (2..=13).contains(&src.token) && (2..=13).contains(&dst.token) {
                        return Err(self.completion_parameter_error("System.ArgumentException", "value"));
                    }
                }
            }
        }
        Err(managed(
            "System.InvalidCastException",
            "value is not the array element type",
        )
        .into())
    }

    pub(super) fn arr_copy_api(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> VmResult<Option<Value>> {
        let array = Shape::Ty(self.builtin_type(ARRAY));
        if e.name == "Clear" {
            let params = match args.len() {
                1 => vec![array],
                3 => vec![array, ty(8), ty(8)],
                _ => return Err(unsupported(e)),
            };
            if !self.arr_signature(e, args, false, 0, &params, &ty(1)) {
                return Err(unsupported(e));
            }
            let info = self.arr_info(&args[0], "array")?;
            let (start, count) = if args.len() == 1 {
                (0, info.len)
            } else {
                let start = i64::from(args[1].as_i32()?) - info.lower[0] as i64;
                let count = args[2].as_i32()?;
                if start < 0
                    || count < 0
                    || start > i32::MAX as i64
                    || start as u64 + count as u64 > info.len as u64
                {
                    return Err(bounds().into());
                }
                (start as usize, count as usize)
            };
            let default = self.default_value(&info.element)?;
            for i in start..start + count {
                self.arr_tick()?;
                self.arr_put(info.object, i, default.clone())?;
            }
            return Ok(None);
        }
        let long = e.signature.params.iter().any(|p| matches!(p, TypeSig::I8));
        let number = ty(if long { 10 } else { 8 });
        let params = match args.len() {
            3 if e.name == "Copy" => vec![array.clone(), array, number],
            5 if !long || e.name == "Copy" => {
                vec![array.clone(), number.clone(), array, number.clone(), number]
            }
            _ => return Err(unsupported(e)),
        };
        if !self.arr_signature(e, args, false, 0, &params, &ty(1)) {
            return Err(unsupported(e));
        }
        let n = |v: &Value| -> Result<i64> {
            match v {
                Value::I32(x) => Ok(i64::from(*x)),
                Value::I64(x) => Ok(*x),
                _ => Err(argument()),
            }
        };
        let raw_count = n(args.last().unwrap())?;
        // Long wrappers validate all narrowed arguments before calling Copy.
        let (si, di) = if args.len() == 5 {
            (n(&args[1])?, n(&args[3])?)
        } else {
            (0, 0)
        };
        if long {
            for (value, name) in [
                (si, "sourceIndex"),
                (di, "destinationIndex"),
                (raw_count, "length"),
            ] {
                if !(i32::MIN as i64..=i32::MAX as i64).contains(&value) {
                    return Err(self.arr_range_error(name));
                }
            }
        }
        let source = self.arr_info(&args[0], "sourceArray")?;
        let destination = self.arr_info(
            &args[if args.len() == 3 { 1 } else { 2 }],
            "destinationArray",
        )?;
        let si = if args.len() == 3 {
            source.lower[0] as i64
        } else {
            si
        };
        let di = if args.len() == 3 {
            destination.lower[0] as i64
        } else {
            di
        };
        self.arr_copy_range(
            &source,
            si,
            &destination,
            di,
            raw_count,
            e.name == "ConstrainedCopy",
        )?;
        Ok(None)
    }

    pub(super) fn arr_copy_range(
        &mut self,
        source: &ArrayInfo,
        si: i64,
        destination: &ArrayInfo,
        di: i64,
        count: i64,
        reliable: bool,
    ) -> VmResult<()> {
        if source.lengths.len() != destination.lengths.len() {
            return Err(rank().into());
        }
        if count < 0 {
            return Err(self.arr_range_error("length"));
        }
        let si = si - source.lower[0] as i64;
        if si < 0 || si > i32::MAX as i64 {
            return Err(self.arr_range_error("sourceIndex"));
        }
        let di = di - destination.lower[0] as i64;
        if di < 0 || di > i32::MAX as i64 {
            return Err(self.arr_range_error("destinationIndex"));
        }
        if si as u64 + count as u64 > source.len as u64 {
            return Err(self.completion_parameter_error("System.ArgumentException", "sourceArray"));
        }
        if di as u64 + count as u64 > destination.len as u64 {
            return Err(
                self.completion_parameter_error("System.ArgumentException", "destinationArray")
            );
        }
        let st = &source.element;
        let dt = &destination.element;
        let sv = self.is_value_type(st)?;
        let dv = self.is_value_type(dt)?;
        let simple = self.array_reduced_type_match(st, dt)?
            || (!sv && !dv && self.type_assignable(st, dt)?);
        if reliable && !simple {
            return Err(mismatch().into());
        }
        let kind = if simple {
            0
        } else if sv && dv {
            if !self.arr_can_widen(st, dt)? {
                return Err(mismatch().into());
            }
            1
        } else if sv {
            if !self.type_assignable(st, dt)? {
                return Err(mismatch().into());
            }
            2
        } else if dv {
            if !self.type_assignable(dt, st)? {
                return Err(mismatch().into());
            }
            3
        } else {
            if !self.type_assignable(dt, st)?
                && !self.arr_is_interface(st)?
                && !self.arr_is_interface(dt)?
            {
                return Err(mismatch().into());
            }
            4
        };
        let si = si as usize;
        let di = di as usize;
        let count = count as usize;
        if simple {
            let mut values = Vec::new();
            values.try_reserve_exact(count).map_err(|_| {
                managed(
                    "System.OutOfMemoryException",
                    "array copy temporary storage",
                )
            })?;
            let mark = self.transient_roots.len();
            let result = (|| {
                for i in 0..count {
                    self.arr_tick()?;
                    let v = self.arr_get(source.object, si + i, dt)?;
                    self.transient_roots.push(v.clone());
                    values.push(v);
                }
                for (i, value) in values.into_iter().enumerate() {
                    self.arr_put(destination.object, di + i, value)?;
                }
                Ok(())
            })();
            self.transient_roots.truncate(mark);
            return result;
        }
        // Slow Copy publishes successful elements as it progresses. It does
        // not promise ConstrainedCopy's failure-atomic behavior.
        for i in 0..count {
            self.arr_tick()?;
            let value = self.arr_get(source.object, si + i, st)?;
            let value = match kind {
                1 => self.arr_widen(value, st, dt)?,
                2 => self.box_for_type(value, st)?,
                3 => {
                    if matches!(value, Value::Null) {
                        return Err(managed(
                            "System.InvalidCastException",
                            "null cannot be unboxed by Array.Copy",
                        )
                        .into());
                    }
                    self.unbox_for_type(value, dt)?
                }
                4 => {
                    if !self.assignable(&value, dt)? {
                        return Err(managed(
                            "System.InvalidCastException",
                            "array element downcast failed",
                        )
                        .into());
                    }
                    value
                }
                _ => unreachable!(),
            };
            self.arr_put(destination.object, di + i, value)?;
        }
        Ok(())
    }
}
