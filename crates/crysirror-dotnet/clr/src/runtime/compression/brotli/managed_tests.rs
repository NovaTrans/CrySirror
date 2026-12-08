use super::*;

fn decoder(vm: &mut Runtime) -> Value {
    let ty = vm.builtin_type(BROTLI);
    let r = Value::Object(
        vm.heap
            .allocate(ObjectData::Instance {
                ty,
                fields: crate::value::FieldMap::new(),
            })
            .unwrap(),
    );
    // The public constructor's capability checks are covered by CLR fixtures.
    // This private-state test doesn't perform endpoint I/O.
    construct(vm, &r, Value::Null, false, 0, true).unwrap();
    let key = r.as_object().unwrap();
    let State::Decoder(d) = vm.compression_state.streams.get_mut(&key).unwrap() else {
        panic!()
    };
    d.feed(include_bytes!(
        "../../../../tests/fixtures/dev31_brotli_vectors/Large.br"
    ))
    .unwrap();
    assert_eq!(d.read(1).unwrap().bytes, [65]);
    assert!(d.memory().0 > 131072);
    r
}
#[test]
fn gc_releases_unreachable_native_decoder_windows() {
    let mut vm = Runtime::new();
    let r = decoder(&mut vm);
    let root = vm.heap.root(r.as_object().unwrap()).unwrap();
    vm.collect_garbage().unwrap();
    assert_eq!(vm.compression_state.streams.len(), 1);
    drop(root);
    vm.collect_garbage().unwrap();
    assert!(vm.compression_state.streams.is_empty());
}
#[test]
fn dispose_releases_decoder_while_managed_receiver_is_rooted() {
    let mut vm = Runtime::new();
    let r = decoder(&mut vm);
    let _root = vm.heap.root(r.as_object().unwrap()).unwrap();
    dispose(&mut vm, &r, true).unwrap();
    assert!(vm.compression_state.streams.is_empty());
    assert_eq!(number(&vm, &r, OPEN).unwrap(), 0);
    dispose(&mut vm, &r, true).unwrap();
}
