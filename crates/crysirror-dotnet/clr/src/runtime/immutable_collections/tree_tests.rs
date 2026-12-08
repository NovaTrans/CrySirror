use super::*;

fn method(
    owner: TypeHandle,
    name: &str,
    params: Vec<TypeSig>,
    returned: TypeSig,
) -> ExternalMethod {
    ExternalMethod {
        owner,
        name: name.into(),
        assembly: usize::MAX,
        method_args: vec![],
        method_token: None,
        signature: MethodSig {
            has_this: true,
            explicit_this: false,
            calling_convention: 0,
            generic_arity: 0,
            sentinel: None,
            params,
            return_type: returned,
        },
    }
}
fn nodes(vm: &Runtime, root: &Value, visited: &mut HashSet<ObjectRef>) -> (i32, i32) {
    if tree::is_empty(root) {
        return (0, 0);
    }
    assert!(
        visited.insert(root.as_object().unwrap()),
        "cycle or repeated child in one AVL"
    );
    let left = tree::child(vm, root, tree::LEFT).unwrap();
    let right = tree::child(vm, root, tree::RIGHT).unwrap();
    let (lh, lc) = nodes(vm, &left, visited);
    let (rh, rc) = nodes(vm, &right, visited);
    assert!((lh - rh).abs() <= 1, "unbalanced AVL: {lh} versus {rh}");
    assert_eq!(tree::size(vm, root).unwrap(), lc + rc + 1);
    (1 + lh.max(rh), lc + rc + 1)
}
fn setup(kind: Family) -> (Runtime, TypeHandle, Value) {
    let mut vm = Runtime::new();
    let mut args = vec![TypeHandle::builtin(8)];
    if kind.dictionary() {
        args.push(TypeHandle::builtin(8));
    }
    let ty = generic(&mut vm, &(kind.name().to_owned() + "+Builder"), &args);
    let value = make(&mut vm, ty.clone(), kind, vec![], Value::Null, Value::Null).unwrap();
    vm.transient_roots.clear();
    (vm, ty, value)
}
fn add(vm: &mut Runtime, ty: &TypeHandle, this: &Value, kind: Family, value: i32) {
    let mut p = vec![TypeSig::I4];
    let mut args = vec![this.clone(), Value::I32(value)];
    if kind.dictionary() {
        p.push(TypeSig::I4);
        args.push(Value::I32(value));
    }
    let e = method(
        ty.clone(),
        "Add",
        p,
        if kind.set() {
            TypeSig::Bool
        } else {
            TypeSig::Void
        },
    );
    call(vm, &e, &args).unwrap().unwrap();
}
#[test]
fn immutable_avl_core_work_and_path_copies_are_logarithmic() {
    for kind in [
        Family::List,
        Family::SortedSet,
        Family::SortedDictionary,
        Family::HashSet,
        Family::Dictionary,
    ] {
        let (mut vm, ty, builder) = setup(kind);
        let _keep = vm.heap.root(builder.as_object().unwrap()).unwrap();
        for value in 0..2048 {
            add(&mut vm, &ty, &builder, kind, value);
        }
        let root = tree::root(&vm, &builder).unwrap();
        let mut before = HashSet::default();
        let (height, count) = nodes(&vm, &root, &mut before);
        assert_eq!(count, 2048);
        assert!(height <= 12);
        let frozen = to_immutable(&mut vm, &builder, &ty, kind, "ToImmutable").unwrap();
        let _frozen = vm.heap.root(frozen.as_object().unwrap()).unwrap();
        vm.transient_roots.clear();
        let steps = vm.steps;
        add(&mut vm, &ty, &builder, kind, 2048);
        assert!(
            vm.steps - steps < 200,
            "{kind:?}: append work {}",
            vm.steps - steps
        );
        let next = tree::root(&vm, &builder).unwrap();
        let mut after = HashSet::default();
        nodes(&vm, &next, &mut after);
        assert!(
            after.difference(&before).count() <= 16,
            "{kind:?}: cloned unrelated subtree"
        );
        assert!(before.intersection(&after).count() >= 2030);
        assert_eq!(tree::count(&vm, &frozen).unwrap(), 2048);
        let steps = vm.steps;
        let published = to_immutable(&mut vm, &builder, &ty, kind, "ToImmutable").unwrap();
        assert!(
            vm.steps - steps <= 16,
            "{kind:?}: freeze revisited frozen subtrees"
        );
        let again = to_immutable(&mut vm, &builder, &ty, kind, "ToImmutable").unwrap();
        assert_eq!(published, again);
        vm.transient_roots.clear();
        vm.collect_garbage().unwrap();
        assert_eq!(snapshot(&vm, &builder).unwrap().values.len(), 2049);
    }
}
#[test]
fn immutable_avl_removals_rebalance_and_retain_every_snapshot() {
    for kind in [
        Family::List,
        Family::SortedSet,
        Family::SortedDictionary,
        Family::HashSet,
        Family::Dictionary,
    ] {
        let (mut vm, ty, builder) = setup(kind);
        let _keep = vm.heap.root(builder.as_object().unwrap()).unwrap();
        for value in 0..127 {
            add(&mut vm, &ty, &builder, kind, (value * 73) % 127);
        }
        let saved = to_immutable(&mut vm, &builder, &ty, kind, "ToImmutable").unwrap();
        let _saved = vm.heap.root(saved.as_object().unwrap()).unwrap();
        let saved_items = snapshot(&vm, &saved).unwrap().values;
        let e = method(
            ty.clone(),
            if kind == Family::List {
                "RemoveAt"
            } else {
                "Remove"
            },
            vec![TypeSig::I4],
            if kind == Family::List {
                TypeSig::Void
            } else {
                TypeSig::Bool
            },
        );
        for index in 0..100 {
            let key = if kind == Family::List {
                (127 - index) / 3
            } else {
                (index * 71) % 127
            };
            call(&mut vm, &e, &[builder.clone(), Value::I32(key)])
                .unwrap()
                .unwrap();
            let root = tree::root(&vm, &builder).unwrap();
            nodes(&vm, &root, &mut HashSet::default());
        }
        vm.transient_roots.clear();
        vm.collect_garbage().unwrap();
        assert_eq!(snapshot(&vm, &saved).unwrap().values, saved_items);
        assert_eq!(tree::count(&vm, &builder).unwrap(), 27);
    }
}
#[test]
fn immutable_avl_byref_roots_the_containing_node_graph_and_releases_it() {
    let mut vm = Runtime::new();
    let item = TypeHandle::builtin(14);
    let ty = generic(
        &mut vm,
        &(Family::List.name().to_owned() + "+Builder"),
        &[item],
    );
    let builder = make(
        &mut vm,
        ty.clone(),
        Family::List,
        vec![],
        Value::Null,
        Value::Null,
    )
    .unwrap();
    let keep = vm.heap.root(builder.as_object().unwrap()).unwrap();
    let add = method(ty.clone(), "Add", vec![TypeSig::String], TypeSig::Void);
    let mut objects = Vec::new();
    for name in ["a", "b", "c"] {
        let o = vm.string(name).unwrap();
        objects.push(o);
        call(&mut vm, &add, &[builder.clone(), Value::Object(o)])
            .unwrap()
            .unwrap();
    }
    let root = tree::root(&vm, &builder).unwrap();
    let reference = tree::address(&mut vm, &root, false).unwrap();
    vm.transient_roots.clear();
    vm.transient_roots.push(reference.clone());
    drop(keep);
    vm.collect_garbage().unwrap();
    for o in &objects {
        assert!(vm.heap.get(*o).is_ok(), "field byref lost sibling subtree");
    }
    assert!(
        vm.heap.get(builder.as_object().unwrap()).is_err(),
        "byref retained unrelated wrapper"
    );
    vm.transient_roots.clear();
    vm.collect_garbage().unwrap();
    for o in objects {
        assert!(
            vm.heap.get(o).is_err(),
            "node graph leaked after last byref"
        );
    }
}
#[test]
fn immutable_avl_budget_failure_preserves_frozen_roots_and_cleans_temporary_owners() {
    for budget in 0..24 {
        let (mut vm, ty, builder) = setup(Family::List);
        let _keep = vm.heap.root(builder.as_object().unwrap()).unwrap();
        for value in 0..128 {
            add(&mut vm, &ty, &builder, Family::List, value);
        }
        let saved = to_immutable(&mut vm, &builder, &ty, Family::List, "ToImmutable").unwrap();
        let _saved = vm.heap.root(saved.as_object().unwrap()).unwrap();
        vm.transient_roots.clear();
        let roots = vm.heap.stats().root_registrations;
        let mark = vm.transient_roots.len();
        vm.config.max_steps = Some(vm.steps + budget);
        let e = method(ty, "Insert", vec![TypeSig::I4, TypeSig::I4], TypeSig::Void);
        let _ = call(
            &mut vm,
            &e,
            &[builder.clone(), Value::I32(12), Value::I32(-1)],
        );
        assert_eq!(vm.transient_roots.len(), mark);
        assert_eq!(vm.heap.stats().root_registrations, roots);
        vm.config.max_steps = None;
        vm.collect_garbage().unwrap();
        assert_eq!(
            snapshot(&vm, &saved).unwrap().values,
            (0..128).map(Value::I32).collect::<Vec<_>>()
        );
        let root = tree::root(&vm, &saved).unwrap();
        nodes(&vm, &root, &mut HashSet::default());
    }
}

