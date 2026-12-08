// SPDX-License-Identifier: MPL-2.0
//! DLLs shipped with a game: `crysirror_win32::loader` maps the PE image
//! into the guest address space, imports bind to built-in DLL thunks or to
//! other game DLLs, and TLS callbacks and DllMain run on the guest CPU.
//!
//! Search order: built-in system DLLs first (they stand for System32 and
//! KnownDLLs), then the game folder through the guest file namespace.
//! An import that no built-in DLL provides binds to a trap address that
//! fails visibly when called; a missing game DLL or game DLL export fails
//! the load as on Windows (126/127).
use super::{guest, kernel::R, state};
use crysirror_ruby::Vm;
use crysirror_win32::{
    dll,
    loader::{self, Symbol},
    process::NativeModule,
};

const DLL_PROCESS_DETACH: u32 = 0;
const DLL_PROCESS_ATTACH: u32 = 1;
const DLL_THREAD_ATTACH: u32 = 2;
const DLL_THREAD_DETACH: u32 = 3;
/// ERROR_DLL_INIT_FAILED
const INIT_FAILED: u32 = 1114;
/// TEB.ThreadLocalStoragePointer and the implicit TLS slots per thread.
const TEB_TLS_POINTER: u32 = 0x2c;
const TLS_SLOTS: u32 = 256;

fn leaf(name: &str) -> String {
    let leaf = name.rsplit(['\\', '/']).next().unwrap_or(name);
    if leaf.contains('.') { leaf.into() } else { format!("{leaf}.dll") }
}

/// LoadLibrary for a name that is not a built-in DLL.
pub(super) fn load(vm: &mut Vm, name: &str) -> R<u32> {
    // A Visual C++ runtime or API-set name is the built-in CRT/kernel.
    if let Some(target) = dll::import_targets(name).first() {
        return state(vm).map_err(|_| 8u32)?.kernel.process_mut().load_library(target);
    }
    // The module trap region must be reserved before an image is placed.
    guest::ready(vm).map_err(|_| 8u32)?;
    let mut loaded = Vec::new();
    let h = match open(vm, name, &mut loaded) {
        Ok(h) => h,
        Err(e) => {
            log::warn!(target: "crysirror_rgss::win32", "LoadLibrary {name}: error {e}");
            for h in loaded.into_iter().rev() {
                discard(vm, h);
            }
            return Err(e);
        }
    };
    // Initialization runs after every image of this load is mapped and
    // bound: dependencies first, in load order.
    for &m in &loaded {
        if let Err(e) = attach(vm, m) {
            for h in loaded.iter().rev() {
                discard(vm, *h);
            }
            return Err(e);
        }
    }
    Ok(h)
}

fn read_image(vm: &mut Vm, name: &str) -> R<std::sync::Arc<[u8]>> {
    let file = if name.rsplit(['\\', '/']).next().is_some_and(|l| l.contains('.')) { name.to_string() } else { format!("{name}.dll") };
    super::kernel::image_for_file(vm, &file).map_err(|e| if e == 2 || e == 3 || e == 1812 { 126 } else { e })
}

/// Map and bind one image (and its game DLL imports); returns its handle.
/// Newly mapped modules are appended to `loaded`.
fn open(vm: &mut Vm, name: &str, loaded: &mut Vec<u32>) -> R<u32> {
    open_with(vm, name, loaded, true)
}

