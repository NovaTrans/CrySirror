// SPDX-License-Identifier: MPL-2.0
//! Unity native allocator labels over CLR domain-owned memory. Pointers may
//! enter CIL pointer arithmetic, which validates access in that same domain.
use super::on;
use crate::native::{Engine, R, Shared, host, lock};
use crysirror_dotnet::clr::{Runtime, Value};
use std::collections::{HashMap, HashSet};

const TEMP: i32 = 2;
const TEMP_JOB: i32 = 3;
const PERSISTENT: i32 = 4;

#[derive(Default)]
pub(crate) struct Allocations {
    labels: HashMap<usize, i32>,
    temporary: HashSet<usize>,
}

pub(crate) fn expire_temp(e: &Engine, vm: &mut Runtime) -> R<()> {
    let mut allocations = lock(&e.collection_memory, "Unity allocations")?;
    let Allocations { labels, temporary } = &mut *allocations;
    for address in temporary.drain() {
        vm.release_domain_storage(address)?;
        labels.remove(&address);
    }
    Ok(())
}

fn count(v: &Value) -> R<usize> {
    usize::try_from(v.as_i64()?).map_err(|_| host("invalid Unity native byte count"))
}

pub(crate) fn install(vm: &mut Runtime, engine: &Shared) {
    const TY: &str = "Unity.Collections.LowLevel.Unsafe.UnsafeUtility";
    on(vm, engine, TY, &["Malloc"], 3, true, |e, vm, a| {
        let allocator = a[2].as_i32()?;
        // The player returns null for invalid/inactive allocator labels.
        if !matches!(allocator, TEMP | TEMP_JOB | PERSISTENT) {
            return Ok(Some(Value::NativeInt(0)));
        }
        let size = count(&a[0])?.max(1);
        let alignment = usize::try_from(a[1].as_i32()?)
            .map_err(|_| host("negative allocation alignment"))?
            .max(16);
        let mut allocations = lock(&e.collection_memory, "Unity allocations")?;
        allocations
            .labels
            .try_reserve(1)
            .map_err(|_| host("Unity allocation table exhausted"))?;
        if allocator == TEMP {
            allocations
                .temporary
                .try_reserve(1)
                .map_err(|_| host("Unity frame allocator exhausted"))?;
        }
        let address = vm.allocate_domain_storage(size, alignment)?;
        allocations.labels.insert(address, allocator);
        if allocator == TEMP {
            allocations.temporary.insert(address);
        }
        Ok(Some(Value::NativeInt(address as isize)))
    });
    on(vm, engine, TY, &["Free"], 2, true, |e, vm, a| {
        let address = a[0].as_native_int()? as usize;
        if address == 0 {
            return Ok(None);
        }
        let allocator = a[1].as_i32()?;
        let mut allocations = lock(&e.collection_memory, "Unity allocations")?;
        if allocations.labels.get(&address) != Some(&allocator) {
            return Err(host(
                "Unity native pointer does not belong to this allocator",
            ));
        }
        vm.release_domain_storage(address)?;
        allocations.labels.remove(&address);
        if allocator == TEMP {
            allocations.temporary.remove(&address);
        }
        Ok(None)
    });
    on(vm, engine, TY, &["MemSet"], 3, true, |_, vm, a| {
        vm.fill_guest_memory(
            a[0].as_native_int()? as usize,
            a[1].as_i32()? as u8,
            count(&a[2])?,
        )?;
        Ok(None)
    });
}
