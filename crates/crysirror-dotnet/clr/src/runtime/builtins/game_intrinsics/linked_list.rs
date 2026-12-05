//! Permit the in-memory BCL list operations used by the managed callback lists.
//! Shape checks, node ownership, links, count and mutations are shared with the
//! standalone CLR collection implementation.
use super::*;

pub(super) fn call(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    key: &MethodKey,
) -> Option<VmResult<Option<Value>>> {
    if !e.owner.is_builtin() || !e.signature.has_this || e.owner.generic_args.len() != 1 {
        return None;
    }
    match (key.type_name.as_str(), e.name.as_str()) {
        (
            "System.Collections.Generic.LinkedList`1",
            ".ctor" | "get_Count" | "get_First" | "AddLast" | "Remove" | "RemoveFirst",
        )
        | (
            "System.Collections.Generic.LinkedListNode`1",
            ".ctor" | "get_Next" | "get_Value" | "set_Value",
        ) => vm.linked_priority_call(e, args),
        _ => None,
    }
}