/// `resolve` false: DONT_RESOLVE_DLL_REFERENCES (no imports, TLS or DllMain).
fn open_with(vm: &mut Vm, name: &str, loaded: &mut Vec<u32>, resolve: bool) -> R<u32> {
    if let Some(h) = state(vm).map_err(|_| 8u32)?.kernel.process_mut().find_native(name) {
        if let Some(m) = state(vm).map_err(|_| 8u32)?.kernel.process_mut().native_mut(h) {
            m.refs += 1;
        }
        return Ok(h);
    }
    let bytes = read_image(vm, name)?;
    let layout = loader::parse(&bytes)?;
    let mut image = layout.map(&bytes)?;
    drop(bytes);
    let mem = &mut state(vm).map_err(|_| 8u32)?.win32_memory;
    let base = match mem.alloc(layout.image_base, layout.size_of_image, 0x3000, 0x40) {
        Ok(b) if b == layout.image_base => b,
        Ok(b) => {
            let _ = mem.free(b, 0, 0x8000);
            mem.alloc(0, layout.size_of_image, 0x3000, 0x40)?
        }
        Err(_) => mem.alloc(0, layout.size_of_image, 0x3000, 0x40)?,
    };
    let fail = |vm: &mut Vm, e: u32| {
        if let Ok(b) = state(vm) {
            let _ = b.win32_memory.free(base, 0, 0x8000);
        }
        e
    };
    if let Err(e) = layout.relocate(&mut image, base) {
        return Err(fail(vm, e));
    }
    let (exports, imports, tls) = match (layout.exports(&image), layout.imports(&image), layout.tls(&image, base)) {
        (Ok(e), Ok(i), Ok(t)) => (e, i, t),
        (Err(e), ..) | (_, Err(e), _) | (.., Err(e)) => return Err(fail(vm, e)),
    };
    let path = {
        let b = state(vm).map_err(|_| 8u32)?;
        let relative = b.win32_files.disk_name(&leaf_path(name)).map(|p| p.relative().replace('/', "\\")).unwrap_or_else(|_| leaf(name));
        format!("C:\\{relative}")
    };
    let order = state(vm).map_err(|_| 8u32)?.kernel.process_mut().natives().map(|(_, m)| m.order + 1).max().unwrap_or(0);
    // Registered before its imports bind, so circular imports resolve.
    state(vm).map_err(|_| 8u32)?.kernel.process_mut().add_native(base, NativeModule {
        path,
        size: layout.size_of_image,
        refs: 1,
        entry: if resolve && layout.entry != 0 && layout.dll { base + layout.entry } else { 0 },
        exports,
        thread_calls: true,
        tls: None,
        attached: false,
        dependencies: Vec::new(),
        order,
    });
    let mut dependencies = Vec::new();
    let imports = if resolve { imports } else { Vec::new() };
    let tls = if resolve { tls } else { None };
    let bound = (|| -> R<()> {
        for import in &imports {
            // System DLLs bind per symbol to the built-in implementations;
            // game DLLs are mapped and must export every imported symbol.
            let targets = dll::import_targets(&import.dll);
            let system = !targets.is_empty() || dll::is_system_dll(&import.dll);
            let modules: Vec<u32> = if system {
                let p = state(vm).map_err(|_| 8u32)?.kernel.process_mut();
                targets.iter().filter_map(|f| p.load_library(f).ok()).collect()
            } else {
                let h = open(vm, &import.dll, loaded)?;
                dependencies.push(h);
                vec![h]
            };
            for (slot, symbol) in &import.entries {
                let p = state(vm).map_err(|_| 8u32)?.kernel.process_mut();
                let found = modules.iter().find_map(|&m| {
                    match symbol {
                        Symbol::Name(n) => p.proc_address(m, Ok(dll::canonical_export(n)), None),
                        Symbol::Ordinal(o) => p.proc_address(m, Err(127), Some(*o)),
                    }
                    .ok()
                });
                let address = match found {
                    Some(a) => a,
                    None if system => {
                        let text = match symbol {
                            Symbol::Name(n) => n.clone(),
                            Symbol::Ordinal(o) => format!("#{o}"),
                        };
                        p.unresolved_thunk(&import.dll, &text)
                    }
                    None => return Err(127),
                };
                let at = *slot as usize;
                image.get_mut(at..at + 4).ok_or(loader::BAD_FORMAT)?.copy_from_slice(&address.to_le_bytes());
            }
        }
        Ok(())
    })();
    if let Err(e) = bound {
        state(vm).map_err(|_| 8u32)?.kernel.process_mut().remove_native(base);
        return Err(fail(vm, e));
    }
    if let Err(e) = state(vm).map_err(|_| 8u32)?.win32_memory.write(base, &image) {
        state(vm).map_err(|_| 8u32)?.kernel.process_mut().remove_native(base);
        return Err(fail(vm, e));
    }
    let index = match &tls {
        Some(t) => Some(tls_index(vm, base, t)?),
        None => None,
    };
    if let Some(m) = state(vm).map_err(|_| 8u32)?.kernel.process_mut().native_mut(base) {
        m.dependencies = dependencies;
        m.tls = index.zip(tls);
    }
    loaded.push(base);
    Ok(base)
}

fn leaf_path(name: &str) -> String {
    if name.rsplit(['\\', '/']).next().is_some_and(|l| l.contains('.')) { name.into() } else { format!("{name}.dll") }
}

