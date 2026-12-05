//! ImmutableSortedDictionary's empty-map bulk path uses the .NET 8 temporary
//! SortedDictionary policy: a top-down red-black tree, then one linear build
//! of the frozen immutable AVL. User comparers observe the actual searches,
//! duplicate checks and rotations rather than binary search in a sorted Vec.
use super::*;
use tree::{child, is_empty, item, key, LEFT, RIGHT};

const COLOR: u32 = 0xfa23_0110;
const TEMP_NODE: &str = "UnityClr.ImmutableSortedDictionaryBulkNode`2";
pub(super) const PAIR_COMPARER: &str = "UnityClr.ImmutableSortedDictionaryPairComparer`2";
const KIND: Family = Family::SortedDictionary;

fn red(vm: &Runtime, node: &Value) -> Result<bool> {
    Ok(!is_empty(node) && number(vm, node, COLOR, 0)? != 0)
}
fn color(vm: &mut Runtime, node: &Value, red: bool) -> Result<()> {
    put(vm, node, COLOR, Value::I32(i32::from(red)))
}
fn node(vm: &mut Runtime, ty: &TypeHandle, entry: Value, is_red: bool) -> VmResult<Value> {
    charge(vm, 1)?;
    let ty = generic(vm, TEMP_NODE, &ty.generic_args);
    let fields = HashMap::from_iter([
        (field(&ty, tree::ITEM), entry),
        (field(&ty, LEFT), Value::Null),
        (field(&ty, RIGHT), Value::Null),
        (field(&ty, COLOR), Value::I32(i32::from(is_red))),
    ]);
    let result = Value::Object(vm.heap.allocate(ObjectData::Instance { ty, fields: fields.into() })?);
    vm.transient_roots.push(result.clone());
    Ok(result)
}
fn rotate(vm: &mut Runtime, root: &Value, left: bool) -> Result<Value> {
    let (outer, inner) = if left { (RIGHT, LEFT) } else { (LEFT, RIGHT) };
    let pivot = child(vm, root, outer)?;
    let middle = child(vm, &pivot, inner)?;
    put(vm, root, outer, middle)?;
    put(vm, &pivot, inner, root.clone())?;
    Ok(pivot)
}

