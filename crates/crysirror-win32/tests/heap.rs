// SPDX-License-Identifier: MPL-2.0
use crysirror_win32::{
    heap::Heaps,
    virtual_memory::{AddressSpace, PAGE_SIZE},
};

#[test]
fn fixed_capacity_in_place_failure_and_transactional_copy() {
    let mut mem = AddressSpace::default();
    let mut hs = Heaps::default();
    let h = hs.create(&mut mem, 0, 0, 4 * PAGE_SIZE).unwrap();
    let heap = hs.get(h).unwrap();
    let a = heap.alloc(&mut mem, 0, 11).unwrap();
    mem.write(a, b"hello world").unwrap();
    let b = heap.alloc(&mut mem, 0, 32).unwrap();
    assert_eq!(heap.realloc(&mut mem, 16, a, 2 * PAGE_SIZE), Err(8));
    assert_eq!(heap.size(a), Ok(11));
    let dest = heap.realloc(&mut mem, 8, a, 2 * PAGE_SIZE).unwrap();
    assert_ne!(a, dest);
    let mut bytes = [1; 15];
    mem.read(dest, &mut bytes).unwrap();
    assert_eq!(&bytes, b"hello world\0\0\0\0");
    assert!(!heap.validate(&mem, a));
    assert!(heap.validate(&mem, 0));
    heap.free(b).unwrap();
    heap.free(dest).unwrap();
    assert!(heap.compact(&mut mem).unwrap() > 0);
    assert_eq!(mem.query(h + PAGE_SIZE).unwrap()[4], 0x2000);
    hs.destroy(&mut mem, h).unwrap();
    assert_eq!(mem.query(h).unwrap()[4], 0x10000);
}

#[test]
fn refused_move_retains_original_and_compact_releases_secondary_region() {
    let mut mem = AddressSpace::default();
    let mut hs = Heaps::default();
    let h = hs.process(&mut mem).unwrap();
    let heap = hs.get(h).unwrap();
    let a = heap.alloc(&mut mem, 0, 18).unwrap();
    let _blocker = heap.alloc(&mut mem, 0, 20).unwrap();
    mem.protect(a, 1, 1).unwrap();
    assert!(heap.realloc(&mut mem, 0, a, 99999).is_err());
    assert_eq!(heap.size(a), Ok(18));
    mem.protect(a, 1, 4).unwrap();
    let large = heap.alloc(&mut mem, 0, 99999).unwrap();
    let region = mem.query(large).unwrap()[1];
    assert_ne!(region, h);
    heap.free(large).unwrap();
    heap.compact(&mut mem).unwrap();
    assert_eq!(mem.query(region).unwrap()[4], 0x10000);
    assert!(hs.destroy(&mut mem, h).is_err());
}

#[test]
fn stale_heap_cannot_destroy_a_replacement_mapping() {
    let mut mem = AddressSpace::default();
    let mut hs = Heaps::default();
    let h = hs.create(&mut mem, 0x40000, 1, 4096).unwrap();
    let addr = hs.get(h).unwrap().alloc(&mut mem, 0, 8).unwrap();
    assert_eq!(mem.query(addr).unwrap()[5], 0x40);
    mem.free(h, 0, 0x8000).unwrap();
    mem.alloc(h, 4096, 0x3000, 4).unwrap();
    assert!(!hs.get(h).unwrap().validate(&mem, 0));
    assert!(hs.destroy(&mut mem, h).is_err());
    assert_eq!(mem.query(h).unwrap()[4], 0x1000);
}

#[test]
fn single_block_validation_detects_decommitted_interior_pages() {
    let mut mem = AddressSpace::default();
    let mut hs = Heaps::default();
    let h = hs.process(&mut mem).unwrap();
    let heap = hs.get(h).unwrap();
    let a = heap.alloc(&mut mem, 0, PAGE_SIZE * 3).unwrap();
    assert!(heap.validate(&mem, a));
    mem.free(h + PAGE_SIZE, PAGE_SIZE, 0x4000).unwrap();
    assert!(!heap.validate(&mem, a));
    assert!(!heap.validate(&mem, 0));
}