/// Assign the next implicit TLS index and give every thread its block.
fn tls_index(vm: &mut Vm, base: u32, tls: &loader::Tls) -> R<u32> {
    let p = state(vm).map_err(|_| 8u32)?.kernel.process();
    let index = p.natives().filter(|(h, m)| *h != base && m.tls.is_some()).map(|(_, m)| m.tls.as_ref().unwrap().0 + 1).max().unwrap_or(0);
    if index >= TLS_SLOTS {
        return Err(8);
    }
    super::guest::write(vm, tls.index_address, index).map_err(|_| 998u32)?;
    for teb in guest::tebs(vm).map_err(|_| 8u32)? {
        thread_block(vm, teb, index, &tls.template)?;
    }
    Ok(index)
}

fn thread_block(vm: &mut Vm, teb: u32, index: u32, template: &[u8]) -> R<()> {
    let mem = &mut state(vm).map_err(|_| 8u32)?.win32_memory;
    let mut slots = [0u8; 4];
    mem.read(teb + TEB_TLS_POINTER, &mut slots)?;
    let mut array = u32::from_le_bytes(slots);
    if array == 0 {
        array = mem.alloc(0, TLS_SLOTS * 4, 0x3000, 4)?;
        mem.write(teb + TEB_TLS_POINTER, &array.to_le_bytes())?;
    }
    let block = mem.alloc(0, (template.len() as u32).max(1), 0x3000, 4)?;
    mem.write(block, template)?;
    mem.write(array + index * 4, &block.to_le_bytes())
}

/// A new guest thread's TEB (a copy of the main thread's): its own TLS
/// array and data blocks.
pub(super) fn thread_created(vm: &mut Vm, teb: u32) -> R<()> {
    let _ = state(vm).map_err(|_| 8u32)?.win32_memory.write(teb + TEB_TLS_POINTER, &0u32.to_le_bytes());
    let blocks: Vec<(u32, Vec<u8>)> =
        state(vm).map_err(|_| 8u32)?.kernel.process_mut().natives().filter_map(|(_, m)| m.tls.as_ref().map(|(i, t)| (*i, t.template.clone()))).collect();
    for (index, template) in blocks {
        thread_block(vm, teb, index, &template)?;
    }
    Ok(())
}

fn ordered(vm: &mut Vm) -> Vec<(u32, NativeModule)> {
    let mut all: Vec<(u32, NativeModule)> =
        state(vm).map(|b| b.kernel.process_mut().natives().map(|(h, m)| (h, m.clone())).collect()).unwrap_or_default();
    all.sort_by_key(|(_, m)| m.order);
    all
}

fn notify(vm: &mut Vm, base: u32, m: &NativeModule, reason: u32, reserved: u32) -> anyhow::Result<u32> {
    if let Some((_, tls)) = &m.tls {
        for &cb in &tls.callbacks {
            guest::call(vm, cb, &[base, reason, reserved])?;
        }
    }
    if m.entry == 0 {
        return Ok(1);
    }
    guest::call(vm, m.entry, &[base, reason, reserved])
}

fn attach(vm: &mut Vm, base: u32) -> R<()> {
    let Some(m) = state(vm).map_err(|_| 8u32)?.kernel.process_mut().native(base).cloned() else { return Ok(()) };
    if m.attached {
        return Ok(());
    }
    guest::ready(vm).map_err(|_| 8u32)?;
    let ok = notify(vm, base, &m, DLL_PROCESS_ATTACH, 0).map_err(|e| {
        log::warn!(target: "crysirror_rgss::win32", "{} DllMain: {e:#}", m.path);
        INIT_FAILED
    })?;
    if ok == 0 {
        let _ = notify(vm, base, &m, DLL_PROCESS_DETACH, 0);
        return Err(INIT_FAILED);
    }
    if let Some(m) = state(vm).map_err(|_| 8u32)?.kernel.process_mut().native_mut(base) {
        m.attached = true;
    }
    Ok(())
}

/// Unmap a module whose load failed (no DllMain detach unless attached).
fn discard(vm: &mut Vm, base: u32) {
    let Ok(b) = state(vm) else { return };
    let Some(m) = b.kernel.process_mut().native(base).cloned() else { return };
    if m.attached {
        let _ = notify(vm, base, &m, DLL_PROCESS_DETACH, 0);
    }
    if let Ok(b) = state(vm) {
        b.kernel.process_mut().remove_native(base);
        let _ = b.win32_memory.free(base, 0, 0x8000);
    }
}

