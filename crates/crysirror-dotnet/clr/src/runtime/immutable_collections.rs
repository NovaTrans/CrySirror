//! Persistent managed collection values and independently mutable builders.
//! Published arrays and frozen AVL nodes are immutable. Builders edit only
//! their mutable backing or unfrozen nodes; escaped interior references retain
//! the actual traced owner. No host pointer represents a managed collection.
use super::*;
mod array_builder;
mod array_extensions;
mod atomic;
mod enumeration;
mod error_format;
mod factory;
mod hash_tree;
mod interop;
mod keyed;
mod sequence;
mod sorted_dictionary;
mod sorted_set;
#[cfg(test)]
mod sorted_set_tests;
#[cfg(test)]
mod tests;
mod tree;
mod tree_enum;
mod tree_keyed;
mod tree_list;
mod tree_list_read;
#[cfg(test)]
mod tree_tests;
mod views;

const DATA: u32 = 0xfa23_0001;
const HASHES: u32 = 0xfa23_0002;
const KEY_COMPARER: u32 = 0xfa23_0003;
const VALUE_COMPARER: u32 = 0xfa23_0004;
const CAPACITY: u32 = 0xfa23_0005;
const VERSION: u32 = 0xfa23_0006;
const CACHED: u32 = 0xfa23_0007;
const EMPTY: u32 = 0xfa23_0008;
const VALUES: u32 = 0xfa23_0009;
const OWNER: u32 = 0xfa23_0010;
const POSITION: u32 = 0xfa23_0011;
const MODE: u32 = 0xfa23_0012;
const DISPOSED: u32 = 0xfa23_0013;
const CURRENT: u32 = 0xfa23_0014;
const SYNC_ROOT: u32 = 0xfa23_0015;
const KEYS: u32 = 0xfa23_0016;
const ARRAY_STORAGE: u32 = 0xfa23_0017;
const ARRAY_COUNT: u32 = 0xfa23_0018;
const TREE_ROOT: u32 = 0xfa23_0019;
const TREE_STORAGE: u32 = 0xfa23_001a;
const TREE_COUNT: u32 = 0xfa23_001b;
const PAIR: &str = "System.Collections.Generic.KeyValuePair`2";

