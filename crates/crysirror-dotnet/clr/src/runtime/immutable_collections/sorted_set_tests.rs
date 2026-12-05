use super::*;

fn inspect(vm: &Runtime, root: &Value, nodes: &mut HashSet<ObjectRef>) -> (i32, i32) {
    if tree::is_empty(root) {
        return (0, 0);
    }
    assert!(
        nodes.insert(root.as_object().unwrap()),
        "reused child or cycle"
    );
    let (left_h, left_n) = inspect(vm, &tree::child(vm, root, tree::LEFT).unwrap(), nodes);
    let (right_h, right_n) = inspect(vm, &tree::child(vm, root, tree::RIGHT).unwrap(), nodes);
    assert!((left_h - right_h).abs() <= 1);
    assert_eq!(tree::size(vm, root).unwrap(), left_n + right_n + 1);
    (left_h.max(right_h) + 1, left_n + right_n + 1)
}

#[test]
fn sorted_set_refill_builds_one_balanced_frozen_tree() {
    let mut vm = Runtime::new();
    let ty = generic(&mut vm, Family::SortedSet.name(), &[TypeHandle::builtin(8)]);
    let values = (0..4096)
        .rev()
        .flat_map(|n| [Value::I32(n), Value::I32(n)])
        .collect();
    let result = sorted_set::from_values(&mut vm, ty.clone(), values, Value::Null).unwrap();
    let _keep = vm.heap.root(result.as_object().unwrap()).unwrap();
    let root = tree::root(&vm, &result).unwrap();
    let mut ids = HashSet::default();
    assert_eq!(inspect(&vm, &root, &mut ids), (13, 4096));
    assert_eq!(ids.len(), 4096);
    let steps = vm.steps;
    tree::freeze(&mut vm, &root).unwrap();
    assert_eq!(
        vm.steps, steps,
        "refill should publish already frozen nodes"
    );
    vm.transient_roots.clear();
    vm.collect_garbage().unwrap();
    let snapshot = snapshot(&vm, &result).unwrap();
    assert_eq!(
        snapshot.values,
        (0..4096).map(Value::I32).collect::<Vec<_>>()
    );
}

#[test]
fn sorted_set_refill_interruption_does_not_change_published_root() {
    for budget in [1, 4, 16, 64, 256, 1024] {
        let mut vm = Runtime::new();
        let ty = generic(&mut vm, Family::SortedSet.name(), &[TypeHandle::builtin(8)]);
        let original = sorted_set::from_values(
            &mut vm,
            ty.clone(),
            (0..3).map(Value::I32).collect(),
            Value::Null,
        )
        .unwrap();
        let _keep = vm.heap.root(original.as_object().unwrap()).unwrap();
        let source = vm
            .make_array(
                TypeHandle::builtin(8),
                (10..100).rev().map(Value::I32).collect(),
            )
            .unwrap();
        let _source = vm.heap.root(source).unwrap();
        let root = tree::root(&vm, &original).unwrap();
        vm.config.max_steps = Some(vm.steps + budget);
        let result = sorted_set::union(&mut vm, &original, &ty, Value::Object(source));
        if let Err(trap) = result {
            assert!(
                matches!(trap, Trap::Error(Error::ResourceLimit(_))),
                "{trap:?}"
            );
        }
        vm.config.max_steps = None;
        assert_eq!(tree::root(&vm, &original).unwrap(), root);
        assert_eq!(
            snapshot(&vm, &original).unwrap().values,
            vec![Value::I32(0), Value::I32(1), Value::I32(2)]
        );
        vm.transient_roots.clear();
        vm.collect_garbage().unwrap();
        assert_eq!(tree::count(&vm, &original).unwrap(), 3);
    }
}

#[test]
fn sorted_set_builder_symmetric_null_still_freezes_and_caches() {
    let mut vm = Runtime::new();
    let item = TypeHandle::builtin(8);
    let ty = generic(
        &mut vm,
        &(Family::SortedSet.name().to_owned() + "+Builder"),
        &[item.clone()],
    );
    let mut root = Value::Null;
    for n in 1..4 {
        root = tree_keyed::add(
            &mut vm,
            root,
            Value::I32(n),
            &ty,
            Family::SortedSet,
            &Value::Null,
            &Value::Null,
            false,
        )
        .unwrap()
        .0;
    }
    let builder = tree::wrap(
        &mut vm,
        ty.clone(),
        Family::SortedSet,
        root.clone(),
        3,
        Value::Null,
        Value::Null,
    )
    .unwrap();
    let _keep = vm.heap.root(builder.as_object().unwrap()).unwrap();
    assert_eq!(get(&vm, &builder, CACHED).unwrap(), Value::Null);
    let assembly = vm
        .load_assembly(include_bytes!(
            "../../../tests/fixtures/Dev21ImmutableBulkFixture.dll"
        ))
        .unwrap();
    let members = vm.assembly(assembly).unwrap().member_refs.clone();
    let e = members
        .into_iter()
        .find_map(|member| {
            if member.name != "SymmetricExceptWith" {
                return None;
            }
            match vm.resolve_method(assembly, member.token, &[], &[]) {
                Ok(CallTarget::External(method)) if method.owner == ty => Some(method),
                _ => None,
            }
        })
        .expect("independent Builder.SymmetricExceptWith MemberRef");
    assert!(call(&mut vm, &e, &[builder.clone(), Value::Null])
        .unwrap()
        .is_err());
    assert_ne!(get(&vm, &builder, CACHED).unwrap(), Value::Null);
    assert_eq!(get(&vm, &builder, VERSION).unwrap(), Value::I32(0));
    let before = vm.steps;
    tree::freeze(&mut vm, &root).unwrap();
    assert_eq!(before, vm.steps, "null operation must have frozen the tree");
}
