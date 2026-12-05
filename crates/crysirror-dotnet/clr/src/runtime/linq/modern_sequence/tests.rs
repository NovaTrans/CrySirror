use super::*;

#[test]
fn collection_and_comparer_interfaces_reject_members_from_other_slots() {
    let mut runtime = Runtime::new();
    let array = Value::Object(
        runtime
            .make_array(TypeHandle::builtin(8), vec![Value::I32(7)])
            .unwrap(),
    );
    let _root = runtime.heap.root(array.as_object().unwrap()).unwrap();
    let malformed = runtime.linq_interface(
        array,
        "System.Collections.Generic.ICollection`1",
        vec![TypeHandle::builtin(8)],
        "get_Item",
        vec![TypeSig::I4],
        TypeSig::Var(0),
        &[Value::I32(0)],
    );
    assert!(matches!(malformed, Err(Trap::Error(Error::Unsupported(_)))));
    let owner = runtime.builtin_type("System.OrdinalStringComparer");
    let comparer = Value::Object(
        runtime
            .heap
            .allocate(ObjectData::Instance {
                ty: owner,
                fields: crate::value::FieldMap::new(),
            })
            .unwrap(),
    );
    let _root = runtime.heap.root(comparer.as_object().unwrap()).unwrap();
    let text = Value::Object(runtime.string_utf16(vec![65]).unwrap());
    let _root = runtime.heap.root(text.as_object().unwrap()).unwrap();
    for (owner, method, params, result) in [
        (
            "System.Collections.Generic.IComparer`1",
            "Equals",
            vec![TypeSig::Var(0), TypeSig::Var(0)],
            TypeSig::Bool,
        ),
        (
            "System.Collections.Generic.IEqualityComparer`1",
            "Compare",
            vec![TypeSig::Var(0), TypeSig::Var(0)],
            TypeSig::I4,
        ),
    ] {
        let malformed = runtime.linq_interface(
            comparer.clone(),
            owner,
            vec![TypeHandle::builtin(14)],
            method,
            params,
            result,
            &[text.clone(), text.clone()],
        );
        assert!(matches!(malformed, Err(Trap::Error(Error::Unsupported(_)))));
    }
}

#[test]
fn forged_modern_linq_signatures_reject_before_enumerating_or_allocating() {
    let mut runtime = Runtime::new();
    let mut checked = 0;
    for bytes in [
        include_bytes!("../../../../tests/fixtures/LinqModernFixture.dll").as_slice(),
        include_bytes!("../../../../tests/fixtures/LinqOuterJoinFixture.dll").as_slice(),
    ] {
        let assembly = runtime.load_assembly(bytes).unwrap();
        let tokens: Vec<_> = runtime.assemblies[assembly]
            .method_specs
            .iter()
            .map(|m| m.token)
            .collect();
        for token in tokens {
            let Ok(CallTarget::External(good)) = runtime.resolve_method(assembly, token, &[], &[])
            else {
                continue;
            };
            if runtime.base_type_name(&good.owner).unwrap() != "System.Linq.Enumerable"
                || !matches!(
                    good.name.as_str(),
                    "Chunk"
                        | "DistinctBy"
                        | "UnionBy"
                        | "ExceptBy"
                        | "IntersectBy"
                        | "MinBy"
                        | "MaxBy"
                        | "LeftJoin"
                        | "RightJoin"
                        | "TakeLast"
                        | "SkipLast"
                )
            {
                continue;
            }
            let args = vec![Value::Null; good.signature.params.len()];
            assert!(runtime.linq_modern_signature(&good, &args).is_ok());
            let stats = runtime.heap.stats();
            for variant in 0..10 {
                let mut bad = good.clone();
                match variant {
                    0 => bad.signature.return_type = TypeSig::Void,
                    1 => bad.signature.has_this = true,
                    2 => bad.signature.explicit_this = true,
                    3 => bad.signature.calling_convention = 5,
                    4 => bad.signature.sentinel = Some(0),
                    5 => bad.signature.generic_arity += 1,
                    6 => bad.method_args.clear(),
                    7 => bad.owner.generic_args.push(TypeHandle::builtin(8)),
                    8 => bad.signature.params[0] = TypeSig::I4,
                    9 => bad.signature.params.pop().map(|_| ()).unwrap(),
                    _ => unreachable!(),
                }
                assert!(
                    matches!(
                        runtime.linq_modern_enumerable(&bad, &args),
                        Some(Err(Trap::Error(Error::Unsupported(_))))
                    ),
                    "{bad:?}"
                );
                assert_eq!(runtime.heap.stats(), stats);
                checked += 1;
            }
        }
    }
    assert!(checked >= 100);
}
