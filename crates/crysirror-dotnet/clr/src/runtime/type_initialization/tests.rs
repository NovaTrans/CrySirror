use super::*;

#[test]
fn initialization_real_memberrefs_reject_forged_shapes_without_side_effects() {
    let mut runtime = Runtime::new();
    let assembly = runtime.load_assembly(include_bytes!(
        "../../../tests/fixtures/TypeInitializationDev34.dll"
    )).unwrap();
    let direct = runtime.find_type(assembly, "Dev34TypeInit.Direct").unwrap();
    let reflected = Value::Object(runtime.reflection_object(RuntimeToken::Type(direct.clone())).unwrap());
    let inner_type = runtime.builtin_type("System.InvalidOperationException");
    let inner = runtime.new_object(&inner_type).unwrap();
    let exception = Value::Object(runtime.new_type_initialization_exception(&direct, inner).unwrap());
    let name = Value::Object(runtime.string("fixture").unwrap());
    let tokens: Vec<_> = runtime.assembly(assembly).unwrap().member_refs.iter().map(|row| row.token).collect();
    let mut checked = 0;
    let mut members = HashSet::default();
    for token in tokens {
        let Ok(CallTarget::External(good)) = runtime.resolve_method(assembly, token, &[], &[]) else { continue; };
        let owner = runtime.base_type_name(&good.owner).unwrap();
        let args = match (owner.as_str(), good.name.as_str()) {
            ("System.Runtime.CompilerServices.RuntimeHelpers", "RunClassConstructor")
                | ("System.Type", "GetTypeFromHandle") => vec![Value::Token(RuntimeToken::Type(direct.clone()))],
            ("System.Type", "get_TypeHandle") => vec![reflected.clone()],
            ("System.TypeInitializationException", ".ctor") => vec![exception.clone(), name.clone(), Value::Object(inner)],
            ("System.TypeInitializationException", "get_TypeName") => vec![exception.clone()],
            _ => continue,
        };
        members.insert((owner, good.name.clone()));
        for variant in 0..10 {
            let mut bad = good.clone();
            match variant {
                0 => bad.signature.explicit_this = true,
                1 => bad.signature.has_this = !bad.signature.has_this,
                2 => bad.signature.calling_convention = 5,
                3 => bad.signature.sentinel = Some(0),
                4 => bad.signature.generic_arity = 1,
                5 => bad.method_args.push(TypeHandle::builtin(8)),
                6 => bad.owner.generic_args.push(TypeHandle::builtin(8)),
                7 => bad.signature.return_type = if bad.signature.return_type == TypeSig::Void {
                    TypeSig::Object
                } else { TypeSig::Void },
                8 if !bad.signature.params.is_empty() => {
                    bad.signature.params[0] = TypeSig::Pinned(Box::new(bad.signature.params[0].clone()));
                }
                8 => bad.signature.params.push(TypeSig::I4),
                _ => {
                    let signature = bad.signature.params.first_mut().unwrap_or(&mut bad.signature.return_type);
                    *signature = match signature {
                        TypeSig::Class(token) => TypeSig::ValueType(*token),
                        TypeSig::ValueType(token) => TypeSig::Class(*token),
                        _ => TypeSig::I4,
                    };
                }
            }
            let before = runtime.heap.stats();
            let statics = runtime.statics.clone();
            let initialized = runtime.type_init.len();
            let result = runtime.call_external(&bad, &args);
            assert!(result.is_err(), "forged initializer API accepted: {bad:?}");
            assert_eq!(runtime.heap.stats(), before, "{bad:?}: {result:?}");
            assert_eq!(runtime.statics, statics);
            assert_eq!(runtime.type_init.len(), initialized);
            assert!(runtime.transient_roots.is_empty());
            checked += 1;
        }
    }
    assert_eq!(members.len(), 5);
    assert!(checked >= 50);
}