struct TemporaryMap {
    root: Value,
    count: i32,
}
impl TemporaryMap {
    fn new() -> Self {
        Self {
            root: Value::Null,
            count: 0,
        }
    }
    fn find(
        &self,
        vm: &mut Runtime,
        wanted: &Value,
        ty: &TypeHandle,
        cmp: &Value,
    ) -> VmResult<Value> {
        let mut current = self.root.clone();
        while !is_empty(&current) {
            charge(vm, 1)?;
            let stored = key(vm, &current, KIND)?;
            let order = vm.linq_compare(&ty.generic_args[0], wanted, &stored, cmp)?;
            if order == 0 {
                return Ok(current);
            }
            current = child(vm, &current, if order < 0 { LEFT } else { RIGHT })?;
        }
        Ok(Value::Null)
    }
    fn insertion_balance(
        &mut self,
        vm: &mut Runtime,
        current: &Value,
        parent: &mut Value,
        grand: &Value,
        great: &Value,
    ) -> VmResult<()> {
        let parent_right = child(vm, grand, RIGHT)? == *parent;
        let current_right = child(vm, parent, RIGHT)? == *current;
        let pivot = if parent_right == current_right {
            rotate(vm, grand, current_right)?
        } else {
            let side = if parent_right { RIGHT } else { LEFT };
            let branch = rotate(vm, parent, current_right)?;
            put(vm, grand, side, branch)?;
            let pivot = rotate(vm, grand, parent_right)?;
            *parent = great.clone();
            pivot
        };
        color(vm, grand, true)?;
        color(vm, &pivot, false)?;
        if is_empty(great) {
            self.root = pivot;
        } else {
            let side = if child(vm, great, LEFT)? == *grand {
                LEFT
            } else {
                RIGHT
            };
            put(vm, great, side, pivot)?;
        }
        Ok(())
    }
    // SortedSet.AddIfNotPresent splits four-nodes after each comparison,
    // including on the search path of a later duplicate or exception.
    fn add(
        &mut self,
        vm: &mut Runtime,
        entry: Value,
        ty: &TypeHandle,
        cmp: &Value,
    ) -> VmResult<bool> {
        if is_empty(&self.root) {
            self.root = node(vm, ty, entry, false)?;
            self.count = 1;
            return Ok(true);
        }
        let pair = element(vm, ty, KIND);
        let wanted = vm.ordered_pair_parts(&entry, &pair)?.0;
        let mut current = self.root.clone();
        let mut parent = Value::Null;
        let mut grand = Value::Null;
        let mut great = Value::Null;
        let mut order = 0;
        while !is_empty(&current) {
            charge(vm, 1)?;
            let stored = key(vm, &current, KIND)?;
            order = vm.linq_compare(&ty.generic_args[0], &wanted, &stored, cmp)?;
            if order == 0 {
                color(vm, &self.root, false)?;
                return Ok(false);
            }
            let left = child(vm, &current, LEFT)?;
            let right = child(vm, &current, RIGHT)?;
            if red(vm, &left)? && red(vm, &right)? {
                color(vm, &current, true)?;
                color(vm, &left, false)?;
                color(vm, &right, false)?;
                if red(vm, &parent)? {
                    self.insertion_balance(vm, &current, &mut parent, &grand, &great)?;
                }
            }
            great = grand;
            grand = parent;
            parent = current.clone();
            current = child(vm, &current, if order < 0 { LEFT } else { RIGHT })?;
        }
        let next_count = self
            .count
            .checked_add(1)
            .ok_or_else(|| Error::ResourceLimit("sorted dictionary temporary count".into()))?;
        let new = node(vm, ty, entry, true)?;
        put(
            vm,
            &parent,
            if order > 0 { RIGHT } else { LEFT },
            new.clone(),
        )?;
        if red(vm, &parent)? {
            self.insertion_balance(vm, &new, &mut parent, &grand, &great)?;
        }
        color(vm, &self.root, false)?;
        self.count = next_count;
        Ok(true)
    }
    fn accept(
        &mut self,
        vm: &mut Runtime,
        ty: &TypeHandle,
        entry: Value,
        cmp: &Value,
        vcmp: &Value,
        overwrite: bool,
        dictionary_constructor: bool,
    ) -> VmResult<()> {
        let pair = element(vm, ty, KIND);
        let (wanted, value) = vm.ordered_pair_parts(&entry, &pair)?;
        if dictionary_constructor {
            // IDictionary constructors directly call TreeSet.Add(pair). They
            // neither validate null keys nor consult the value comparer.
            if !self.add(vm, entry.clone(), ty, cmp)? {
                return Err(error_format::duplicate_pair(vm, entry, &pair));
            }
            return Ok(());
        }
        null_item(vm, &wanted, "key")?;
        let found = self.find(vm, &wanted, ty, cmp)?;
        if is_empty(&found) {
            if !self.add(vm, entry.clone(), ty, cmp)? {
                // A mutable/stateful comparer may give a different answer on
                // the second search performed by SortedDictionary.Add.
                return Err(error_format::duplicate_pair(vm, entry, &pair));
            }
        } else if overwrite {
            // SortedDictionary's indexer keeps the first canonical key and
            // unconditionally replaces the value, without value equality.
            let stored = key(vm, &found, KIND)?;
            let entry = vm.ordered_pair(&pair, stored, value);
            put(vm, &found, tree::ITEM, entry)?;
        } else {
            let before = vm.ordered_pair_parts(&item(vm, &found)?, &pair)?.1;
            if !vm.linq_equal(&ty.generic_args[1], &before, &value, vcmp)? {
                return Err(error_format::duplicate_key(vm, wanted, &ty.generic_args[0]));
            }
        }
        Ok(())
    }
    fn ordered_values(&self, vm: &mut Runtime) -> VmResult<Vec<Value>> {
        let mut stack = Vec::new();
        let mut values = Vec::new();
        values
            .try_reserve_exact(self.count as usize)
            .map_err(|_| Error::ResourceLimit("sorted dictionary bulk materialization".into()))?;
        let mut next = self.root.clone();
        while !is_empty(&next) || !stack.is_empty() {
            while !is_empty(&next) {
                charge(vm, 1)?;
                stack.push(next.clone());
                next = child(vm, &next, LEFT)?;
            }
            let current = stack.pop().ok_or_else(|| invalid("temporary tree stack"))?;
            values.push(item(vm, &current)?);
            next = child(vm, &current, RIGHT)?;
        }
        if values.len() != self.count as usize {
            return Err(invalid("temporary tree count differs").into());
        }
        Ok(values)
    }
}
fn empty_with_comparers(
    vm: &mut Runtime,
    ty: &TypeHandle,
    cmp: Value,
    vcmp: Value,
) -> VmResult<Value> {
    if matches!(cmp, Value::Null) && matches!(vcmp, Value::Null) {
        empty(vm, ty, KIND)
    } else {
        tree::wrap(vm, ty.clone(), KIND, Value::Null, 0, cmp, vcmp)
    }
}
fn finish(vm: &mut Runtime, this: &Value, ty: &TypeHandle, values: Vec<Value>) -> VmResult<Value> {
    if values.is_empty() {
        return Ok(this.clone());
    }
    vm.transient_roots.extend_from_slice(&values);
    let root = tree::from_ordered(vm, ty, KIND, &values)?;
    tree::publish(vm, this, ty, KIND, false, root, values.len() as i32)?
        .ok_or_else(|| invalid("sorted dictionary bulk publication returned void").into())
}

