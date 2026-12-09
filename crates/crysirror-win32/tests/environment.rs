// SPDX-License-Identifier: MPL-2.0
use crysirror_win32::{
    environment::{Environment, NarrowCrt},
    heap::Heaps,
    virtual_memory::AddressSpace,
};

fn words(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

#[test]
fn failed_env_snapshot_and_crt_attach_release_temporary_allocations() {
    let mut mem = AddressSpace::default();
    let mut pools = Heaps::default();
    let handle = pools.create(&mut mem, 0, 4096, 16384).unwrap();
    let heap = pools.get(handle).unwrap();
    let mut env = Environment::default();
    env.set(words("A"), Some((words("small"), ()))).unwrap();
    env.set(words("B"), Some((vec![0x65e5; 16000], ()))).unwrap();
    assert_eq!(env.snapshot(heap, &mut mem, false), Err(8));
    let mut crt = NarrowCrt::default();
    assert_eq!(crt.attach(&env, heap, &mut mem), Err(8));
    assert_eq!(crt.environ_address(), 0);
    assert_eq!(crt.initial_environment(), 0);
    let large = heap.alloc(&mut mem, 0, 12000).unwrap();
    heap.free(large).unwrap();
    env.set(words("b"), None).unwrap();
    crt.attach(&env, heap, &mut mem).unwrap();
    let vector = crt.initial_environment();
    let mut entry = [0; 4];
    mem.read(vector, &mut entry).unwrap();
    let mut data = [0; 8];
    mem.read(u32::from_le_bytes(entry), &mut data).unwrap();
    assert_eq!(&data, b"A=small\0");
}

#[test]
fn wrong_free_function_preserves_the_snapshot() {
    let mut env = Environment::<()>::default();
    let mut mem = AddressSpace::default();
    let mut pools = Heaps::default();
    let h = pools.process(&mut mem).unwrap();
    let heap = pools.get(h).unwrap();
    let p = env.snapshot(heap, &mut mem, true).unwrap();
    assert_eq!(env.release(heap, p, false), Err(87));
    let mut bytes = [255; 4];
    mem.read(p, &mut bytes).unwrap();
    assert_eq!(bytes, [0; 4]);
    env.release(heap, p, true).unwrap();
}
