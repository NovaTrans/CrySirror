// SPDX-License-Identifier: MPL-2.0
use crysirror_win32::virtual_memory::{ACCESS_FAULT, AddressSpace, GUARD_FAULT, PAGE_SIZE as P};

#[test]
fn reserved_ranges_stay_disjoint_and_access_can_cross_adjacent_reservations() {
    let mut vm = AddressSpace::default();
    let base = vm.alloc(0, 65536, 0x3000, 4).unwrap();
    let next = vm.alloc(base + 65536, P, 0x3000, 4).unwrap();
    assert_eq!(vm.protect(next - 1, 2, 2), Err(487));
    vm.write(next - 1, &[9, 8]).unwrap();
    let mut data = [0; 2];
    vm.read(next - 1, &mut data).unwrap();
    assert_eq!(data, [9, 8]);
    assert_eq!(vm.alloc(base + 27, 1, 0x3000, 4), Err(487));
    vm.free(base, 0, 0x8000).unwrap();
    assert_eq!(vm.read(next - 1, &mut data), Err(ACCESS_FAULT));
    assert_eq!(vm.query(next).unwrap()[1], next);
    assert_eq!(vm.alloc(0, 65536, 0x2000, 4).unwrap(), base);
}

#[test]
fn large_reservation_demand_zero_and_decommit() {
    let mut vm = AddressSpace::default();
    let base = vm.alloc(0, 1 << 30, 0x2000, 4).unwrap();
    let end = base + (1 << 30) - P;
    vm.alloc(end, 1, 0x1000, 4).unwrap();
    vm.write(end, &[0xde, 0xad]).unwrap();
    vm.alloc(end, 1, 0x1000, 4).unwrap();
    let mut data = [0; 2];
    vm.read(end, &mut data).unwrap();
    assert_eq!(data, [0xde, 0xad]);
    vm.free(base, 0, 0x4000).unwrap();
    assert_eq!(vm.query(base).unwrap()[3], 1 << 30);
    vm.alloc(end, 1, 0x1000, 4).unwrap();
    vm.read(end, &mut data).unwrap();
    assert_eq!(data, [0, 0]);
    assert_eq!(vm.alloc(u32::MAX - 1, P, 0x3000, 4), Err(487));
}

#[test]
fn guard_is_consumed_but_failed_multiregion_writes_preserve_bytes() {
    let mut vm = AddressSpace::default();
    let base = vm.alloc(0, 2 * P, 0x3000, 4).unwrap();
    vm.write(base + P - 1, &[7, 8]).unwrap();
    vm.protect(base + P, 1, 0x102).unwrap();
    assert_eq!(vm.write(base + P - 1, &[5, 6]), Err(GUARD_FAULT));
    assert_eq!(vm.write(base + P - 1, &[5, 6]), Err(ACCESS_FAULT));
    let mut data = [0; 2];
    vm.read(base + P - 1, &mut data).unwrap();
    assert_eq!(data, [7, 8]);
}

#[test]
fn cache_modifier_follows_reservation_and_failed_protect_is_atomic() {
    let mut vm = AddressSpace::default();
    let base = vm.alloc(0, 2 * P, 0x3000, 0x204).unwrap();
    assert_eq!(vm.protect(base, P, 2), Ok(0x204));
    assert_eq!(vm.query(base).unwrap()[5], 0x202);
    vm.free(base + P, 1, 0x4000).unwrap();
    assert_eq!(vm.protect(base, 2 * P, 4), Err(487));
    assert_eq!(vm.query(base).unwrap()[5], 0x202);
    assert_eq!(vm.alloc(base + P, 1, 0x80000, 1), Ok(base + P));
}

#[test]
#[cfg(any(
    windows,
    target_os = "linux",
    target_os = "macos",
    target_os = "android",
    target_os = "ios"
))]
fn overlapping_page_locks_follow_guest_bytes_and_reservation_lifetime() {
    let mut vm = AddressSpace::default();
    let first = vm.alloc(0, 65536, 0x3000, 4).unwrap();
    let next = vm.alloc(first + 65536, 2 * P, 0x3000, 4).unwrap();
    vm.write(next - 1, b"AB").unwrap();
    vm.lock(next - 1, 2).unwrap();
    vm.lock(next, 1).unwrap();
    vm.write(next - 1, b"CD").unwrap();
    vm.unlock(next, 1).unwrap();
    assert_eq!(vm.unlock(next - 1, 2), Err(158));
    vm.unlock(next - 1, 1).unwrap();
    let mut bytes = [0; 2];
    vm.read(next - 1, &mut bytes).unwrap();
    assert_eq!(&bytes, b"CD");
    vm.protect(next, 1, 1).unwrap();
    assert!(vm.lock(next - 1, 2).is_err());
    assert_eq!(vm.unlock(next - 1, 1), Err(158));
    vm.lock(next - 1, 1).unwrap();
    vm.free(first, 0, 0x8000).unwrap();
    vm.alloc(first, 65536, 0x3000, 4).unwrap();
    assert_eq!(vm.unlock(next - 1, 1), Err(158));
}