fn object_equals(vm: &mut Runtime, this: Value, other: Value) -> VmResult<bool> {
    vm.linq_interface(
        this,
        "System.Object",
        vec![],
        "Equals",
        vec![TypeSig::Object],
        TypeSig::Bool,
        &[other],
    )?
    .ok_or_else(|| invalid("sorted source comparer Equals returned void").into())
    .and_then(|value| Ok(value.as_i32()? != 0))
}

pub(super) fn pair_comparer_call(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    ty: &TypeHandle,
) -> VmResult<Option<Value>> {
    let (p, r) = basic_signature(vm, e, args)?;
    let pair = generic(vm, PAIR, &ty.generic_args);
    require(
        e.name == "Compare"
            && e.signature.has_this
            && p == [pair.clone(), pair.clone()]
            && r == TypeHandle::builtin(8),
        e,
    )?;
    let mark = vm.transient_roots.len();
    vm.transient_roots.extend_from_slice(args);
    let outcome = (|| {
        let left = vm.ordered_pair_parts(&args[1], &pair)?.0;
        let right = vm.ordered_pair_parts(&args[2], &pair)?.0;
        let cmp = get(vm, &args[0], KEY_COMPARER)?;
        Ok(Some(Value::I32(vm.linq_compare(
            &ty.generic_args[0],
            &left,
            &right,
            &cmp,
        )?)))
    })();
    vm.transient_roots.truncate(mark);
    outcome
}

// If source.Equals(target) permits TreeSet construction but the reverse
// comparer equality rejects cloning, SortedSet's constructor sorts a copied
// pair array and collapses equivalent neighbors. This is distinct from Add.
fn sort_pairs(
    vm: &mut Runtime,
    ty: &TypeHandle,
    values: Vec<Value>,
    cmp: &Value,
) -> VmResult<Vec<Value>> {
    if values.len() <= 1 {
        return Ok(values);
    }
    let pair = element(vm, ty, KIND);
    let length = values.len();
    let array = vm.make_array(pair.clone(), values)?;
    let _array_root = vm.heap.root(array)?;
    let comparer_ty = generic(vm, PAIR_COMPARER, &ty.generic_args);
    let fields = HashMap::from_iter([(field(&comparer_ty, KEY_COMPARER), cmp.clone())]);
    let comparer = Value::Object(vm.heap.allocate(ObjectData::Instance {
        ty: comparer_ty,
        fields: fields.into(),
    })?);
    vm.transient_roots.push(comparer.clone());
    vm.array_sort_in_place(array, pair.clone(), 0, length, comparer, false)?;
    let mut values = array_values(vm, array)?;
    let mut unique = 1;
    for index in 1..length {
        charge(vm, 1)?;
        let current = vm.ordered_pair_parts(&values[index], &pair)?.0;
        let previous = vm.ordered_pair_parts(&values[index - 1], &pair)?.0;
        if vm.linq_compare(&ty.generic_args[0], &current, &previous, cmp)? != 0 {
            values[unique] = values[index].clone();
            unique += 1;
        }
    }
    values.truncate(unique);
    Ok(values)
}