#[test]
fn immutable_avl_rejected_relation_signature_does_not_freeze_builder() {
    let (mut vm, ty, builder) = setup(Family::SortedSet);
    let _keep = vm.heap.root(builder.as_object().unwrap()).unwrap();
    for value in 0..3 {
        add(&mut vm, &ty, &builder, Family::SortedSet, value);
    }
    let enumerable = generic(
        &mut vm,
        "System.Collections.Generic.IEnumerable`1",
        &ty.generic_args,
    );
    let source = Value::Object(
        vm.make_array(TypeHandle::builtin(8), vec![Value::I32(1)])
            .unwrap(),
    );
    let e = method(ty.clone(), "Overlaps", vec![TypeSig::Object], TypeSig::I4);
    assert!(matches!(
        tree_keyed::call(
            &mut vm,
            &e,
            &[builder.clone(), source],
            &[enumerable],
            &TypeHandle::builtin(8),
            &ty,
            Family::SortedSet,
            true
        ),
        Some(Err(Trap::Error(Error::Unsupported(_))))
    ));
    assert_eq!(get(&vm, &builder, CACHED).unwrap(), Value::Null);
}

#[test]
fn immutable_avl_negative_hash_publication_rejects_before_freeze_or_cache() {
    for kind in [Family::Dictionary, Family::HashSet] {
        let (mut vm, ty, builder) = setup(kind);
        let _keep = vm.heap.root(builder.as_object().unwrap()).unwrap();
        for value in 0..3 {
            add(&mut vm, &ty, &builder, kind, value);
        }
        // The independent managed publication corpus reaches this mismatch
        // through a failed bulk update followed by successful removals.
        put(&mut vm, &builder, TREE_COUNT, Value::I32(-1)).unwrap();
        let root = tree::root(&vm, &builder).unwrap();
        let version = expected_version(&vm, &builder).unwrap();
        let error = tree::to_immutable(&mut vm, &builder, &ty, kind).unwrap_err();
        let Trap::Exception(error) = error else {
            panic!("expected a managed count exception");
        };
        let exception = Value::Object(error);
        let error_type = vm.value_type(&exception).unwrap();
        assert_eq!(
            vm.base_type_name(&error_type).unwrap(),
            "System.ArgumentOutOfRangeException"
        );
        let parameter = get(&vm, &exception, 0xff00_0024).unwrap();
        assert_eq!(
            String::from_utf16_lossy(&vm.string_value(&parameter).unwrap()),
            "count"
        );
        assert_eq!(get(&vm, &builder, CACHED).unwrap(), Value::Null);
        assert_eq!(expected_version(&vm, &builder).unwrap(), version);
        assert_eq!(tree::root(&vm, &builder).unwrap(), root);
        // An unfrozen node remains editable in place; a premature freeze
        // would force mutate to return a newly allocated owner instead.
        assert_eq!(
            tree::mutate(&mut vm, &root, None, None, None).unwrap(),
            root
        );
    }
}