impl Runtime {
    pub(crate) fn immutable_sorted_pair_error(
        &mut self,
        ty: &TypeHandle,
        key: Value,
        value: Value,
    ) -> Trap {
        let pair = generic(self, PAIR, &ty.generic_args);
        let entry = self.ordered_pair(&pair, key, value);
        error_format::duplicate_pair(self, entry, &pair)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Family {
    Array,
    List,
    Dictionary,
    HashSet,
    SortedDictionary,
    SortedSet,
    Queue,
    Stack,
    FrozenDictionary,
    FrozenSet,
}
impl Family {
    fn name(self) -> &'static str {
        match self {
            Self::Array => "System.Collections.Immutable.ImmutableArray`1",
            Self::List => "System.Collections.Immutable.ImmutableList`1",
            Self::Dictionary => "System.Collections.Immutable.ImmutableDictionary`2",
            Self::HashSet => "System.Collections.Immutable.ImmutableHashSet`1",
            Self::SortedDictionary => "System.Collections.Immutable.ImmutableSortedDictionary`2",
            Self::SortedSet => "System.Collections.Immutable.ImmutableSortedSet`1",
            Self::Queue => "System.Collections.Immutable.ImmutableQueue`1",
            Self::Stack => "System.Collections.Immutable.ImmutableStack`1",
            Self::FrozenDictionary => "System.Collections.Frozen.FrozenDictionary`2",
            Self::FrozenSet => "System.Collections.Frozen.FrozenSet`1",
        }
    }
    fn dictionary(self) -> bool {
        matches!(
            self,
            Self::Dictionary | Self::SortedDictionary | Self::FrozenDictionary
        )
    }
    fn set(self) -> bool {
        matches!(self, Self::HashSet | Self::SortedSet | Self::FrozenSet)
    }
    fn sorted(self) -> bool {
        matches!(self, Self::SortedSet | Self::SortedDictionary)
    }
    fn frozen(self) -> bool {
        matches!(self, Self::FrozenSet | Self::FrozenDictionary)
    }
    fn sequence(self) -> bool {
        matches!(self, Self::Array | Self::List | Self::Queue | Self::Stack)
    }
    fn tree(self) -> bool {
        matches!(
            self,
            Self::List
                | Self::SortedSet
                | Self::SortedDictionary
                | Self::HashSet
                | Self::Dictionary
        )
    }
    fn arity(self) -> usize {
        if self.dictionary() {
            2
        } else {
            1
        }
    }
}
fn family(name: &str) -> Option<Family> {
    let head = name.split('+').next()?;
    match head {
        "System.Collections.Immutable.ImmutableArray`1" => Some(Family::Array),
        "System.Collections.Immutable.ImmutableList`1" => Some(Family::List),
        "System.Collections.Immutable.ImmutableDictionary`2" => Some(Family::Dictionary),
        "System.Collections.Immutable.ImmutableHashSet`1" => Some(Family::HashSet),
        "System.Collections.Immutable.ImmutableSortedDictionary`2" => {
            Some(Family::SortedDictionary)
        }
        "System.Collections.Immutable.ImmutableSortedSet`1" => Some(Family::SortedSet),
        "System.Collections.Immutable.ImmutableQueue`1" => Some(Family::Queue),
        "System.Collections.Immutable.ImmutableStack`1" => Some(Family::Stack),
        "System.Collections.Frozen.FrozenDictionary`2"
        | "System.Collections.Frozen.DefaultFrozenDictionary`2"
        | "System.Collections.Frozen.EmptyFrozenDictionary`2" => Some(Family::FrozenDictionary),
        "System.Collections.Frozen.FrozenSet`1"
        | "System.Collections.Frozen.DefaultFrozenSet`1"
        | "System.Collections.Frozen.EmptyFrozenSet`1" => Some(Family::FrozenSet),
        _ => None,
    }
}
fn generic(vm: &mut Runtime, name: &str, args: &[TypeHandle]) -> TypeHandle {
    let mut ty = vm.builtin_type(name);
    ty.generic_args = (args.to_vec()).into();
    ty
}
fn field(ty: &TypeHandle, token: u32) -> FieldHandle {
    FieldHandle::new(usize::MAX, token, ty.clone())
}
fn unsupported(e: &ExternalMethod) -> Trap {
    Error::Unsupported(format!(
        "immutable collection overload {} {:?}",
        e.name, e.signature
    ))
    .into()
}
fn parameter(vm: &mut Runtime, kind: &str, name: &str) -> Trap {
    vm.completion_parameter_error(kind, name)
}
fn readonly() -> Trap {
    managed("System.NotSupportedException", "collection is read-only").into()
}
fn modified() -> Trap {
    managed(
        "System.InvalidOperationException",
        "collection was modified during the operation",
    )
    .into()
}
fn charge(vm: &mut Runtime, count: usize) -> Result<()> {
    vm.steps = vm
        .steps
        .checked_add(count as u64)
        .ok_or_else(|| Error::ResourceLimit("immutable collection budget overflow".into()))?;
    if vm.config.max_steps.is_some_and(|max| vm.steps > max) {
        return Err(Error::ResourceLimit(
            "immutable collection execution budget exhausted".into(),
        ));
    }
    Ok(())
}
fn boolean(value: bool) -> Option<Value> {
    Some(Value::I32(i32::from(value)))
}

pub(super) fn is_value_type(name: &str) -> bool {
    name == Family::Array.name() || family(name).is_some() && name.ends_with("+Enumerator")
}
pub(super) fn uses_exact_enumerable_bridge(vm: &Runtime, ty: &TypeHandle) -> bool {
    ty.is_builtin()
        && vm.base_type_name(ty).ok().is_some_and(|name| {
            family(&name).is_some() && !name.contains("+Enumerator")
                || views::recognizes(&name)
                || tree_enum::recognizes(&name)
        })
}
pub(super) fn default_value(vm: &mut Runtime, ty: &TypeHandle) -> Result<Option<Value>> {
    let name = vm.base_type_name(ty)?;
    Ok(is_value_type(&name).then(|| Value::Struct(Box::new(StructValue::new(ty.clone())))))
}
pub(super) fn parents(
    vm: &mut Runtime,
    name: &str,
    ty: &TypeHandle,
) -> Result<Vec<(&'static str, Vec<TypeHandle>)>> {
    if name == sorted_dictionary::PAIR_COMPARER {
        let pair = generic(vm, PAIR, &ty.generic_args);
        return Ok(vec![("System.Collections.Generic.IComparer`1", vec![pair])]);
    }
    if views::recognizes(name) {
        return Ok(views::parents(name, ty));
    }
    if tree_enum::recognizes(name) {
        return Ok(tree_enum::parents(ty));
    }
    let mut result = Vec::new();
    if name.starts_with("System.Collections.Immutable.IImmutable") {
        match name {
            "System.Collections.Immutable.IImmutableList`1" => result.push((
                "System.Collections.Generic.IReadOnlyList`1",
                ty.generic_args.to_vec(),
            )),
            "System.Collections.Immutable.IImmutableSet`1" => result.push((
                "System.Collections.Generic.IReadOnlyCollection`1",
                ty.generic_args.to_vec(),
            )),
            "System.Collections.Immutable.IImmutableDictionary`2" => result.push((
                "System.Collections.Generic.IReadOnlyDictionary`2",
                ty.generic_args.to_vec(),
            )),
            "System.Collections.Immutable.IImmutableQueue`1"
            | "System.Collections.Immutable.IImmutableStack`1" => result.push((
                "System.Collections.Generic.IEnumerable`1",
                ty.generic_args.to_vec(),
            )),
            _ => {}
        }
        return Ok(result);
    }
    let Some(kind) = family(name) else {
        return Ok(result);
    };
    if ty.generic_args.len() != kind.arity() {
        return Ok(result);
    }
    let element = if kind.dictionary() {
        generic(vm, PAIR, &ty.generic_args)
    } else {
        ty.generic_args[0].clone()
    };
    if name.ends_with("+Enumerator")
        && matches!(kind, Family::Array | Family::Queue | Family::Stack)
    {
        return Ok(result);
    }
    if name.contains("+Enumerator") {
        result.push(("System.Collections.Generic.IEnumerator`1", (vec![element]).into()));
        if kind.dictionary() {
            result.push(("System.Collections.IDictionaryEnumerator", (vec![]).into()));
        }
        return Ok(result);
    }
    if kind.frozen() && name != kind.name() {
        result.push((kind.name(), ty.generic_args.to_vec()));
        return Ok(result);
    }
    let builder = name.ends_with("+Builder");
    if kind.dictionary() {
        result.push((
            "System.Collections.Generic.IDictionary`2",
            ty.generic_args.to_vec(),
        ));
        result.push((
            "System.Collections.Generic.IReadOnlyDictionary`2",
            ty.generic_args.to_vec(),
        ));
        result.push(("System.Collections.IDictionary", (vec![]).into()));
        if !builder && !kind.frozen() {
            result.push((
                "System.Collections.Immutable.IImmutableDictionary`2",
                ty.generic_args.to_vec(),
            ));
        }
    } else if matches!(kind, Family::Array | Family::List | Family::SortedSet)
        && !(builder && kind == Family::SortedSet)
    {
        result.push((
            "System.Collections.Generic.IList`1",
            ty.generic_args.to_vec(),
        ));
        result.push((
            "System.Collections.Generic.IReadOnlyList`1",
            ty.generic_args.to_vec(),
        ));
        if !(builder && kind == Family::Array) {
            result.push(("System.Collections.IList", (vec![]).into()));
        }
        if !builder && matches!(kind, Family::Array | Family::List) {
            result.push((
                "System.Collections.Immutable.IImmutableList`1",
                ty.generic_args.to_vec(),
            ));
        }
    }
    if kind.set() {
        result.push(("System.Collections.Generic.ISet`1", ty.generic_args.to_vec()));
        if !builder {
            result.push((
                "System.Collections.Generic.IReadOnlySet`1",
                ty.generic_args.to_vec(),
            ));
        }
        if !builder && !kind.frozen() {
            result.push((
                "System.Collections.Immutable.IImmutableSet`1",
                ty.generic_args.to_vec(),
            ));
        }
    }
    if matches!(kind, Family::Queue | Family::Stack) {
        result.push((
            if kind == Family::Queue {
                "System.Collections.Immutable.IImmutableQueue`1"
            } else {
                "System.Collections.Immutable.IImmutableStack`1"
            },
            ty.generic_args.to_vec(),
        ));
    } else {
        result.push((
            "System.Collections.Generic.ICollection`1",
            (vec![element.clone()]).into(),
        ));
        result.push((
            "System.Collections.Generic.IReadOnlyCollection`1",
            (vec![element.clone()]).into(),
        ));
        if !(builder && matches!(kind, Family::Array | Family::HashSet)) {
            result.push(("System.Collections.ICollection", (vec![]).into()));
        }
    }
    result.push(("System.Collections.Generic.IEnumerable`1", (vec![element]).into()));
    if kind == Family::Array && !builder {
        result.push(("System.IEquatable`1", (vec![ty.clone()]).into()));
        result.push(("System.Collections.IStructuralEquatable", (vec![]).into()));
        result.push(("System.Collections.IStructuralComparable", (vec![]).into()));
        result.push(("System.Collections.Immutable.IImmutableArray", (vec![]).into()));
    }
    Ok(result)
}

fn get(vm: &Runtime, value: &Value, token: u32) -> Result<Value> {
    match vm.deref(value)? {
        Value::Struct(record) => Ok(record
            .fields
            .get(&field(&record.ty, token))
            .cloned()
            .unwrap_or(Value::Null)),
        Value::Object(object) => match vm.heap.get(object)? {
            ObjectData::Instance { ty, fields } => Ok(fields
                .get(&field(ty, token))
                .cloned()
                .unwrap_or(Value::Null)),
            ObjectData::Boxed { value, .. } => get(vm, value, token),
            _ => Err(invalid(
                "immutable collection storage has wrong object kind",
            )),
        },
        _ => Err(invalid("immutable collection needs managed storage")),
    }
}
fn number(vm: &Runtime, value: &Value, token: u32, default: i32) -> Result<i32> {
    let value = get(vm, value, token)?;
    if matches!(value, Value::Null) {
        Ok(default)
    } else {
        value.as_i32()
    }
}
fn put(vm: &mut Runtime, receiver: &Value, token: u32, value: Value) -> Result<()> {
    match receiver {
        Value::ByRef(address) => {
            let mut current = vm.read_byref(address)?;
            if let Value::Struct(record) = &mut current {
                record.fields.insert(field(&record.ty, token), value);
                vm.write_byref(address, current)
            } else {
                put(vm, &current, token, value)
            }
        }
        Value::Object(object) => match vm.heap.get_mut(*object)? {
            ObjectData::Instance { ty, fields } => {
                fields.insert(field(ty, token), value);
                Ok(())
            }
            ObjectData::Boxed {
                value: Value::Struct(record),
                ..
            } => {
                record.fields.insert(field(&record.ty, token), value);
                Ok(())
            }
            _ => Err(invalid("immutable collection receiver is not writable")),
        },
        _ => Err(invalid("immutable value requires an addressable receiver")),
    }
}
fn array_values(vm: &Runtime, array: ObjectRef) -> Result<Vec<Value>> {
    match vm.heap.get(array)? {
        ObjectData::Array {
            elements,
            lengths,
            lower_bounds,
            ..
        } if lengths.len() == 1 && lower_bounds == &[0] => Ok(elements.to_vec()),
        _ => Err(invalid("immutable storage is not a vector")),
    }
}
struct Snapshot {
    data: ObjectRef,
    _roots: Vec<RootedObject>,
    values: Vec<Value>,
}
fn snapshot(vm: &Runtime, receiver: &Value) -> Result<Snapshot> {
    if number(vm, receiver, TREE_STORAGE, 0)? != 0 {
        return tree::snapshot(vm, receiver);
    }
    let data = get(vm, receiver, DATA)?;
    if matches!(data, Value::Null) {
        return Err(managed(
            "System.NullReferenceException",
            "uninitialized ImmutableArray",
        ));
    }
    let data = data.as_object()?;
    let mut roots = vec![vm.heap.root(data)?];
    let storage = get(vm, receiver, ARRAY_STORAGE)?;
    let values = if let Value::Object(storage) = storage {
        // Array builders keep an explicit logical count and address the mutable
        // capacity backing. Comparer callbacks observe already completed writes.
        if storage != data {
            roots.push(vm.heap.root(storage)?);
        }
        let count = number(vm, receiver, ARRAY_COUNT, 0)?;
        let live = match vm.heap.get(storage)? {
            ObjectData::Array { elements, .. } if count >= 0 => elements
                .get_range(..count as usize)
                .ok_or_else(|| invalid("array builder count exceeds its backing"))?,
            _ => return Err(invalid("array builder count exceeds its backing")),
        };
        // Callback mutations can remove a value from the array. Retain owners
        // of this operation's snapshot until it has finished using them.
        let mut objects = HashSet::default();
        for value in &live {
            value.visit_object_refs(|object| {
                objects.insert(object);
            });
        }
        for object in objects {
            roots.push(vm.heap.root(object)?);
        }
        live
    } else {
        array_values(vm, data)?
    };
    Ok(Snapshot {
        data,
        _roots: roots,
        values,
    })
}
fn element(vm: &mut Runtime, ty: &TypeHandle, kind: Family) -> TypeHandle {
    if kind.dictionary() {
        generic(vm, PAIR, &ty.generic_args)
    } else {
        ty.generic_args[0].clone()
    }
}
fn make(
    vm: &mut Runtime,
    ty: TypeHandle,
    kind: Family,
    items: Vec<Value>,
    key_comparer: Value,
    value_comparer: Value,
) -> VmResult<Value> {
    if kind.tree() {
        return tree::from_items(vm, ty, kind, items, key_comparer, value_comparer);
    }
    if items.len() > i32::MAX as usize {
        return Err(
            Error::ResourceLimit("immutable collection exceeds Int32 length".into()).into(),
        );
    }
    charge(vm, items.len())?;
    let item_type = element(vm, &ty, kind);
    let data = vm.make_array(item_type, items)?;
    let _root = vm.heap.root(data)?;
    make_with_data(vm, ty, kind, data, key_comparer, value_comparer)
}
fn make_with_data(
    vm: &mut Runtime,
    ty: TypeHandle,
    kind: Family,
    data: ObjectRef,
    key_comparer: Value,
    value_comparer: Value,
) -> VmResult<Value> {
    if kind.tree() {
        let items = array_values(vm, data)?;
        return tree::from_items(vm, ty, kind, items, key_comparer, value_comparer);
    }
    let size = match vm.heap.get(data)? {
        ObjectData::Array { elements, .. } => elements.len(),
        _ => return Err(invalid("immutable data is not an array").into()),
    };
    let fields = HashMap::from_iter([
        (field(&ty, DATA), Value::Object(data)),
        (field(&ty, KEY_COMPARER), key_comparer),
        (field(&ty, VALUE_COMPARER), value_comparer),
        (field(&ty, VERSION), Value::I32(0)),
        (field(&ty, CAPACITY), Value::I32(size as i32)),
        (field(&ty, CACHED), Value::Null),
    ]);
    if kind == Family::Array && vm.base_type_name(&ty)? == kind.name() {
        Ok(Value::Struct(Box::new(StructValue { ty, fields: fields.into() })))
    } else {
        Ok(Value::Object(
            vm.heap.allocate(ObjectData::Instance { ty, fields: fields.into() })?,
        ))
    }
}
fn empty(vm: &mut Runtime, ty: &TypeHandle, kind: Family) -> VmResult<Value> {
    let key = field(ty, EMPTY);
    if let Some(value) = vm.statics.get(&key) {
        return Ok(value.clone());
    }
    let actual = if kind.frozen() {
        generic(
            vm,
            if kind.dictionary() {
                "System.Collections.Frozen.EmptyFrozenDictionary`2"
            } else {
                "System.Collections.Frozen.EmptyFrozenSet`1"
            },
            &ty.generic_args,
        )
    } else {
        ty.clone()
    };
    let value = if kind.frozen() {
        let element = element(vm, ty, kind);
        let data = vm.arr_empty(&element)?.as_object()?;
        make_with_data(vm, actual, kind, data, Value::Null, Value::Null)?
    } else {
        make(vm, actual, kind, vec![], Value::Null, Value::Null)?
    };
    vm.statics.insert(key, value.clone());
    Ok(value)
}
pub(super) fn intrinsic_field(
    vm: &mut Runtime,
    owner: &TypeHandle,
    name: &str,
) -> Result<Option<(FieldHandle, TypeHandle)>> {
    let owner_name = vm.base_type_name(owner)?;
    let Some(kind) = family(&owner_name) else {
        return Ok(None);
    };
    if name != "Empty"
        || owner_name != kind.name()
        || owner.generic_args.len() != kind.arity()
        || matches!(
            kind,
            Family::Queue | Family::Stack | Family::FrozenSet | Family::FrozenDictionary
        )
    {
        return Ok(None);
    }
    empty(vm, owner, kind).map_err(|error| match error {
        Trap::Error(error) => error,
        Trap::Exception(_) => invalid("immutable Empty initialization threw"),
    })?;
    Ok(Some((field(owner, EMPTY), owner.clone())))
}

fn shape(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    instance: bool,
    parameters: &[TypeHandle],
    returned: &TypeHandle,
    arity: usize,
) -> bool {
    if instance
        && e.name == "GetEnumerator"
        && parameters.is_empty()
        && vm.collection_internal_signature(e, args, parameters, returned)
    {
        return named(
            vm,
            &e.owner,
            "System.Collections.Generic.IEnumerable`1",
            &returned.generic_args,
        ) && returned.generic_args.len() == 1
            && kind_name(vm, returned, "System.Collections.Generic.IEnumerator`1")
            || named(vm, &e.owner, "System.Collections.IEnumerable", &[])
                && named(vm, returned, "System.Collections.IEnumerator", &[]);
    }
    let s = &e.signature;
    s.has_this == instance
        && !s.explicit_this
        && s.calling_convention == 0
        && s.sentinel.is_none()
        && s.generic_arity as usize == arity
        && e.method_args.len() == arity
        && args.len() == parameters.len() + usize::from(instance)
        && s.params.len() == parameters.len()
        && s.params.iter().zip(parameters).all(|(sig, expected)| {
            vm.linq_signature_type_kind(e, sig, 0)
                && vm
                    .resolve_sig(e.assembly, sig, &e.owner.generic_args, &e.method_args)
                    .ok()
                    .as_ref()
                    == Some(expected)
        })
        && vm.linq_signature_type_kind(e, &s.return_type, 0)
        && vm
            .resolve_sig(
                e.assembly,
                &s.return_type,
                &e.owner.generic_args,
                &e.method_args,
            )
            .ok()
            .as_ref()
            == Some(returned)
}
fn resolved(vm: &mut Runtime, e: &ExternalMethod) -> Result<(Vec<TypeHandle>, TypeHandle)> {
    Ok((
        e.signature
            .params
            .iter()
            .map(|sig| vm.resolve_sig(e.assembly, sig, &e.owner.generic_args, &e.method_args))
            .collect::<Result<Vec<_>>>()?,
        vm.resolve_sig(
            e.assembly,
            &e.signature.return_type,
            &e.owner.generic_args,
            &e.method_args,
        )?,
    ))
}
fn values_from(vm: &mut Runtime, source: Value, ty: &TypeHandle) -> VmResult<Vec<Value>> {
    if matches!(source, Value::Null) {
        return Err(parameter(vm, "System.ArgumentNullException", "items"));
    }
    let mark = vm.transient_roots.len();
    vm.transient_roots.push(source.clone());
    let outcome = (|| {
        let cursor = vm.linq_enumerator(source, ty)?;
        vm.transient_roots.push(cursor.clone());
        let mut items = Vec::new();
        let result = (|| {
            while vm.linq_next(&cursor)? {
                charge(vm, 1)?;
                let item = vm.linq_current(&cursor, ty)?;
                if !vm.value_fits(&item, ty)? {
                    return Err(invalid("immutable input element has wrong type").into());
                }
                items
                    .try_reserve(1)
                    .map_err(|_| Error::ResourceLimit("immutable input allocation".into()))?;
                vm.transient_roots.push(item.clone());
                items.push(item);
            }
            Ok(items)
        })();
        vm.complete_with_cleanup(result, std::slice::from_ref(&cursor), |vm| {
            vm.linq_dispose(cursor.clone())
        })
    })();
    vm.transient_roots.truncate(mark);
    if let Ok(items) = &outcome {
        vm.transient_roots.extend_from_slice(items);
    }
    outcome
}
fn expected_version(vm: &Runtime, receiver: &Value) -> Result<i32> {
    number(vm, receiver, VERSION, 0)
}
fn check_version(vm: &Runtime, receiver: &Value, version: i32) -> VmResult<()> {
    if expected_version(vm, receiver)? != version {
        Err(modified())
    } else {
        Ok(())
    }
}
fn builder_commit(
    vm: &mut Runtime,
    receiver: &Value,
    ty: &TypeHandle,
    kind: Family,
    items: Vec<Value>,
) -> VmResult<()> {
    if kind.tree() {
        let root = if hash_tree::hash_kind(kind) {
            let cmp = get(vm, receiver, KEY_COMPARER)?;
            let vcmp = get(vm, receiver, VALUE_COMPARER)?;
            let root = hash_tree::build(vm, ty, kind, &items, &cmp, &vcmp, false)?;
            tree::freeze(vm, &root)?;
            root
        } else {
            tree::from_ordered(vm, ty, kind, &items)?
        };
        return tree::commit(vm, receiver, root, items.len() as i32);
    }
    charge(vm, items.len())?;
    let size = items.len();
    if size > i32::MAX as usize {
        return Err(Error::ResourceLimit("immutable builder exceeds Int32 length".into()).into());
    }
    let capacity = if kind == Family::Array {
        let prior = number(vm, receiver, CAPACITY, 0)? as usize;
        if size > prior {
            size.max(prior.saturating_mul(2)).min(i32::MAX as usize)
        } else {
            prior
        }
    } else {
        size
    };
    if kind == Family::Array {
        array_builder::commit(vm, receiver, ty, &items, capacity)?;
        put(vm, receiver, CAPACITY, Value::I32(capacity as i32))?;
    } else {
        let item_type = element(vm, ty, kind);
        let data = vm.make_array(item_type, items)?;
        put(vm, receiver, DATA, Value::Object(data))?;
    }
    let version = expected_version(vm, receiver)?.wrapping_add(1);
    put(vm, receiver, VERSION, Value::I32(version))?;
    put(vm, receiver, CACHED, Value::Null)?;
    put(vm, receiver, HASHES, Value::Null)?;
    put(vm, receiver, VALUES, Value::Null)?;
    put(vm, receiver, KEYS, Value::Null)?;
    Ok(())
}
fn null_item(vm: &mut Runtime, value: &Value, parameter_name: &str) -> VmResult<()> {
    if matches!(value, Value::Null) {
        Err(vm.reflection_instantiation_error(
            "System.ArgumentNullException",
            &format!("Value cannot be null. (Parameter '{parameter_name}')"),
            Some(parameter_name),
        ))
    } else {
        Ok(())
    }
}

fn kind_name(vm: &Runtime, ty: &TypeHandle, name: &str) -> bool {
    vm.base_type_name(ty).ok().as_deref() == Some(name)
}
fn named(vm: &Runtime, ty: &TypeHandle, name: &str, args: &[TypeHandle]) -> bool {
    kind_name(vm, ty, name) && ty.generic_args == args
}
fn vector(vm: &mut Runtime, ty: &TypeHandle) -> Result<TypeHandle> {
    vm.compound_type(ty.clone(), CompoundTypeKind::Vector)
}
fn reference(vm: &mut Runtime, ty: &TypeHandle) -> Result<TypeHandle> {
    vm.compound_type(ty.clone(), CompoundTypeKind::ByRef)
}
fn require(ok: bool, e: &ExternalMethod) -> VmResult<()> {
    if ok {
        Ok(())
    } else {
        Err(unsupported(e))
    }
}
fn bounds(vm: &mut Runtime, index: i32, length: usize, end: bool, param: &str) -> VmResult<usize> {
    if index < 0 || index as usize > length || (!end && index as usize == length) {
        Err(parameter(vm, "System.ArgumentOutOfRangeException", param))
    } else {
        Ok(index as usize)
    }
}
fn range(vm: &mut Runtime, index: i32, count: i32, length: usize) -> VmResult<(usize, usize)> {
    if index < 0 {
        return Err(parameter(vm, "System.ArgumentOutOfRangeException", "index"));
    }
    if count < 0 {
        return Err(parameter(vm, "System.ArgumentOutOfRangeException", "count"));
    }
    if index as usize > length || count as usize > length - index as usize {
        return Err(parameter(vm, "System.ArgumentException", ""));
    }
    Ok((index as usize, count as usize))
}
fn own_type(vm: &mut Runtime, ty: &TypeHandle, kind: Family) -> TypeHandle {
    generic(vm, kind.name(), &ty.generic_args)
}
fn comparer_type(vm: &mut Runtime, key: &TypeHandle, sorted: bool) -> TypeHandle {
    generic(
        vm,
        if sorted {
            "System.Collections.Generic.IComparer`1"
        } else {
            "System.Collections.Generic.IEqualityComparer`1"
        },
        std::slice::from_ref(key),
    )
}
fn comparer_value(
    vm: &mut Runtime,
    key: &TypeHandle,
    sorted: bool,
    value: Value,
) -> VmResult<Value> {
    if !matches!(value, Value::Null) {
        return Ok(value);
    }
    let owner = generic(
        vm,
        if sorted {
            "System.Collections.Generic.Comparer`1"
        } else {
            "System.Collections.Generic.EqualityComparer`1"
        },
        std::slice::from_ref(key),
    );
    vm.call_external(
        &ExternalMethod {
            assembly: usize::MAX,
            owner: owner.clone(),
            name: "get_Default".into(),
            signature: MethodSig {
                has_this: false,
                explicit_this: false,
                calling_convention: 0,
                generic_arity: 0,
                sentinel: None,
                params: vec![],
                return_type: TypeSig::GenericInst { is_value_type: false, base: owner.token, args: vec![TypeSig::Var(0)] },
            },
            method_args: vec![],
            method_token: None,
        },
        &[],
    )?
    .ok_or_else(|| invalid("default comparer returned void").into())
}
fn effective_comparer(
    vm: &mut Runtime,
    key: &TypeHandle,
    sorted: bool,
    value: Value,
) -> VmResult<Value> {
    if matches!(value, Value::Null) {
        return Ok(value);
    }
    let default = comparer_value(vm, key, sorted, Value::Null)?;
    if value == default {
        Ok(Value::Null)
    } else {
        Ok(value)
    }
}
fn source_values(
    vm: &mut Runtime,
    source: Value,
    source_ty: &TypeHandle,
    item_ty: &TypeHandle,
) -> VmResult<Vec<Value>> {
    let name = vm.base_type_name(source_ty)?;
    if name == "System.Span`1" || name == "System.ReadOnlySpan`1" {
        let (_, _, _, count) = vm.span_parts(&source)?;
        let mut output = Vec::new();
        for index in 0..count {
            let address = span_address(vm, &source, index)?;
            output.push(vm.read_byref(&address)?);
        }
        vm.transient_roots.extend_from_slice(&output);
        return Ok(output);
    }
    if family(&name).is_some() {
        let result = snapshot(vm, &source)?.values;
        vm.transient_roots.extend_from_slice(&result);
        return Ok(result);
    }
    values_from(vm, source, item_ty)
}
fn result_collection(
    vm: &mut Runtime,
    receiver: &Value,
    ty: &TypeHandle,
    kind: Family,
    items: Vec<Value>,
    changed: bool,
) -> VmResult<Value> {
    if !changed {
        return vm.deref(receiver).map_err(Into::into);
    }
    let comparer = get(vm, receiver, KEY_COMPARER)?;
    let value_comparer = get(vm, receiver, VALUE_COMPARER)?;
    let result = own_type(vm, ty, kind);
    if items.is_empty() && matches!(comparer, Value::Null) && matches!(value_comparer, Value::Null)
    {
        return empty(vm, &result, kind);
    }
    make(vm, result, kind, items, comparer, value_comparer)
}
fn to_builder(
    vm: &mut Runtime,
    receiver: &Value,
    ty: &TypeHandle,
    kind: Family,
) -> VmResult<Value> {
    if kind.tree() {
        return tree::to_builder(vm, receiver, ty, kind);
    }
    let data = snapshot(vm, receiver)?;
    let builder = generic(vm, &(kind.name().to_owned() + "+Builder"), &ty.generic_args);
    let result = make_with_data(
        vm,
        builder,
        kind,
        data.data,
        get(vm, receiver, KEY_COMPARER)?,
        get(vm, receiver, VALUE_COMPARER)?,
    )?;
    for token in [HASHES, VALUES] {
        let value = get(vm, receiver, token)?;
        if !matches!(value, Value::Null) {
            put(vm, &result, token, value)?;
        }
    }
    if kind != Family::Array {
        put(vm, &result, CACHED, vm.deref(receiver)?)?;
    } else {
        vm.transient_roots.push(result.clone());
        let ty = vm.value_type(&result)?;
        array_builder::ensure(vm, &result, &ty)?;
    }
    Ok(result)
}
fn to_immutable(
    vm: &mut Runtime,
    receiver: &Value,
    ty: &TypeHandle,
    kind: Family,
    movement: &str,
) -> VmResult<Value> {
    if kind.tree() {
        return tree::to_immutable(vm, receiver, ty, kind);
    }
    let snapshot = snapshot(vm, receiver)?;
    let own = own_type(vm, ty, kind);
    if kind == Family::Array {
        if movement == "MoveToImmutable"
            && number(vm, receiver, CAPACITY, 0)? as usize != snapshot.values.len()
        {
            return Err(managed(
                "System.InvalidOperationException",
                "MoveToImmutable requires Count equal to Capacity",
            )
            .into());
        }
        let copy = movement == "ToImmutable"
            || movement == "DrainToImmutable"
                && number(vm, receiver, CAPACITY, 0)? as usize != snapshot.values.len();
        let result = if copy {
            if snapshot.values.is_empty() {
                empty(vm, &own, kind)?
            } else {
                make(vm, own, kind, snapshot.values, Value::Null, Value::Null)?
            }
        } else {
            let backing = array_builder::ensure(vm, receiver, ty)?;
            make_with_data(vm, own, kind, backing, Value::Null, Value::Null)?
        };
        if movement != "ToImmutable" {
            vm.transient_roots.push(result.clone());
            array_builder::detach(vm, receiver, ty)?;
        }
        return Ok(result);
    }
    let cached = get(vm, receiver, CACHED)?;
    if !matches!(cached, Value::Null) {
        return Ok(cached);
    }
    let comparer = get(vm, receiver, KEY_COMPARER)?;
    let value_comparer = get(vm, receiver, VALUE_COMPARER)?;
    let result = if snapshot.values.is_empty()
        && matches!(comparer, Value::Null)
        && matches!(value_comparer, Value::Null)
    {
        empty(vm, &own, kind)?
    } else {
        make_with_data(vm, own, kind, snapshot.data, comparer, value_comparer)?
    };
    for token in [HASHES, VALUES] {
        let value = get(vm, receiver, token)?;
        if !matches!(value, Value::Null) {
            put(vm, &result, token, value)?;
        }
    }
    put(vm, receiver, CACHED, result.clone())?;
    Ok(result)
}
fn basic_signature(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
) -> VmResult<(Vec<TypeHandle>, TypeHandle)> {
    let (p, r) = resolved(vm, e)?;
    require(
        shape(
            vm,
            e,
            args,
            e.signature.has_this,
            &p,
            &r,
            e.method_args.len(),
        ),
        e,
    )?;
    Ok((p, r))
}
pub(super) fn call(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
) -> Option<VmResult<Option<Value>>> {
    let declared = vm.base_type_name(&e.owner).ok()?;
    let actual = if e.signature.has_this {
        args.first()
            .and_then(|value| vm.deref(value).ok())
            .and_then(|value| vm.value_type(&value).ok())
    } else {
        None
    };
    let actual_name = actual.as_ref().and_then(|ty| vm.base_type_name(ty).ok());
    if actual_name.as_deref() == Some(sorted_dictionary::PAIR_COMPARER) {
        return Some(sorted_dictionary::pair_comparer_call(
            vm,
            e,
            args,
            actual.as_ref()?,
        ));
    }
    if declared != interop::MARSHAL
        && declared != "System.Linq.ImmutableArrayExtensions"
        && !declared.starts_with("System.Collections.Immutable.")
        && !declared.starts_with("System.Collections.Frozen.")
        && !actual_name.as_deref().is_some_and(|name| {
            family(name).is_some() || views::recognizes(name) || tree_enum::recognizes(name)
        })
    {
        return None;
    }
    if matches!(declared.as_str(), "System.Object" | "System.ValueType")
        && (actual_name.as_deref() != Some(Family::Array.name())
            || !matches!(e.name.as_str(), "Equals" | "GetHashCode"))
    {
        return None;
    }
    let mark = vm.transient_roots.len();
    vm.transient_roots.extend_from_slice(args);
    let outcome = (|| {
        let (p, r) = basic_signature(vm, e, args)?;
        if declared == interop::MARSHAL {
            return interop::marshal(vm, e, args, &p, &r);
        }
        if declared == atomic::OWNER_NAME {
            return atomic::call(vm, e, args, &p, &r);
        }
        if declared == "System.Linq.ImmutableArrayExtensions" {
            return array_extensions::call(vm, e, args, &p, &r);
        }
        if !e.signature.has_this {
            return factory::call(vm, e, args, &p, &r);
        }
        let ty = actual.ok_or_else(|| {
            managed(
                "System.NullReferenceException",
                "immutable collection receiver",
            )
        })?;
        let name = vm.base_type_name(&ty)?;
        if !matches!(declared.as_str(), "System.Object" | "System.ValueType") && e.owner != ty {
            let assignable = vm.type_assignable(&ty, &e.owner)?;
            require(assignable, e)?;
        }
        if views::recognizes(&name) {
            return views::call(vm, e, args, &p, &r, &ty);
        }
        if tree_enum::recognizes(&name) {
            return tree_enum::view_call(vm, e, args, &p, &r, &ty);
        }
        let kind = family(&name).ok_or_else(|| unsupported(e))?;
        require(ty.generic_args.len() == kind.arity(), e)?;
        if name.contains("+Enumerator") {
            return enumeration::call(vm, e, args, &p, &r, &ty, kind);
        }
        let builder = name.ends_with("+Builder");
        let result = if let Some(result) = tree::call(vm, e, args, &p, &r, &ty, kind, builder) {
            result?
        } else if let Some(result) = common(vm, e, args, &p, &r, &ty, kind, builder) {
            result?
        } else if kind.sequence() {
            sequence::call(vm, e, args, &p, &r, &ty, kind, builder)?
        } else {
            keyed::call(vm, e, args, &p, &r, &ty, kind, builder)?
        };
        // ImmutableArray implements IImmutableList using explicit methods whose
        // return is a boxed collection. The IL caller does not insert a box.
        if let Some(Value::Struct(record)) = &result {
            if !vm.is_value_type(&r)? {
                let value_type = record.ty.clone();
                return vm
                    .box_for_type(result.unwrap(), &value_type)
                    .map(Some)
                    .map_err(Into::into);
            }
        }
        Ok(result)
    })();
    vm.transient_roots.truncate(mark);
    Some(outcome)
}
fn common(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    p: &[TypeHandle],
    r: &TypeHandle,
    ty: &TypeHandle,
    kind: Family,
    builder: bool,
) -> Option<VmResult<Option<Value>>> {
    let name = e.name.as_str();
    if !matches!(
        name,
        "get_Count"
            | "get_Length"
            | "get_IsEmpty"
            | "get_IsDefault"
            | "get_IsDefaultOrEmpty"
            | "get_IsReadOnly"
            | "get_IsFixedSize"
            | "get_IsSynchronized"
            | "get_SyncRoot"
            | "ToBuilder"
            | "ToImmutable"
            | "MoveToImmutable"
            | "DrainToImmutable"
            | "GetEnumerator"
            | "CopyTo"
            | "Clear"
            | "get_KeyComparer"
            | "get_Comparer"
            | "get_ValueComparer"
            | "get_Empty"
    ) {
        return None;
    }
    Some((|| {
        let this = &args[0];
        let void = TypeHandle::builtin(1);
        let b = TypeHandle::builtin(2);
        let int = TypeHandle::builtin(8);
        let object = TypeHandle::builtin(28);
        let own = own_type(vm, ty, kind);
        let declared = vm.base_type_name(&e.owner)?;
        match name {
            "get_IsDefault" | "get_IsDefaultOrEmpty" => {
                require(
                    kind == Family::Array && !builder && p.is_empty() && *r == b,
                    e,
                )?;
                let data = get(vm, this, DATA)?;
                Ok(boolean(
                    matches!(data, Value::Null)
                        || name == "get_IsDefaultOrEmpty"
                            && array_values(vm, data.as_object()?)?.is_empty(),
                ))
            }
            "get_Count" | "get_Length" | "get_IsEmpty" => {
                require(
                    p.is_empty()
                        && *r == if name == "get_IsEmpty" { b } else { int }
                        && match name {
                            "get_Length" => kind == Family::Array && !builder,
                            "get_Count" => {
                                !matches!(kind, Family::Queue | Family::Stack)
                                    && !(kind == Family::Array
                                        && !builder
                                        && declared == kind.name())
                            }
                            _ => !builder && !kind.frozen(),
                        },
                    e,
                )?;
                if kind == Family::Array
                    && declared != kind.name()
                    && matches!(get(vm, this, DATA)?, Value::Null)
                {
                    return Err(managed(
                        "System.InvalidOperationException",
                        "uninitialized immutable array",
                    )
                    .into());
                }
                let count = if kind.tree() {
                    tree::count(vm, this)?
                } else {
                    snapshot(vm, this)?.values.len() as i32
                };
                Ok(Some(if name == "get_IsEmpty" {
                    Value::I32(i32::from(count == 0))
                } else {
                    Value::I32(count)
                }))
            }
            "get_IsReadOnly" | "get_IsFixedSize" | "get_IsSynchronized" => {
                require(p.is_empty() && *r == b, e)?;
                Ok(boolean(if name == "get_IsSynchronized" {
                    !builder && !kind.frozen()
                } else {
                    !builder
                }))
            }
            "get_SyncRoot" => {
                require(p.is_empty() && *r == object, e)?;
                if kind == Family::Array {
                    Err(readonly())
                } else if builder {
                    let mut value = get(vm, this, SYNC_ROOT)?;
                    if matches!(value, Value::Null) {
                        value = Value::Object(vm.heap.allocate(ObjectData::Instance {
                            ty: object,
                            fields: crate::value::FieldMap::new(),
                        })?);
                        put(vm, this, SYNC_ROOT, value.clone())?;
                    }
                    Ok(Some(value))
                } else {
                    Ok(Some(vm.deref(this)?))
                }
            }
            "ToBuilder" => {
                let expected =
                    generic(vm, &(kind.name().to_owned() + "+Builder"), &ty.generic_args);
                require(
                    !builder
                        && !kind.frozen()
                        && !matches!(kind, Family::Queue | Family::Stack)
                        && p.is_empty()
                        && *r == expected,
                    e,
                )?;
                to_builder(vm, this, ty, kind).map(Some)
            }
            "ToImmutable" | "MoveToImmutable" | "DrainToImmutable" => {
                require(
                    builder
                        && p.is_empty()
                        && *r == own
                        && (name == "ToImmutable" || kind == Family::Array),
                    e,
                )?;
                to_immutable(vm, this, ty, kind, name).map(Some)
            }
            "GetEnumerator" => {
                require(p.is_empty(), e)?;
                enumeration::new(vm, e, this, ty, kind, builder, r).map(Some)
            }
            "get_KeyComparer" | "get_Comparer" | "get_ValueComparer" => {
                let value = name == "get_ValueComparer";
                let key = &ty.generic_args[usize::from(value)];
                let cmp = comparer_type(vm, key, !value && kind.sorted());
                require(!kind.sequence() && p.is_empty() && *r == cmp, e)?;
                let stored = get(vm, this, if value { VALUE_COMPARER } else { KEY_COMPARER })?;
                comparer_value(vm, key, !value && kind.sorted(), stored).map(Some)
            }
            "CopyTo" => {
                require(*r == void, e)?;
                copy_to(vm, e, args, p, ty, kind)
            }
            "Clear" => {
                require(p.is_empty(), e)?;
                if builder {
                    require(*r == void, e)?;
                    builder_commit(vm, this, ty, kind, vec![])?;
                    Ok(None)
                } else if *r == void {
                    Err(readonly())
                } else {
                    require(
                        *r == if declared.starts_with("System.Collections.Immutable.IImmutable") {
                            e.owner.clone()
                        } else {
                            own.clone()
                        },
                        e,
                    )?;
                    if kind == Family::Array {
                        return empty(vm, &own, kind).map(Some);
                    }
                    let state = snapshot(vm, this)?;
                    result_collection(vm, this, ty, kind, vec![], !state.values.is_empty())
                        .map(Some)
                }
            }
            _ => Err(unsupported(e)),
        }
    })())
}
fn copy_to(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    p: &[TypeHandle],
    ty: &TypeHandle,
    kind: Family,
) -> VmResult<Option<Value>> {
    let element = element(vm, ty, kind);
    let array = vector(vm, &element)?;
    let int = TypeHandle::builtin(8);
    let system_array = vm.builtin_type("System.Array");
    let span = generic(vm, "System.Span`1", std::slice::from_ref(&element));
    let snapshot = snapshot(vm, &args[0])?;
    if p == [span] {
        let (_, _, _, len) = vm.span_parts(&args[1])?;
        if (len as usize) < snapshot.values.len() {
            return Err(parameter(vm, "System.ArgumentException", "destination"));
        }
        vm.span_write_values(&args[1], 0, &snapshot.values)?;
        return Ok(None);
    }
    let (start, destination, index, count) = if p == [array.clone()] {
        (0, args[1].clone(), 0, snapshot.values.len())
    } else if p == [array.clone(), int.clone()] || p == [system_array, int.clone()] {
        (0, args[1].clone(), args[2].as_i32()?, snapshot.values.len())
    } else if p == [int.clone(), array, int.clone(), int] {
        let (start, count) = range(
            vm,
            args[1].as_i32()?,
            args[4].as_i32()?,
            snapshot.values.len(),
        )?;
        (start, args[2].clone(), args[3].as_i32()?, count)
    } else {
        return Err(unsupported(e));
    };
    null_item(vm, &destination, "array")?;
    let source = if kind.dictionary()
        && !kind.frozen()
        && vm.base_type_name(&e.owner)? == "System.Collections.ICollection"
    {
        let entry = vm.builtin_type("System.Collections.DictionaryEntry");
        let pair = element.clone();
        let mut entries = Vec::new();
        for value in &snapshot.values[start..start + count] {
            let (key, value) = vm.ordered_pair_parts(value, &pair)?;
            let key = vm.box_for_type(key, &ty.generic_args[0])?;
            vm.transient_roots.push(key.clone());
            let value = vm.box_for_type(value, &ty.generic_args[1])?;
            let value = vm.ordered_pair(&entry, key, value);
            vm.transient_roots.push(value.clone());
            entries.push(value);
        }
        vm.make_array(entry, entries)?
    } else if start == 0
        && count == snapshot.values.len()
        && matches!(get(vm, &args[0], ARRAY_STORAGE)?, Value::Null)
        && !kind.tree()
    {
        snapshot.data
    } else {
        vm.make_array(element, snapshot.values[start..start + count].to_vec())?
    };
    let _root = vm.heap.root(source)?;
    vm.array_copy_into(source, destination.as_object()?, index)?;
    Ok(None)
}

fn span_address(vm: &Runtime, span: &Value, index: i32) -> Result<ManagedByRef> {
    vm.span_element_address(span, index)
}
fn visit_source(
    vm: &mut Runtime,
    source: Value,
    item: &TypeHandle,
    mut visit: impl FnMut(&mut Runtime, Value) -> VmResult<bool>,
) -> VmResult<()> {
    null_item(vm, &source, "items")?;
    vm.transient_roots.push(source.clone());
    let cursor = vm.linq_enumerator(source, item)?;
    vm.transient_roots.push(cursor.clone());
    let outcome = (|| {
        while vm.linq_next(&cursor)? {
            charge(vm, 1)?;
            let value = vm.linq_current(&cursor, item)?;
            if !vm.value_fits(&value, item)? {
                return Err(invalid("immutable input element has wrong type").into());
            }
            vm.transient_roots.push(value.clone());
            if !visit(vm, value)? {
                break;
            }
        }
        Ok(())
    })();
    vm.complete_with_cleanup(outcome, std::slice::from_ref(&cursor), |vm| {
        vm.linq_dispose(cursor.clone())
    })
}