pub(super) fn fill_from_empty(
    vm: &mut Runtime,
    this: &Value,
    ty: &TypeHandle,
    source: Value,
    overwrite: bool,
) -> VmResult<Value> {
    null_item(vm, &source, "items")?;
    let cmp = get(vm, this, KEY_COMPARER)?;
    let vcmp = get(vm, this, VALUE_COMPARER)?;
    let source_ty = vm.value_type(&source)?;
    let source_name = vm.base_type_name(&source_ty)?;
    if family(&source_name) == Some(KIND) && source_ty.generic_args == ty.generic_args {
        // Publication precedes comparer rebuilding even on a later failure.
        let other = if source_name.ends_with("+Builder") {
            tree::to_immutable(vm, &source, &source_ty, KIND)?
        } else {
            source.clone()
        };
        vm.transient_roots.push(other.clone());
        return with_comparers(vm, &other, ty, cmp, vcmp);
    }
    let dictionary = generic(
        vm,
        "System.Collections.Generic.IDictionary`2",
        &ty.generic_args,
    );
    let dictionary_constructor = vm.assignable(&source, &dictionary)?;
    let pair = element(vm, ty, KIND);
    if dictionary_constructor {
        if let Some(source_cmp) = vm.immutable_sorted_dictionary_source_comparer(&source)? {
            let target_cmp = comparer_value(vm, &ty.generic_args[0], true, cmp.clone())?;
            vm.transient_roots
                .extend([source_cmp.clone(), target_cmp.clone()]);
            if object_equals(vm, source_cmp.clone(), target_cmp.clone())? {
                let clone = source_cmp == target_cmp || object_equals(vm, target_cmp, source_cmp)?;
                let mut values = Vec::new();
                visit_source(vm, source, &pair, |_, entry| {
                    values.push(entry);
                    Ok(true)
                })?;
                if !clone {
                    values = sort_pairs(vm, ty, values, &cmp)?;
                }
                return finish(vm, this, ty, values);
            }
        }
    }
    let mut temporary = TemporaryMap::new();
    visit_source(vm, source, &pair, |vm, entry| {
        temporary.accept(
            vm,
            ty,
            entry,
            &cmp,
            &vcmp,
            overwrite,
            dictionary_constructor,
        )?;
        Ok(true)
    })?;
    let values = temporary.ordered_values(vm)?;
    finish(vm, this, ty, values)
}

pub(super) fn from_values(
    vm: &mut Runtime,
    ty: TypeHandle,
    values: Vec<Value>,
    cmp: Value,
    vcmp: Value,
    overwrite: bool,
) -> VmResult<Value> {
    let this = empty_with_comparers(vm, &ty, cmp.clone(), vcmp.clone())?;
    vm.transient_roots.push(this.clone());
    let mut temporary = TemporaryMap::new();
    for entry in values {
        charge(vm, 1)?;
        temporary.accept(vm, &ty, entry, &cmp, &vcmp, overwrite, false)?;
    }
    let values = temporary.ordered_values(vm)?;
    finish(vm, &this, &ty, values)
}

pub(super) fn from_source(
    vm: &mut Runtime,
    ty: TypeHandle,
    source: Value,
    input_type: TypeHandle,
    cmp: Value,
    vcmp: Value,
    selectors: Vec<(TypeHandle, Value)>,
) -> VmResult<Value> {
    let this = empty_with_comparers(vm, &ty, cmp.clone(), vcmp.clone())?;
    vm.transient_roots.push(this.clone());
    if selectors.is_empty() {
        return fill_from_empty(vm, &this, &ty, source, false);
    }
    // LINQ Select exposes an IEnumerable, even if its underlying source is an
    // IDictionary. Selectors run lazily in key-then-element order per item.
    let pair = element(vm, &ty, KIND);
    let mut temporary = TemporaryMap::new();
    visit_source(vm, source, &input_type, |vm, value| {
        let key = vm.linq_delegate(selectors[0].1.clone(), std::slice::from_ref(&value))?;
        vm.transient_roots.push(key.clone());
        let value = if selectors.len() == 2 {
            vm.linq_delegate(selectors[1].1.clone(), &[value])?
        } else {
            value
        };
        let entry = vm.ordered_pair(&pair, key, value);
        vm.transient_roots.push(entry.clone());
        temporary.accept(vm, &ty, entry, &cmp, &vcmp, false, false)?;
        Ok(true)
    })?;
    let values = temporary.ordered_values(vm)?;
    finish(vm, &this, &ty, values)
}

