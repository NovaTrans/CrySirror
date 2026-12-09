// SPDX-License-Identifier: MPL-2.0
use super::*;

#[test]
#[ignore = "requires installed Unity assemblies and isolated QA state"]
fn installed_collection_memory_checks_guest_bytes_and_overlap() -> Result<()> {
    let (live, _) = boot("collection-memory")?;
    let e = &live.session.as_ref().context("session")?.engine;
    let mut vm = live.domain.lock()?;
    let modern = "Unity.Collections.LowLevel.Unsafe.UnsafeUtility";
    let ty = if e.managed_type(&vm, modern).is_ok() {
        modern
    } else {
        "UnityEngine.UnsafeUtility"
    };
    let asm = e.managed_type(&vm, ty)?.assembly;
    let size = |n: i32| {
        if ty == modern {
            Value::I64(n as i64)
        } else {
            Value::I32(n)
        }
    };
    let i = Value::I32;
    let buffer = vm
        .invoke_static(asm, ty, "Malloc", &[size(70020), i(16), i(4)])?
        .context("buffer")?
        .as_native_int()? as usize;
    let ptr = |at: usize| Value::NativeInt((buffer + at) as isize);
    let original: Vec<u8> = (0..70020).map(|n| (n % 251) as u8).collect();
    vm.write_native(buffer, &original)?;
    let call = |vm: &mut Runtime, name: &str, a: &[Value]| vm.invoke_static(asm, ty, name, a);
    for (src, dest) in [(3, 11), (11, 3)] {
        vm.write_native(buffer, &original)?;
        let mut expected = original.clone();
        expected.copy_within(src..src + 70000, dest);
        call(&mut vm, "MemMove", &[ptr(dest), ptr(src), size(70000)])?;
        ensure!(
            vm.read_native(buffer, 70020)? == expected,
            "overlap {src}->{dest}"
        );
    }
    call(&mut vm, "MemClear", &[ptr(0), size(12)])?;
    let source = vm.read_native(buffer + 30, 8)?;
    call(&mut vm, "MemCpy", &[ptr(2), ptr(30), size(8)])?;
    let result = vm.read_native(buffer, 12)?;
    ensure!(result[..2] == [0; 2] && result[2..10] == source && result[10..] == [0; 2]);
    if ty == modern {
        if vm.find_method(asm, ty, "MemSet", 3).is_ok() {
            call(&mut vm, "MemSet", &[ptr(0), i(125), size(48)])?;
        } else {
            vm.write_native(buffer, &[125; 48])?;
        }
        vm.write_native(buffer + 64, &[6, 7, 0, 8, 9, 0, 10, 11, 0])?;
        call(
            &mut vm,
            "MemCpyStride",
            &[ptr(0), i(4), ptr(70), i(-3), i(2), i(3)],
        )?;
        ensure!(vm.read_native(buffer, 12)? == [10, 11, 125, 125, 8, 9, 125, 125, 6, 7, 125, 125]);
        call(&mut vm, "MemCpyReplicate", &[ptr(17), ptr(64), i(3), i(7)])?;
        ensure!(
            vm.read_native(buffer + 16, 23)?
                == [vec![125], [6, 7, 0].repeat(7), vec![125]].concat()
        );
        for (a, b, ordering) in [(17, 20, 0), (17, 70, -1), (70, 17, 1)] {
            ensure!(
                call(&mut vm, "MemCmp", &[ptr(a), ptr(b), size(3)])?
                    .context("comparison")?
                    .as_i32()?
                    .signum()
                    == ordering
            );
        }
        let previous = vm.read_native(buffer + 70010, 10)?;
        ensure!(
            call(
                &mut vm,
                "MemCpyStride",
                &[ptr(70010), i(8), ptr(0), i(2), i(3), i(2)]
            )
            .is_err()
        );
        ensure!(vm.read_native(buffer + 70010, 10)? == previous);
    }
    call(
        &mut vm,
        "MemMove",
        &[Value::NativeInt(0), Value::NativeInt(0), size(0)],
    )?;
    call(&mut vm, "Free", &[ptr(0), i(4)])?;
    ensure!(call(&mut vm, "MemCpy", &[ptr(0), ptr(1), size(1)]).is_err());
    Ok(())
}
