//! The full-string ToEnumerable shortcut returns the actual String object.
//! Its ordinary CharEnumerator has distinct Current/Dispose/Clone semantics.
use super::*;

const NAME: &str = "System.CharEnumerator";
const TEXT: u32 = 0xfe11_0210;
const INDEX: u32 = 0xfe11_0211;

pub(super) fn parents(name: &str) -> Vec<(&'static str, Vec<TypeHandle>)> {
    if name == NAME {
        vec![
            (
                "System.Collections.Generic.IEnumerator`1",
                vec![TypeHandle::builtin(3)],
            ),
            ("System.ICloneable", vec![]),
        ]
    } else {
        vec![]
    }
}

pub(super) fn call(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    name: &str,
) -> Option<VmResult<Option<Value>>> {
    if !e.owner.is_builtin() || !e.signature.has_this || args.is_empty() {
        return None;
    }
    let actual = vm.value_type(&args[0]).ok()?;
    if actual == TypeHandle::builtin(14)
        && e.name == "GetEnumerator"
        && matches!(
            name,
            "System.String"
                | "System.Collections.IEnumerable"
                | "System.Collections.Generic.IEnumerable`1"
        )
    {
        return Some((|| {
            let returned = match name {
                "System.String" => vm.builtin_type(NAME),
                "System.Collections.IEnumerable" => {
                    vm.builtin_type("System.Collections.IEnumerator")
                }
                _ if e.owner.generic_args == [TypeHandle::builtin(3)] => vm.async_named_type(
                    "System.Collections.Generic.IEnumerator`1",
                    &[TypeHandle::builtin(3)],
                ),
                _ => return Err(unsupported(e)),
            };
            if !shape(vm, e, args, true, 0, &[], &returned) {
                return Err(unsupported(e));
            }
            let object = args[0].as_object()?;
            let _text = vm.heap.root(object)?;
            let ty = vm.builtin_type(NAME);
            Ok(Some(Value::Object(vm.heap.allocate(
                ObjectData::Instance {
                    ty: ty.clone(),
                    fields: crate::value::FieldMap::from_iter([
                        (field(&ty, TEXT), args[0].clone()),
                        (field(&ty, INDEX), Value::I32(-1)),
                    ]),
                },
            )?)))
        })());
    }
    if !actual.is_builtin()
        || vm.base_type_name(&actual).ok()?.as_str() != NAME
        || !actual.generic_args.is_empty()
    {
        return None;
    }
    if !matches!(
        name,
        NAME | "System.Collections.IEnumerator"
            | "System.Collections.Generic.IEnumerator`1"
            | "System.IDisposable"
            | "System.ICloneable"
    ) {
        return None;
    }
    Some((|| {
        if !vm.type_assignable(&actual, &e.owner)? {
            return Err(unsupported(e));
        }
        let returned = match e.name.as_str() {
            "MoveNext" if name == NAME || name == "System.Collections.IEnumerator" => {
                TypeHandle::builtin(2)
            }
            "Reset" if name == NAME || name == "System.Collections.IEnumerator" => {
                TypeHandle::builtin(1)
            }
            "Dispose" if name == NAME || name == "System.IDisposable" => TypeHandle::builtin(1),
            "Clone" if name == NAME || name == "System.ICloneable" => TypeHandle::builtin(28),
            "get_Current" if name == NAME => TypeHandle::builtin(3),
            "get_Current" if name == "System.Collections.IEnumerator" => TypeHandle::builtin(28),
            "get_Current"
                if name == "System.Collections.Generic.IEnumerator`1"
                    && e.owner.generic_args == [TypeHandle::builtin(3)] =>
            {
                TypeHandle::builtin(3)
            }
            _ => return Err(unsupported(e)),
        };
        if !shape(vm, e, args, true, 0, &[], &returned) {
            return Err(unsupported(e));
        }
        let receiver = &args[0];
        let _root = vm.heap.root(receiver.as_object()?)?;
        match e.name.as_str() {
            "Dispose" => {
                vm.async_set(receiver, TEXT, Value::Null)?;
                Ok(None)
            }
            "Reset" => {
                vm.async_set(receiver, INDEX, Value::I32(-1))?;
                Ok(None)
            }
            "Clone" => {
                let data = vm.heap.get(receiver.as_object()?)?.clone();
                Ok(Some(Value::Object(vm.heap.allocate(data)?)))
            }
            "MoveNext" | "get_Current" => {
                let text = vm.async_get(receiver, TEXT)?;
                if matches!(text, Value::Null) {
                    return Err(managed(
                        "System.NullReferenceException",
                        "Disposed CharEnumerator",
                    )
                    .into());
                }
                let index = vm.async_i32(receiver, INDEX, -1)?;
                let ObjectData::String(units) = vm.heap.get(text.as_object()?)? else {
                    return Err(invalid("CharEnumerator string storage").into());
                };
                let length = i32::try_from(units.len())
                    .map_err(|_| invalid("String length exceeds Int32"))?;
                if e.name == "get_Current" {
                    if index < 0 || index >= length {
                        return Err(managed(
                            "System.InvalidOperationException",
                            "Enumeration has not started or has already finished.",
                        )
                        .into());
                    }
                    let value = Value::I32(units[index as usize] as i32);
                    Ok(Some(if name == "System.Collections.IEnumerator" {
                        vm.box_for_type(value, &TypeHandle::builtin(3))?
                    } else {
                        value
                    }))
                } else {
                    let next = index.wrapping_add(1);
                    let success = next < length;
                    vm.async_set(
                        receiver,
                        INDEX,
                        Value::I32(if success { next } else { length }),
                    )?;
                    Ok(Some(Value::I32(i32::from(success))))
                }
            }
            _ => Err(unsupported(e)),
        }
    })())
}
