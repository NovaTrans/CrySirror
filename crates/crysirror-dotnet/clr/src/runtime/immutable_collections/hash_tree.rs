//! Hash-ordered AVL nodes with a first entry and a persistent rank tree for
//! collisions. Bucket values are copied; their unfrozen collision nodes may be
//! edited in place before a bulk operation publishes its final root/count.
use super::*;
use tree::{child, is_empty, item, size, LEFT, RIGHT};
const HASH: u32 = 0xfa23_0140;
pub(super) const FIRST: u32 = 0xfa23_0141;
pub(super) const REST: u32 = 0xfa23_0142;

pub(super) fn hash_kind(kind: Family) -> bool {
    matches!(kind, Family::Dictionary | Family::HashSet)
}
fn item_key(vm: &Runtime, entry: &Value, kind: Family) -> Result<Value> {
    if kind.dictionary() {
        let Value::Struct(pair) = entry else {
            return Err(invalid("hash dictionary pair"));
        };
        vm.ordered_pair_parts(entry, &pair.ty).map(|x| x.0)
    } else {
        Ok(entry.clone())
    }
}
fn item_value(vm: &Runtime, entry: &Value) -> Result<Value> {
    let Value::Struct(pair) = entry else {
        return Err(invalid("hash dictionary pair"));
    };
    vm.ordered_pair_parts(entry, &pair.ty).map(|x| x.1)
}
fn bucket(
    vm: &mut Runtime,
    ty: &TypeHandle,
    kind: Family,
    hash: i32,
    first: Value,
    rest: Value,
) -> Value {
    let element = element(vm, ty, kind);
    let ty = generic(vm, "UnityClr.ImmutableHashBucket`1", &[element]);
    Value::Struct(Box::new(StructValue {
        fields: crate::value::FieldMap::from_iter([
            (field(&ty, HASH), Value::I32(hash)),
            (field(&ty, FIRST), first),
            (field(&ty, REST), rest),
        ]),
        ty,
    }))
}
pub(super) fn rest(vm: &Runtime, bucket: &Value) -> Result<Value> {
    get(vm, bucket, REST)
}
pub(super) fn first(vm: &Runtime, bucket: &Value) -> Result<Value> {
    get(vm, bucket, FIRST)
}
fn hash_key(vm: &Runtime, node: &Value) -> Result<i32> {
    number(vm, &item(vm, node)?, HASH, 0)
}
fn hash_node(vm: &mut Runtime, bucket: Value, left: Value, right: Value) -> VmResult<Value> {
    let ty = vm.value_type(&bucket)?;
    let outer = generic(vm, "UnityClr.ImmutableHashOuter`1", &[ty]);
    tree::node(vm, &outer, Family::SortedSet, bucket, left, right, false)
}
fn outer_find(vm: &mut Runtime, mut root: Value, hash: i32) -> VmResult<Value> {
    while !is_empty(&root) {
        charge(vm, 1)?;
        let k = hash_key(vm, &root)?;
        if k == hash {
            return Ok(root);
        }
        root = child(vm, &root, if hash < k { LEFT } else { RIGHT })?;
    }
    Ok(Value::Null)
}
fn equal_buckets(
    vm: &mut Runtime,
    before: &Value,
    after: &Value,
    ty: &TypeHandle,
    kind: Family,
    cmp: &Value,
    vcmp: &Value,
) -> VmResult<bool> {
    if rest(vm, before)? != rest(vm, after)? {
        return Ok(false);
    }
    let old = first(vm, before)?;
    let new = first(vm, after)?;
    if kind.dictionary() {
        let oldkey = item_key(vm, &old, kind)?;
        let newkey = item_key(vm, &new, kind)?;
        if !vm.linq_equal(&ty.generic_args[0], &oldkey, &newkey, cmp)? {
            return Ok(false);
        }
        let old = item_value(vm, &old)?;
        let new = item_value(vm, &new)?;
        vm.linq_equal(&ty.generic_args[1], &old, &new, vcmp)
    } else if vm.is_value_type(&ty.generic_args[0])? {
        vm.linq_equal(&ty.generic_args[0], &old, &new, cmp)
    } else {
        Ok(old == new)
    }
}
fn outer_set_changed(
    vm: &mut Runtime,
    root: Value,
    hash: i32,
    bucket: Value,
    ty: &TypeHandle,
    kind: Family,
    cmp: &Value,
    vcmp: &Value,
) -> VmResult<(Value, bool)> {
    charge(vm, 1)?;
    if is_empty(&root) {
        return hash_node(vm, bucket, Value::Null, Value::Null).map(|n| (n, true));
    }
    let key = hash_key(vm, &root)?;
    let result = if hash == key {
        let old = item(vm, &root)?;
        if equal_buckets(vm, &old, &bucket, ty, kind, cmp, vcmp)? {
            return Ok((root, false));
        }
        let left = child(vm, &root, LEFT)?;
        let right = child(vm, &root, RIGHT)?;
        hash_node(vm, bucket, left, right)?
    } else {
        let which = if hash < key { LEFT } else { RIGHT };
        let old = child(vm, &root, which)?;
        let (next, changed) = outer_set_changed(vm, old, hash, bucket, ty, kind, cmp, vcmp)?;
        if !changed {
            return Ok((root, false));
        }
        if which == LEFT {
            tree::mutate(vm, &root, Some(next), None, None)?
        } else {
            tree::mutate(vm, &root, None, Some(next), None)?
        }
    };
    tree::balance(vm, result, false).map(|n| (n, true))
}
fn outer_set(
    vm: &mut Runtime,
    root: Value,
    hash: i32,
    bucket: Value,
    ty: &TypeHandle,
    kind: Family,
    cmp: &Value,
    vcmp: &Value,
) -> VmResult<Value> {
    outer_set_changed(vm, root, hash, bucket, ty, kind, cmp, vcmp).map(|p| p.0)
}
fn outer_remove(vm: &mut Runtime, root: Value, hash: i32) -> VmResult<Value> {
    if is_empty(&root) {
        return Ok(root);
    }
    charge(vm, 1)?;
    let key = hash_key(vm, &root)?;
    let left = child(vm, &root, LEFT)?;
    let right = child(vm, &root, RIGHT)?;
    let result = if key == hash {
        if is_empty(&left) {
            return Ok(right);
        }
        if is_empty(&right) {
            return Ok(left);
        }
        let next = tree::at(vm, right.clone(), 0)?;
        let key = hash_key(vm, &next)?;
        let right = outer_remove(vm, right, key)?;
        tree::mutate(vm, &next, Some(left), Some(right), None)?
    } else if hash < key {
        let next = outer_remove(vm, left.clone(), hash)?;
        tree::mutate(vm, &root, Some(next), None, None)?
    } else {
        let next = outer_remove(vm, right.clone(), hash)?;
        tree::mutate(vm, &root, None, Some(next), None)?
    };
    tree::balance(vm, result, false)
}
fn collision_find(
    vm: &mut Runtime,
    root: Value,
    wanted: &Value,
    ty: &TypeHandle,
    kind: Family,
    cmp: &Value,
) -> VmResult<Option<(i32, Value)>> {
    let mut stack = Vec::new();
    tree_list::push_left(vm, &mut stack, root)?;
    let mut index = 0;
    while let Some(node) = stack.pop() {
        let right = child(vm, &node, RIGHT)?;
        tree_list::push_left(vm, &mut stack, right)?;
        vm.transient_roots.extend_from_slice(&stack);
        vm.transient_roots.push(node.clone());
        charge(vm, 1)?;
        let stored = item(vm, &node)?;
        let key = item_key(vm, &stored, kind)?;
        if vm.linq_equal(&ty.generic_args[0], wanted, &key, cmp)? {
            return Ok(Some((index, stored)));
        }
        index += 1;
    }
    Ok(None)
}
fn found_value(vm: &mut Runtime, entry: Value, ty: &TypeHandle, kind: Family) -> Result<Value> {
    let value = if kind.dictionary() {
        item_value(vm, &entry)?
    } else {
        Value::Null
    };
    let element = element(vm, ty, kind);
    let ty = generic(vm, "UnityClr.ImmutableHashLookup`1", &[element]);
    Ok(Value::Struct(Box::new(StructValue {
        fields: crate::value::FieldMap::from_iter([
            (field(&ty, tree::ITEM), entry),
            (field(&ty, tree::VALUE), value),
        ]),
        ty,
    })))
}
pub(super) fn find(
    vm: &mut Runtime,
    root: Value,
    wanted: &Value,
    ty: &TypeHandle,
    kind: Family,
    cmp: &Value,
) -> VmResult<(Value, i32)> {
    if kind.dictionary() {
        null_item(vm, wanted, "key")?;
    }
    let hash = vm.linq_hash(&ty.generic_args[0], wanted, cmp)?;
    let node = outer_find(vm, root, hash)?;
    if is_empty(&node) {
        return Ok((Value::Null, -1));
    }
    let bucket = item(vm, &node)?;
    let first = first(vm, &bucket)?;
    let key = item_key(vm, &first, kind)?;
    if vm.linq_equal(&ty.generic_args[0], wanted, &key, cmp)? {
        return found_value(vm, first, ty, kind)
            .map(|v| (v, 0))
            .map_err(Into::into);
    }
    let rest = rest(vm, &bucket)?;
    if let Some((_, entry)) = collision_find(vm, rest, wanted, ty, kind, cmp)? {
        found_value(vm, entry, ty, kind)
            .map(|v| (v, 0))
            .map_err(Into::into)
    } else {
        Ok((Value::Null, -1))
    }
}
pub(super) fn add(
    vm: &mut Runtime,
    root: Value,
    entry: Value,
    ty: &TypeHandle,
    kind: Family,
    cmp: &Value,
    vcmp: &Value,
    replace: bool,
) -> VmResult<(Value, i32, bool)> {
    let wanted = item_key(vm, &entry, kind)?;
    if kind.dictionary() {
        null_item(vm, &wanted, "key")?;
    }
    let hash = vm.linq_hash(&ty.generic_args[0], &wanted, cmp)?;
    let outer = outer_find(vm, root.clone(), hash)?;
    let (new, delta, changed) = if is_empty(&outer) {
        (bucket(vm, ty, kind, hash, entry, Value::Null), 1, true)
    } else {
        let old = item(vm, &outer)?;
        let first = first(vm, &old)?;
        let stored = item_key(vm, &first, kind)?;
        let rest = rest(vm, &old)?;
        let at = if vm.linq_equal(&ty.generic_args[0], &wanted, &stored, cmp)? {
            Some((-1, first.clone()))
        } else {
            collision_find(vm, rest.clone(), &wanted, ty, kind, cmp)?
        };
        if let Some((index, before)) = at {
            if !kind.dictionary() {
                return Ok((root, 0, false));
            }
            if !replace {
                let before = item_value(vm, &before)?;
                let after = item_value(vm, &entry)?;
                if vm.linq_equal(&ty.generic_args[1], &before, &after, vcmp)? {
                    return Ok((root, 0, false));
                }
                return Err(error_format::duplicate_key(vm, wanted, &ty.generic_args[0]));
            }
            if index < 0 {
                (bucket(vm, ty, kind, hash, entry, rest), 0, true)
            } else {
                let rest = tree_list::replace(vm, rest, index, entry)?;
                (bucket(vm, ty, kind, hash, first, rest), 0, true)
            }
        } else {
            let index = size(vm, &rest)?;
            let element = element(vm, ty, kind);
            let list = generic(vm, Family::List.name(), &[element]);
            let rest = tree_list::insert(vm, rest, index, entry, &list, Family::List)?;
            (bucket(vm, ty, kind, hash, first, rest), 1, true)
        }
    };
    vm.transient_roots.push(new.clone());
    outer_set(vm, root, hash, new, ty, kind, cmp, vcmp).map(|r| (r, delta, changed))
}
pub(super) fn remove(
    vm: &mut Runtime,
    root: Value,
    wanted: &Value,
    ty: &TypeHandle,
    kind: Family,
    cmp: &Value,
    vcmp: &Value,
) -> VmResult<(Value, bool)> {
    if kind.dictionary() {
        null_item(vm, wanted, "key")?;
    }
    let hash = vm.linq_hash(&ty.generic_args[0], wanted, cmp)?;
    let outer = outer_find(vm, root.clone(), hash)?;
    if is_empty(&outer) {
        return Ok((root, false));
    }
    let old = item(vm, &outer)?;
    let first = first(vm, &old)?;
    let stored = item_key(vm, &first, kind)?;
    let rest = rest(vm, &old)?;
    let new = if vm.linq_equal(&ty.generic_args[0], &stored, wanted, cmp)? {
        if is_empty(&rest) {
            return outer_remove(vm, root, hash).map(|r| (r, true));
        }
        let left = child(vm, &rest, LEFT)?;
        let index = size(vm, &left)?;
        let first = item(vm, &rest)?;
        let rest = tree_list::remove(vm, rest, index)?;
        bucket(vm, ty, kind, hash, first, rest)
    } else if let Some((index, _)) = collision_find(vm, rest.clone(), wanted, ty, kind, cmp)? {
        let rest = tree_list::remove(vm, rest, index)?;
        bucket(vm, ty, kind, hash, first, rest)
    } else {
        return Ok((root, false));
    };
    vm.transient_roots.push(new.clone());
    outer_set(vm, root, hash, new, ty, kind, cmp, vcmp).map(|r| (r, true))
}
pub(super) fn build(
    vm: &mut Runtime,
    ty: &TypeHandle,
    kind: Family,
    items: &[Value],
    cmp: &Value,
    vcmp: &Value,
    replace: bool,
) -> VmResult<Value> {
    let mut root = Value::Null;
    for item in items {
        root = add(vm, root, item.clone(), ty, kind, cmp, vcmp, replace)?.0;
    }
    Ok(root)
}
pub(super) fn append_values(vm: &Runtime, bucket: &Value, values: &mut Vec<Value>) -> Result<()> {
    values.push(first(vm, bucket)?);
    let mut stack = Vec::new();
    tree_list::push_left(vm, &mut stack, rest(vm, bucket)?)?;
    while let Some(node) = stack.pop() {
        values.push(item(vm, &node)?);
        let right = child(vm, &node, RIGHT)?;
        tree_list::push_left(vm, &mut stack, right)?;
    }
    Ok(())
}
