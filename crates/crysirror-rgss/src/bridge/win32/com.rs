// SPDX-License-Identifier: MPL-2.0
//! COM method calls from guest code: vtable entries are trap addresses of
//! (interface, slot). Every method is stdcall with `this` first.
use super::{guest::Return, state};
use anyhow::{Result, bail};
use crysirror_ruby::Vm;

/// Resolve a trap address to (interface, slot).
pub(super) fn method_of(vm: &mut Vm, eip: u32) -> Result<Option<(&'static str, u32)>> {
    let bases = state(vm)?.win32_crt.com_bases.clone();
    Ok(bases.iter().find(|(_, base)| eip >= *base && eip < base + 0x1000 && (eip - base) % 16 == 0).map(|(i, b)| (*i, (eip - b) / 16)))
}

/// Handle a trap at a COM method address. Ok(None) continues the thread.
pub(super) fn call(vm: &mut Vm, eip: u32) -> Result<Option<Return>> {
    let Some((interface, slot)) = method_of(vm, eip)? else {
        bail!("guest code called the unmapped host address {eip:#010x}");
    };
    let method = crysirror_win32::dll::com_method(interface, slot).unwrap_or("?");
    super::directx::call(vm, interface, method)
}