pub(super) fn with_comparers(
    vm: &mut Runtime,
    this: &Value,
    ty: &TypeHandle,
    cmp: Value,
    vcmp: Value,
) -> VmResult<Value> {
    let old_cmp = get(vm, this, KEY_COMPARER)?;
    let old_vcmp = get(vm, this, VALUE_COMPARER)?;
    if old_cmp == cmp && old_vcmp == vcmp {
        return Ok(this.clone());
    }
    let mut root = tree::root(vm, this)?;
    let mut count = tree::count(vm, this)?;
    if old_cmp != cmp {
        // WithComparers deliberately bypasses FillFromEmpty to avoid the
        // immutable-map shortcut recursing back into WithComparers.
        root = Value::Null;
        count = 0;
        let pair = element(vm, ty, KIND);
        visit_source(vm, this.clone(), &pair, |vm, entry| {
            let (next, delta, _) =
                tree_keyed::add(vm, root.clone(), entry, ty, KIND, &cmp, &vcmp, false)?;
            root = next;
            count += delta;
            Ok(true)
        })?;
    }
    tree::freeze(vm, &root)?;
    // A new empty wrapper is intentional, including a return to default
    // comparers; WithComparers does not canonicalize it to Empty.
    tree::wrap(vm, ty.clone(), KIND, root, count, cmp, vcmp)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inspect_rb(
        vm: &Runtime,
        root: &Value,
        ids: &mut HashSet<ObjectRef>,
    ) -> (i32, i32, i32, i32) {
        if is_empty(root) {
            return (1, 0, i32::MAX, i32::MIN);
        }
        assert!(
            ids.insert(root.as_object().unwrap()),
            "shared mutable child or cycle"
        );
        let left = child(vm, root, LEFT).unwrap();
        let right = child(vm, root, RIGHT).unwrap();
        let (lb, ln, lmin, lmax) = inspect_rb(vm, &left, ids);
        let (rb, rn, rmin, rmax) = inspect_rb(vm, &right, ids);
        assert_eq!(lb, rb, "unequal red-black path lengths");
        if red(vm, root).unwrap() {
            assert!(
                !red(vm, &left).unwrap() && !red(vm, &right).unwrap(),
                "adjacent red nodes"
            );
        }
        let k = key(vm, root, KIND).unwrap().as_i32().unwrap();
        assert!(ln == 0 || lmax < k);
        assert!(rn == 0 || k < rmin);
        (
            lb + i32::from(!red(vm, root).unwrap()),
            ln + rn + 1,
            lmin.min(k),
            rmax.max(k),
        )
    }

    fn inspect_avl(vm: &Runtime, root: &Value, ids: &mut HashSet<ObjectRef>) -> (i32, i32) {
        if is_empty(root) {
            return (0, 0);
        }
        assert!(
            ids.insert(root.as_object().unwrap()),
            "shared child or cycle"
        );
        let (lh, ln) = inspect_avl(vm, &child(vm, root, LEFT).unwrap(), ids);
        let (rh, rn) = inspect_avl(vm, &child(vm, root, RIGHT).unwrap(), ids);
        assert!((lh - rh).abs() <= 1);
        assert_eq!(tree::size(vm, root).unwrap(), ln + rn + 1);
        (lh.max(rh) + 1, ln + rn + 1)
    }

    #[test]
    fn descending_bulk_has_red_black_invariants_and_linear_frozen_avl_conversion() {
        let mut vm = Runtime::new();
        let ty = generic(
            &mut vm,
            KIND.name(),
            &[TypeHandle::builtin(8), TypeHandle::builtin(8)],
        );
        let pair = element(&mut vm, &ty, KIND);
        let mut temporary = TemporaryMap::new();
        for n in (0..8192).rev() {
            let entry = vm.ordered_pair(&pair, Value::I32(n), Value::I32(n * 2));
            temporary
                .accept(
                    &mut vm,
                    &ty,
                    entry,
                    &Value::Null,
                    &Value::Null,
                    false,
                    false,
                )
                .unwrap();
        }
        assert!(!red(&vm, &temporary.root).unwrap());
        let mut ids = HashSet::default();
        let (_, count, min, max) = inspect_rb(&vm, &temporary.root, &mut ids);
        assert_eq!((count, min, max, ids.len()), (8192, 0, 8191, 8192));
        // Each search visit charges both this tree and linq_compare; a
        // red-black tree has at most twice the binary logarithm in height.
        assert!(vm.steps < 8192 * 128, "bulk budget was {}", vm.steps);
        let values = temporary.ordered_values(&mut vm).unwrap();
        let before = vm.steps;
        let initial = empty(&mut vm, &ty, KIND).unwrap();
        let result = finish(&mut vm, &initial, &ty, values).unwrap();
        assert!(vm.steps - before < 20_000, "conversion must be linear");
        let _keep = vm.heap.root(result.as_object().unwrap()).unwrap();
        let root = tree::root(&vm, &result).unwrap();
        ids.clear();
        assert_eq!(inspect_avl(&vm, &root, &mut ids), (14, 8192));
        let before = vm.steps;
        tree::freeze(&mut vm, &root).unwrap();
        assert_eq!(vm.steps, before, "nodes must already be frozen");
        vm.transient_roots.clear();
        vm.collect_garbage().unwrap();
        let published = snapshot(&vm, &result).unwrap().values;
        assert_eq!(published.len(), 8192);
        for (index, entry) in published.iter().enumerate() {
            let (k, v) = vm.ordered_pair_parts(entry, &pair).unwrap();
            assert_eq!(
                (k.as_i32().unwrap(), v.as_i32().unwrap()),
                (index as i32, index as i32 * 2)
            );
        }
    }

    #[test]
    fn bulk_budget_failure_keeps_existing_immutable_and_later_operations_usable() {
        for budget in [1, 4, 16, 64, 256, 1024] {
            let mut vm = Runtime::new();
            let ty = generic(
                &mut vm,
                KIND.name(),
                &[TypeHandle::builtin(8), TypeHandle::builtin(8)],
            );
            let pair = element(&mut vm, &ty, KIND);
            let values = (0..3)
                .map(|n| vm.ordered_pair(&pair, Value::I32(n), Value::I32(n)))
                .collect();
            let saved =
                from_values(&mut vm, ty.clone(), values, Value::Null, Value::Null, false).unwrap();
            let _saved = vm.heap.root(saved.as_object().unwrap()).unwrap();
            let before = tree::root(&vm, &saved).unwrap();
            let large = (0..1000)
                .rev()
                .map(|n| vm.ordered_pair(&pair, Value::I32(n), Value::I32(n)))
                .collect();
            vm.config.max_steps = Some(vm.steps + budget);
            let error = from_values(&mut vm, ty.clone(), large, Value::Null, Value::Null, false)
                .unwrap_err();
            assert!(
                matches!(error, Trap::Error(Error::ResourceLimit(_))),
                "{error:?}"
            );
            vm.config.max_steps = None;
            assert_eq!(tree::root(&vm, &saved).unwrap(), before);
            vm.transient_roots.clear();
            vm.collect_garbage().unwrap();
            let extra = vm.ordered_pair(&pair, Value::I32(3), Value::I32(3));
            let (next, delta, _) = tree_keyed::add(
                &mut vm,
                before.clone(),
                extra,
                &ty,
                KIND,
                &Value::Null,
                &Value::Null,
                false,
            )
            .unwrap();
            assert_eq!(
                (
                    tree::size(&vm, &before).unwrap(),
                    tree::size(&vm, &next).unwrap(),
                    delta
                ),
                (3, 4, 1)
            );
        }
    }
}
