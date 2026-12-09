// SPDX-License-Identifier: MPL-2.0
use crysirror_win32::{
    kernel::{ThreadLocalStorage, mul_div},
    time,
};

#[test]
fn windows_calendar_vectors_and_boundaries() {
    for (ticks, utc) in [
        (0, [1601, 1, 1, 1, 0, 0, 0, 0]),
        (116444736000000000, [1970, 1, 4, 1, 0, 0, 0, 0]),
        (125963387978880000, [2000, 2, 2, 29, 22, 59, 57, 888]),
    ] {
        assert_eq!(time::to_system_time(ticks), Some(utc));
        assert_eq!(time::from_system_time(utc), Some(ticks));
        assert_eq!(time::to_system_time(ticks + 9999), Some(utc));
    }
    let last = time::to_system_time(i64::MAX as u64).unwrap();
    assert_eq!(
        time::from_system_time(last),
        Some(i64::MAX as u64 / 10000 * 10000)
    );
    assert!(time::to_system_time(1 << 63).is_none());
    assert!(time::from_system_time([2100, 2, 1, 29, 0, 0, 0, 0]).is_none());
    assert!(time::from_system_time([2020, 1, 1, 1, 0, 0, 60, 0]).is_none());
}

#[test]
fn tls_values_belong_to_threads_but_allocations_belong_to_process() {
    let mut tls = ThreadLocalStorage::default();
    let slot = tls.alloc().unwrap();
    tls.set(5, slot, 0xbadf00d).unwrap();
    assert_eq!(tls.get(6, slot), Ok(0));
    tls.set(6, slot, 92).unwrap();
    tls.detach_thread(5);
    assert_eq!(tls.get(6, slot), Ok(92));
    assert_eq!(tls.get(5, slot), Ok(0));
    tls.free(slot).unwrap();
    assert_eq!(tls.free(slot), Err(87));
    for _ in 0..1088 {
        tls.alloc().unwrap();
    }
    assert_eq!(tls.alloc(), Err(259));
    assert_eq!(tls.get(6, slot), Ok(0));
    assert_eq!(tls.set(5, u32::MAX, 1), Err(87));
}

#[test]
fn wide_multiply_signed_half_rounding_and_overflow() {
    for (a, b, c, result) in [
        (1, 1, 2, 1),
        (-1, 1, 2, -1),
        (1, -3, -2, 2),
        (4, 1, 3, 1),
        (i32::MAX, i32::MAX, i32::MAX, i32::MAX),
        (i32::MAX, 2, 1, -1),
        (3, 4, 0, -1),
    ] {
        assert_eq!(mul_div(a, b, c), result);
    }
}

#[test]
fn local_offset_and_fat_calendar_rollovers() {
    let exact = time::from_system_time([2000, 1, 0, 1, 10, 20, 22, 0]).unwrap();
    assert_eq!(
        time::to_dos_time(exact),
        Some((10273, (10 << 11) | (20 << 5) | 11))
    );
    assert_eq!(
        time::to_dos_time(exact + 1),
        Some((10273, (10 << 11) | (20 << 5) | 12))
    );
    let leap = time::from_system_time([2000, 2, 0, 28, 23, 59, 59, 999]).unwrap();
    assert_eq!(
        time::to_dos_time(leap),
        Some(((20 << 9) | (2 << 5) | 29, 0))
    );
    assert!(time::to_dos_time(0).is_none());
    assert_eq!(
        time::shift_ticks(exact, 32400),
        Some(exact + 32400 * 10_000_000)
    );
    assert_eq!(
        time::shift_ticks(exact, -18000),
        Some(exact - 18000 * 10_000_000)
    );
}
