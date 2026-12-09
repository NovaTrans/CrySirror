// SPDX-License-Identifier: MPL-2.0
use crysirror_win32::events::{Events, TIMEOUT, WaitStart};
use std::{thread, time::Duration};

fn pending(w: WaitStart) -> u64 {
    match w {
        WaitStart::Pending(t) => t,
        _ => panic!("expected pending wait"),
    }
}
#[test]
fn manual_and_auto_pulses_wake_only_eligible_registered_waiters() {
    let mut e = Events::default();
    let manual = e.create(&[], true, false).unwrap().0;
    let auto = e.create(&[], false, false).unwrap().0;
    let all = pending(e.wait(&[manual, auto], true, u32::MAX).unwrap());
    let first = pending(e.wait(&[auto], false, u32::MAX).unwrap());
    let second = pending(e.wait(&[auto], false, u32::MAX).unwrap());
    e.pulse(auto).unwrap();
    assert_eq!(e.poll(all).unwrap(), None);
    assert_eq!(e.poll(first).unwrap(), Some(0));
    assert_eq!(e.poll(second).unwrap(), None);
    assert_eq!(
        e.wait(&[auto], false, 0).unwrap(),
        WaitStart::Ready(TIMEOUT)
    );
    let m1 = pending(e.wait(&[auto, manual], false, u32::MAX).unwrap());
    let m2 = pending(e.wait(&[manual], false, u32::MAX).unwrap());
    e.pulse(manual).unwrap();
    assert_eq!(e.poll(m1).unwrap(), Some(1));
    assert_eq!(e.poll(m2).unwrap(), Some(0));
    assert_eq!(e.poll(all).unwrap(), None);
    e.set(manual).unwrap();
    e.set(auto).unwrap();
    assert_eq!(e.poll(all).unwrap(), Some(0));
    assert_eq!(e.poll(second).unwrap(), None);
    e.set(auto).unwrap();
    e.reset(auto).unwrap();
    assert_eq!(e.poll(second).unwrap(), Some(0));
}

#[test]
fn expired_wait_does_not_consume_later_signal() {
    let mut e = Events::default();
    let h = e.create(&[], false, false).unwrap().0;
    let t = pending(e.wait(&[h], false, 1).unwrap());
    thread::sleep(Duration::from_millis(3));
    e.set(h).unwrap();
    assert_eq!(e.poll(t).unwrap(), Some(TIMEOUT));
    assert_eq!(e.wait(&[h], false, 0).unwrap(), WaitStart::Ready(0));
    assert_eq!(e.poll(t), Err(6));
}