/// LoadLibraryEx with mapping flags for a game DLL.
/// 0x1 DONT_RESOLVE_DLL_REFERENCES: mapped and relocated only.
/// 0x2/0x40 AS_DATAFILE(_EXCLUSIVE): the file bytes, handle | 1.
/// 0x20 AS_IMAGE_RESOURCE: the image layout, unrelocated, handle | 2.
/// A module already loaded as an image is returned as it is.
pub(super) fn load_ex(vm: &mut Vm, name: &str, flags: u32) -> R<u32> {
    if flags & 0x62 == 0 {
        if flags & 1 == 0 {
            return load(vm, name);
        }
        if let Some(h) = state(vm).map_err(|_| 8u32)?.kernel.process_mut().find_native(name) {
            return open(vm, name, &mut Vec::new()).map(|_| h);
        }
        guest::ready(vm).map_err(|_| 8u32)?;
        return open_with(vm, name, &mut Vec::new(), false);
    }
    if let Some(h) = state(vm).map_err(|_| 8u32)?.kernel.process_mut().find_native(name) {
        if let Some(m) = state(vm).map_err(|_| 8u32)?.kernel.process_mut().native_mut(h) {
            m.refs += 1;
        }
        return Ok(h);
    }
    let bytes = read_image(vm, name)?;
    let (data, tag) = if flags & 0x20 != 0 {
        (loader::parse(&bytes)?.map(&bytes)?, 2)
    } else {
        (bytes.to_vec(), 1)
    };
    let mem = &mut state(vm).map_err(|_| 8u32)?.win32_memory;
    let base = mem.alloc(0, (data.len() as u32).max(1), 0x3000, 4)?;
    mem.write(base, &data)?;
    let _ = mem.protect(base, (data.len() as u32).max(1), 2);
    let path = {
        let b = state(vm).map_err(|_| 8u32)?;
        let relative = b.win32_files.disk_name(&leaf_path(name)).map(|p| p.relative().replace('/', "\\")).unwrap_or_else(|_| leaf(name));
        format!("C:\\{relative}")
    };
    state(vm).map_err(|_| 8u32)?.kernel.data_modules.insert(base, path);
    Ok(base | tag)
}

/// FreeLibrary of a game DLL; None when `h` is not one.
pub(super) fn free(vm: &mut Vm, h: u32) -> Option<R<()>> {
    if h & 3 != 0 {
        let b = state(vm).ok()?;
        b.kernel.data_modules.remove(&(h & !3))?;
        b.kernel.forget_module_image(h & !3);
        let _ = b.win32_memory.free(h & !3, 0, 0x8000);
        return Some(Ok(()));
    }
    let m = state(vm).ok()?.kernel.process_mut().native_mut(h)?;
    m.refs -= 1;
    if m.refs > 0 {
        return Some(Ok(()));
    }
    let dependencies = m.dependencies.clone();
    discard(vm, h);
    for d in dependencies {
        free(vm, d);
    }
    Some(Ok(()))
}

/// DisableThreadLibraryCalls; None when `h` is not a game DLL.
pub(super) fn disable_thread_calls(vm: &mut Vm, h: u32) -> Option<()> {
    state(vm).ok()?.kernel.process_mut().native_mut(h)?.thread_calls = false;
    Some(())
}

/// DLL_THREAD_ATTACH (`attach`) or DETACH on the running guest thread.
pub(super) fn thread_notify(vm: &mut Vm, attach: bool) -> anyhow::Result<()> {
    let reason = if attach { DLL_THREAD_ATTACH } else { DLL_THREAD_DETACH };
    let mut modules = ordered(vm);
    if !attach {
        modules.reverse();
    }
    for (base, m) in modules {
        if m.attached && m.thread_calls {
            notify(vm, base, &m, reason, 0)?;
        }
    }
    Ok(())
}

/// Process exit: DLL_PROCESS_DETACH (lpReserved non-NULL) in reverse order.
pub(super) fn process_detach(vm: &mut Vm) {
    for (base, m) in ordered(vm).into_iter().rev() {
        if m.attached {
            let _ = notify(vm, base, &m, DLL_PROCESS_DETACH, 1);
            if let Some(m) = state(vm).ok().and_then(|b| b.kernel.process_mut().native_mut(base)) {
                m.attached = false;
            }
        }
    }
}

/// Win32API.new for a game DLL: (export address) or the MRI error text.
pub(super) fn resolve(vm: &mut Vm, library: &str, function: &str) -> Result<u32, String> {
    let h = load(vm, library).map_err(|_| format!("LoadLibrary: {library}"))?;
    let p = state(vm).map_err(|e| e.to_string())?.kernel.process();
    p.proc_address(h, Ok(function), None)
        .or_else(|_| p.proc_address(h, Ok(&format!("{function}A")), None))
        .map_err(|_| format!("GetProcAddress: {function} or {function}A"))
}
