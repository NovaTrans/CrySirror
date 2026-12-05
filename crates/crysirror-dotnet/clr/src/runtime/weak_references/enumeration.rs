//! Enumeration owns the table and the current pair, never a strong snapshot
//! of all keys. Native insertion ordinals survive resize/removal/GC compaction.
use super::*;

pub(super) const ENUMERATOR: &str =
    "System.Runtime.CompilerServices.ConditionalWeakTable`2+Enumerator";
const OWNER: u32 = 0xf9d1_0001;
const LIMIT: u32 = 0xf9d1_0002;
const CURSOR: u32 = 0xf9d1_0003;
const CURRENT: u32 = 0xf9d1_0004;

fn field(ty: &TypeHandle, token: u32) -> FieldHandle {
    FieldHandle::new(usize::MAX, token, ty.clone())
}

impl Runtime {
    pub(super) fn weak_enumeration_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> Option<VmResult<Option<Value>>> {
        if !e.signature.has_this || args.is_empty() {
            return None;
        }
        let receiver = self.deref(&args[0]).ok()?;
        let actual = self.value_type(&receiver).ok()?;
        if !actual.is_builtin() || actual.generic_args.len() != 2 {
            return None;
        }
        let name = self.base_type_name(&actual).ok()?;
        if !matches!(name.as_str(), TABLE | ENUMERATOR) {
            return None;
        }
        let declared = self.base_type_name(&e.owner).ok()?;
        if name == TABLE && e.owner == actual {
            return None;
        }
        if matches!(declared.as_str(), "System.Object") {
            return None;
        }
        Some((|| {
            let mut pair = self.builtin_type("System.Collections.Generic.KeyValuePair`2");
            pair.generic_args = actual.generic_args.clone();
            let nongeneric = declared == "System.Collections.IEnumerable"
                || declared == "System.Collections.IEnumerator";
            let valid_owner = if name == TABLE {
                e.name == "GetEnumerator"
                    && matches!(
                        declared.as_str(),
                        "System.Collections.IEnumerable"
                            | "System.Collections.Generic.IEnumerable`1"
                    )
            } else {
                match declared.as_str() {
                    "System.Collections.IEnumerator" => {
                        matches!(e.name.as_str(), "MoveNext" | "Reset" | "get_Current")
                    }
                    "System.Collections.Generic.IEnumerator`1" => e.name == "get_Current",
                    "System.IDisposable" => e.name == "Dispose",
                    ENUMERATOR => {
                        e.owner == actual
                            && matches!(
                                e.name.as_str(),
                                "MoveNext" | "Reset" | "get_Current" | "Dispose"
                            )
                    }
                    _ => false,
                }
            };
            if !valid_owner
                || !e.owner.is_builtin()
                || (e.owner != actual && !self.type_assignable(&actual, &e.owner)?)
            {
                return Err(unsupported(e));
            }
            let return_type = match e.name.as_str() {
                "GetEnumerator" => {
                    let mut ty = self.builtin_type(if nongeneric {
                        "System.Collections.IEnumerator"
                    } else {
                        "System.Collections.Generic.IEnumerator`1"
                    });
                    if !nongeneric {
                        ty.generic_args = (vec![pair.clone()]).into();
                    }
                    Shape::Type(ty)
                }
                "get_Current" => {
                    if nongeneric {
                        intrinsic(28)
                    } else {
                        Shape::Type(pair.clone())
                    }
                }
                "MoveNext" => intrinsic(2),
                _ => intrinsic(1),
            };
            if !self.weak_signature(e, args, &[], &return_type) {
                return Err(unsupported(e));
            }
            let object = receiver.as_object()?;
            if name == TABLE {
                let limit = self.heap.ephemeron_enumeration_limit(object)?;
                let empty = self.heap.ephemeron_enumeration_empty(object)?;
                let mut ty = self.builtin_type(ENUMERATOR);
                ty.generic_args = actual.generic_args;
                let current = self.ordered_pair(&pair, Value::Null, Value::Null);
                let fields = HashMap::from_iter([
                    (
                        field(&ty, OWNER),
                        if empty {
                            Value::Null
                        } else {
                            Value::Object(object)
                        },
                    ),
                    (field(&ty, LIMIT), Value::I64(if empty { 0 } else { limit })),
                    (field(&ty, CURSOR), Value::I64(-1)),
                    (field(&ty, CURRENT), current),
                ]);
                return Ok(Some(Value::Object(
                    self.heap.allocate(ObjectData::Instance { ty, fields: fields.into() })?,
                )));
            }
            let ObjectData::Instance { fields, .. } = self.heap.get(object)? else {
                return Err(invalid("CWT enumerator storage").into());
            };
            let owner = fields
                .get(&field(&actual, OWNER))
                .cloned()
                .ok_or_else(|| invalid("CWT enumerator owner"))?;
            let cursor = match fields.get(&field(&actual, CURSOR)) {
                Some(Value::I64(value)) => *value,
                _ => return Err(invalid("CWT enumerator cursor").into()),
            };
            let limit = match fields.get(&field(&actual, LIMIT)) {
                Some(Value::I64(value)) => *value,
                _ => return Err(invalid("CWT enumerator limit").into()),
            };
            match e.name.as_str() {
                "get_Current" => {
                    if cursor < 0 {
                        return Err(managed(
                            "System.InvalidOperationException",
                            "enumeration has not started",
                        )
                        .into());
                    }
                    let current = fields
                        .get(&field(&actual, CURRENT))
                        .cloned()
                        .ok_or_else(|| invalid("CWT enumerator current"))?;
                    if nongeneric {
                        Ok(Some(Value::Object(self.heap.allocate(
                            ObjectData::Boxed {
                                ty: pair,
                                value: current,
                            },
                        )?)))
                    } else {
                        Ok(Some(current))
                    }
                }
                // CLR's CWT enumerator intentionally implements Reset as a no-op.
                "Reset" => Ok(None),
                "Dispose" => {
                    let empty = self.ordered_pair(&pair, Value::Null, Value::Null);
                    let ObjectData::Instance { fields, .. } = self.heap.get_mut(object)? else {
                        unreachable!()
                    };
                    fields.insert(field(&actual, OWNER), Value::Null);
                    fields.insert(field(&actual, CURRENT), empty);
                    Ok(None)
                }
                "MoveNext" => {
                    if matches!(owner, Value::Null) {
                        return Ok(Some(Value::I32(0)));
                    }
                    let next = self
                        .heap
                        .ephemeron_next(owner.as_object()?, cursor, limit)?;
                    let current = next.map(|(_, key, value)| {
                        self.ordered_pair(&pair, Value::Object(key), super::value(value))
                    });
                    let ObjectData::Instance { fields, .. } = self.heap.get_mut(object)? else {
                        unreachable!()
                    };
                    fields.insert(
                        field(&actual, CURSOR),
                        Value::I64(next.map(|(ordinal, _, _)| ordinal).unwrap_or(limit - 1)),
                    );
                    if let Some(current) = current {
                        fields.insert(field(&actual, CURRENT), current);
                    }
                    // At exhaustion CLR keeps Current until Dispose. A failed
                    // MoveNext does not release that single pair early.
                    Ok(Some(Value::I32(i32::from(next.is_some()))))
                }
                _ => Err(unsupported(e)),
            }
        })())
    }
}
