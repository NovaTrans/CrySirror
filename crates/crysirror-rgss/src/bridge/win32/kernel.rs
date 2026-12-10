// SPDX-License-Identifier: MPL-2.0
//! Process identity, modules and resources, user-mode synchronization,
//! console handles, FormatMessage, name-level file operations, pipes and
//! version resources. Entry points that run guest code (threads, callbacks,
//! game DLLs) execute on the guest CPU (`guest`, `native`).
use super::{
    dword,
    memory::{can_write, read_bytes, read_fixed, store, units},
    null, state,
};
use crate::Event;
use anyhow::{Result, bail};
use crysirror_core::path::{Mount, VfsPath};
use crysirror_ruby::{Value, Vm};
use crysirror_win32::{
    files::{ops::open_file, pipes},
    message, nls, pe,
    process::{self, Process},
    sync,
};
use std::{collections::BTreeMap, sync::Arc};

const INVALID_PARAMETER: u32 = 87;
const INVALID_HANDLE: u32 = 6;
const NOT_SUPPORTED: u32 = 50;
const INSUFFICIENT_BUFFER: u32 = 122;

pub(super) const EXPORTS: &[&str] = &[
    "GetCommandLineA", "GetCommandLineW", "GetCurrentProcess", "GetCurrentProcessId",
    "GetCurrentThread", "GetCurrentThreadId", "GetVersion", "GetVersionExA",
    "GetStartupInfoA", "GetStartupInfoW", "GetModuleHandleA", "GetModuleHandleW",
    "GetModuleHandleExW", "LoadLibraryA", "LoadLibraryW", "LoadLibraryExA", "LoadLibraryExW", "FreeLibrary",
    "GetProcAddress", "GetModuleFileNameA", "GetModuleFileNameW", "DisableThreadLibraryCalls",
    "EncodePointer", "DecodePointer", "IsDebuggerPresent", "IsProcessorFeaturePresent",
    "SetErrorMode", "SetHandleCount", "SetUnhandledExceptionFilter", "UnhandledExceptionFilter",
    "AddVectoredExceptionHandler", "RaiseException", "RtlUnwind", "DebugBreak",
    "OutputDebugStringA", "GetExitCodeProcess", "GetThreadPriority", "SetThreadPriority",
    "SetPriorityClass", "SetThreadDescription", "SetThreadStackGuarantee", "ExitProcess",
    "TerminateProcess", "ExitThread", "TerminateThread", "CreateThread", "ResumeThread",
    "CreateProcessA", "CreateProcessW", "DuplicateHandle", "Sleep", "SleepEx",
    "GetTimeZoneInformation", "SetLocalTime", "GlobalAddAtomA", "HeapSetInformation",
    "NtCurrentTeb", "RtlExitUserProcess", "GetStdHandle", "SetStdHandle", "GetConsoleMode",
    "SetConsoleMode", "GetConsoleOutputCP", "GetConsoleScreenBufferInfo",
    "GetNumberOfConsoleInputEvents", "PeekConsoleInputA", "ReadConsoleA", "ReadConsoleInputA",
    "WriteConsoleA", "WriteConsoleW", "SetConsoleCtrlHandler", "InitializeCriticalSection",
    "InitializeCriticalSectionAndSpinCount", "InitializeCriticalSectionEx",
    "EnterCriticalSection", "LeaveCriticalSection", "DeleteCriticalSection",
    "AcquireSRWLockExclusive", "AcquireSRWLockShared", "ReleaseSRWLockExclusive",
    "ReleaseSRWLockShared", "TryAcquireSRWLockExclusive", "InitOnceBeginInitialize",
    "InitOnceComplete", "InitializeSListHead", "CreateMutexA", "OpenMutexA", "ReleaseMutex",
    "CreateSemaphoreA", "ReleaseSemaphore", "OpenEventA", "FindResourceA", "FindResourceW",
    "LoadResource", "LockResource", "SizeofResource", "FreeResource", "FormatMessageA",
    "FormatMessageW", "DeleteFileA", "DeleteFileW", "MoveFileA", "MoveFileW",
    "SetFileAttributesA", "SetFileAttributesW", "GetFileTime", "SetFileTime",
    "GetFileInformationByHandle", "LockFile", "UnlockFile", "OpenFile", "GetDiskFreeSpaceA",
    "CreateFileMappingA", "CreatePipe", "PeekNamedPipe", "GetFileVersionInfoA",
    "GetFileVersionInfoSizeA", "VerQueryValueA", "CoInitialize", "CoInitializeEx",
    "CoUninitialize", "OleInitialize", "CoCreateInstance", "InitCommonControls", "GetExitCodeThread",
    "RemoveVectoredExceptionHandler",
];

/// Kernel objects without a dedicated service table.
#[derive(Default)]
pub(in crate::bridge) struct KernelState {
    process: Process,
    pub(in crate::bridge) pipes: pipes::Pipes,
    pub(in crate::bridge) mappings: pipes::Mappings,
    strings: BTreeMap<&'static str, u32>,
    teb: Option<u32>,
    image: Option<Arc<[u8]>>,
    /// Found resources: (entry, loaded guest copy, owning module).
    resources: Vec<(pe::Resource, Option<u32>, u32)>,
    /// File images of game DLLs whose resources were read.
    module_images: BTreeMap<u32, Arc<[u8]>>,
    /// LoadLibraryEx data-file and image-resource mappings: base -> path.
    pub(in crate::bridge) data_modules: BTreeMap<u32, String>,
    process_handles: BTreeMap<u32, bool>,
    next_handle: u32,
    com: u32,
}
const RESOURCE_BASE: u32 = 0x4e00_0000;
const OBJECT_BASE: u32 = 0x4d00_0000;

impl KernelState {
    pub(in crate::bridge) fn process(&self) -> &Process {
        &self.process
    }
    pub(in crate::bridge) fn process_mut(&mut self) -> &mut Process {
        &mut self.process
    }
    pub(in crate::bridge) fn forget_module_image(&mut self, base: u32) {
        self.module_images.remove(&base);
    }
    /// Some(true) for a process handle, Some(false) for a thread handle.
    pub(in crate::bridge) fn process_handle_kind(&self, h: u32) -> Option<bool> {
        self.process_handles.get(&h).copied()
    }
    pub(in crate::bridge) fn handles(&self, h: u32) -> bool {
        self.pipes.handles(h) || self.mappings.handles(h) || self.process_handles.contains_key(&h)
    }
    pub(in crate::bridge) fn close(&mut self, h: u32) -> Result<(), u32> {
        if self.pipes.handles(h) {
            self.pipes.close(h)
        } else if self.mappings.handles(h) {
            self.mappings.close(h)
        } else {
            self.process_handles.remove(&h).map(|_| ()).ok_or(INVALID_HANDLE)
        }
    }
}

pub(super) type R<T> = std::result::Result<T, u32>;

pub(super) fn word(v: Value) -> R<u32> {
    if null(v) { Ok(0) } else { dword(v).ok_or(INVALID_PARAMETER) }
}
pub(super) fn text(vm: &mut Vm, v: Value, wide: bool) -> R<String> {
    let u = units(vm, v, wide).ok_or(998u32)?;
    String::from_utf16(&u).map_err(|_| 123)
}
pub(super) fn opt_text(vm: &mut Vm, v: Value, wide: bool) -> R<Option<String>> {
    if null(v) { Ok(None) } else { text(vm, v, wide).map(Some) }
}
pub(super) fn encode(s: &str, wide: bool) -> Vec<u8> {
    let words: Vec<u16> = s.encode_utf16().collect();
    if wide {
        words.iter().flat_map(|w| w.to_le_bytes()).collect()
    } else {
        nls::cp932::encode(&words)
    }
}
pub(super) fn put32(vm: &mut Vm, p: Value, v: u32) -> R<()> {
    if null(p) {
        return Ok(());
    }
    store(vm, p, &v.to_le_bytes()).then_some(()).ok_or(998)
}

fn read_bytes_guest(vm: &mut Vm, p: u32) -> R<[u8; 4]> {
    let mut b = [0u8; 4];
    state(vm).map_err(|_| 8u32)?.win32_memory.read(p, &mut b).map_err(|_| 998u32)?;
    Ok(b)
}

pub(super) fn guest_alloc(vm: &mut Vm, bytes: &[u8]) -> R<u32> {
    let b = state(vm).map_err(|_| 8u32)?;
    let heap = b.win32_heaps.process(&mut b.win32_memory)?;
    let ptr = b.win32_heaps.get(heap)?.alloc(&mut b.win32_memory, 0, bytes.len().max(1) as u32)?;
    b.win32_memory.write(ptr, bytes).map_err(|_| 998u32)?;
    Ok(ptr)
}

/// A NUL-terminated process string at a stable guest address.
pub(super) fn interned(vm: &mut Vm, key: &'static str, value: &str, wide: bool) -> R<u32> {
    if let Some(&p) = state(vm).map_err(|_| 8u32)?.kernel.strings.get(key) {
        return Ok(p);
    }
    let mut bytes = encode(value, wide);
    bytes.extend_from_slice(if wide { &[0, 0] } else { &[0] });
    let p = guest_alloc(vm, &bytes)?;
    state(vm).map_err(|_| 8u32)?.kernel.strings.insert(key, p);
    Ok(p)
}

/// Output a string into a capacity-limited buffer in the GetModuleFileName
/// style: truncation writes size-1 characters plus NUL and reports 122.
fn module_name_out(vm: &mut Vm, name: &str, wide: bool, out: Value, size: u32) -> R<u32> {
    let width = if wide { 2 } else { 1 };
    let bytes = encode(name, wide);
    let chars = (bytes.len() / width) as u32;
    if size == 0 {
        return Err(INSUFFICIENT_BUFFER);
    }
    if chars < size {
        let mut b = bytes;
        b.extend_from_slice(&vec![0; width]);
        store(vm, out, &b).then_some(chars).ok_or(998)
    } else {
        let mut b = bytes[..(size as usize - 1) * width].to_vec();
        b.extend_from_slice(&vec![0; width]);
        if !store(vm, out, &b) {
            return Err(998);
        }
        state(vm).map_err(|_| 8u32)?.wininet.set_last_error(INSUFFICIENT_BUFFER);
        Ok(size)
    }
}

pub(super) fn resource_key(vm: &mut Vm, v: Value, wide: bool) -> R<pe::Key> {
    match v {
        Value::Int(n) if (0..0x10000).contains(&n) => Ok(pe::Key::Id(n as u16)),
        _ => {
            let u = units(vm, v, wide).ok_or(998u32)?;
            Ok(pe::Key::name(&u))
        }
    }
}

pub(super) fn game_image(vm: &mut Vm) -> R<Arc<[u8]>> {
    let b = state(vm).map_err(|_| 8u32)?;
    if let Some(image) = &b.kernel.image {
        return Ok(image.clone());
    }
    let storage = b.assets.storage.clone();
    let name = storage
        .list(Mount::Asset, "")
        .map_err(|_| 2u32)?
        .into_iter()
        .find(|n| n.eq_ignore_ascii_case("Game.exe"))
        .ok_or(pe::ERROR_RESOURCE_DATA_NOT_FOUND)?;
    let reader = storage.open_read(&VfsPath::new(Mount::Asset, &name).map_err(|_| 2u32)?).map_err(|_| 2u32)?;
    let bytes: Arc<[u8]> = crysirror_resource::io::read_all(reader.as_ref(), 64 << 20).map_err(|_| 30u32)?.into();
    state(vm).map_err(|_| 8u32)?.kernel.image = Some(bytes.clone());
    Ok(bytes)
}

/// The file image holding a module's resources: Game.exe for NULL or the
/// executable, a game DLL (also its data-file and image-resource handles,
/// whose low bits are set) from its file. Built-in DLLs carry none.
pub(super) fn module_image(vm: &mut Vm, module: u32) -> R<Arc<[u8]>> {
    if module == 0 || module == process::IMAGE_BASE {
        return game_image(vm);
    }
    let base = module & !3;
    if let Some(image) = state(vm).map_err(|_| 8u32)?.kernel.module_images.get(&base) {
        return Ok(image.clone());
    }
    let k = &state(vm).map_err(|_| 8u32)?.kernel;
    if let Some(path) = k.data_modules.get(&base).cloned() {
        let image = image_for_file(vm, &path)?;
        state(vm).map_err(|_| 8u32)?.kernel.module_images.insert(base, image.clone());
        return Ok(image);
    }
    let p = &k.process;
    let Some(m) = p.native(base) else {
        p.module_file_name(module).map_err(|_| INVALID_HANDLE)?;
        return Err(pe::ERROR_RESOURCE_DATA_NOT_FOUND);
    };
    let path = m.path.clone();
    let image = image_for_file(vm, &path)?;
    state(vm).map_err(|_| 8u32)?.kernel.module_images.insert(base, image.clone());
    Ok(image)
}

/// Image bytes for a file name: Game.exe from the game folder, others
/// through the guest file namespace.
pub(super) fn image_for_file(vm: &mut Vm, name: &str) -> R<Arc<[u8]>> {
    let b = state(vm).map_err(|_| 8u32)?;
    let path = b.win32_files.disk_name(name)?;
    if path.relative().eq_ignore_ascii_case("Game.exe") {
        return game_image(vm);
    }
    let storage = b.assets.storage.clone();
    for mount in [Mount::Save, Mount::Asset] {
        let p = VfsPath::new(mount, path.relative()).map_err(|_| 123u32)?;
        if let Ok(Some(found)) = crysirror_resource::capability_lookup::resolve_ascii_case_insensitive(storage.as_ref(), &p)
            && let Ok(reader) = storage.open_read(&found)
        {
            return crysirror_resource::io::read_all(reader.as_ref(), 64 << 20).map(Into::into).map_err(|_| 30u32);
        }
    }
    if path.relative().to_ascii_lowercase().starts_with("windows/") {
        return Err(pe::ERROR_RESOURCE_DATA_NOT_FOUND);
    }
    Err(2)
}

fn version_block(vm: &mut Vm, name: &str) -> R<Vec<u8>> {
    let bytes = image_for_file(vm, name)?;
    let image = pe::Image::parse(&bytes).map_err(|_| 193u32)?;
    let r = image.find(&pe::Key::Id(16), &pe::Key::Id(1), None)?;
    image.data(r.rva, r.size)
}

struct GuestArgs<'a> {
    vm: &'a mut Vm,
    base: Value,
}
impl message::Arguments for GuestArgs<'_> {
    fn value(&mut self, index: usize) -> R<u32> {
        if null(self.base) {
            return Err(INVALID_PARAMETER);
        }
        let bytes = read_bytes(self.vm, self.base, (index + 1) * 4).map_err(|_| 998u32)?;
        Ok(u32::from_le_bytes(bytes[index * 4..].try_into().unwrap()))
    }
    fn text(&mut self, pointer: u32, wide: bool) -> R<String> {
        text(self.vm, Value::Int(pointer.into()), wide)
    }
}

fn message_table(image: &[u8], id: u32, language: u32) -> R<String> {
    let image = pe::Image::parse(image)?;
    let lang = (language != 0).then_some(language as u16);
    let r = image.find(&pe::Key::Id(11), &pe::Key::Id(1), lang).map_err(|_| message::ERROR_MR_MID_NOT_FOUND)?;
    let data = image.data(r.rva, r.size)?;
    let get = |at: usize| data.get(at..at + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap())).ok_or(13u32);
    let blocks = get(0)?;
    for i in 0..blocks.min(4096) as usize {
        let (low, high, mut entry) = (get(4 + i * 12)?, get(8 + i * 12)?, get(12 + i * 12)? as usize);
        if !(low..=high).contains(&id) {
            continue;
        }
        for _ in low..id {
            entry += u16::from_le_bytes(data.get(entry..entry + 2).ok_or(13u32)?.try_into().unwrap()) as usize;
        }
        let len = u16::from_le_bytes(data.get(entry..entry + 2).ok_or(13u32)?.try_into().unwrap()) as usize;
        let flags = u16::from_le_bytes(data.get(entry + 2..entry + 4).ok_or(13u32)?.try_into().unwrap());
        let body = data.get(entry + 4..entry + len).ok_or(13u32)?;
        let text = if flags & 1 != 0 {
            let w: Vec<u16> = body.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
            String::from_utf16_lossy(&w)
        } else {
            String::from_utf16_lossy(&nls::cp932::decode(body))
        };
        return Ok(text.trim_end_matches('\0').to_owned());
    }
    Err(message::ERROR_MR_MID_NOT_FOUND)
}

/// ExitProcess: game DLLs receive DLL_PROCESS_DETACH first.
pub(super) fn exit_process(vm: &mut Vm, code: u32) -> Result<Value> {
    super::native::process_detach(vm);
    terminate_process(vm, code)
}

fn terminate_process(vm: &mut Vm, code: u32) -> Result<Value> {
    let b = state(vm)?;
    let _ = b.tx.send(Event::End(Ok(())));
    bail!("guest process exited with code {code}")
}

pub(super) fn invoke(vm: &mut Vm, name: &str, form: Value, args: &[Value]) -> Result<Value> {
    let wide = name.ends_with('W');
    let pointer_result = vm.str_bytes(form).is_some_and(|r| r.eq_ignore_ascii_case(b"p"));
    // Calls that end the process or report a guest fault leave through Ruby.
    match (name, args) {
        ("ExitProcess" | "RtlExitUserProcess", [code]) => return exit_process(vm, word(*code).unwrap_or(0)),
        ("TerminateProcess", [h, code]) if matches!(word(*h), Ok(process::CURRENT_PROCESS)) => {
            return terminate_process(vm, word(*code).unwrap_or(0));
        }
        ("ExitThread", [code]) => return exit_process(vm, word(*code).unwrap_or(0)),
        ("TerminateThread", [h, code]) if matches!(word(*h), Ok(process::CURRENT_THREAD) | Ok(process::THREAD_ID)) => {
            return exit_process(vm, word(*code).unwrap_or(0));
        }
        ("RaiseException", [code, flags, ..]) => {
            // A script has no guest frame to unwind to; handlers registered by
            // guest code are reached when guest code raises.
            bail!("unhandled guest exception {:#010x} (flags {:#x})", word(*code).unwrap_or(0), word(*flags).unwrap_or(0))
        }
        ("DebugBreak", []) => bail!("unhandled guest exception 0x80000003 (breakpoint)"),
        ("RtlUnwind", _) => bail!("RtlUnwind works on the calling guest frame; it is not callable from a script"),
        ("Sleep" | "SleepEx", [ms, ..]) => {
            let ms = word(*ms).unwrap_or(0);
            if ms == u32::MAX {
                bail!("Sleep(INFINITE) on the script thread never returns");
            }
            // The game thread blocks without an RGSS frame, as RGSS does; the
            // host keeps running and a closed session ends the wait. Guest
            // threads run meanwhile, and what guest code drew on the screen
            // is presented (screen.rs).
            let deadline = std::time::Instant::now() + std::time::Duration::from_millis(ms.into());
            loop {
                super::guest::run_threads(vm)?;
                // Wave queues, MIDI streams and multimedia timers keep time.
                super::winmm::poll_waves(vm)?;
                super::screen::present(vm, false)?;
                let b = state(vm)?;
                b.check_open()?;
                let left = deadline.saturating_duration_since(std::time::Instant::now());
                if left.is_zero() {
                    break;
                }
                std::thread::sleep(left.min(std::time::Duration::from_millis(10)));
            }
            return Ok(Value::Int(0));
        }
        ("GetCommandLineA" | "GetCommandLineW", []) if pointer_result => {
            let line = state(vm)?.kernel.process.command_line();
            return Ok(vm.str_new(&encode(&line, wide)));
        }
        _ => {}
    }
    let run = |vm: &mut Vm| -> R<u32> {
        match (name, args) {
            ("GetCommandLineA" | "GetCommandLineW", []) => {
                let line = state(vm).map_err(|_| 8u32)?.kernel.process.command_line();
                interned(vm, if wide { "cmdline-w" } else { "cmdline-a" }, &line, wide)
            }
            ("GetCurrentProcess", []) => Ok(process::CURRENT_PROCESS),
            ("GetCurrentThread", []) => Ok(process::CURRENT_THREAD),
            ("GetCurrentProcessId", []) => Ok(process::PROCESS_ID),
            ("GetCurrentThreadId", []) => Ok(super::guest::current_thread(vm)),
            ("GetVersion", []) => Ok(process::get_version()),
            ("GetVersionExA", [info]) => {
                let size = u32::from_le_bytes(read_fixed(vm, *info).ok_or(998u32)?);
                let bytes = process::version_info_a(size)?;
                store(vm, *info, &bytes).then_some(1).ok_or(998)
            }
            ("GetStartupInfoA" | "GetStartupInfoW", [info]) => {
                let desktop = interned(vm, if wide { "desktop-w" } else { "desktop-a" }, "WinSta0\\Default", wide)?;
                let path = state(vm).map_err(|_| 8u32)?.kernel.process.image_path();
                let title = interned(vm, if wide { "title-w" } else { "title-a" }, path, wide)?;
                let mut s = [0u8; 68];
                s[..4].copy_from_slice(&68u32.to_le_bytes());
                s[8..12].copy_from_slice(&desktop.to_le_bytes());
                s[12..16].copy_from_slice(&title.to_le_bytes());
                s[44..48].copy_from_slice(&1u32.to_le_bytes()); // STARTF_USESHOWWINDOW
                s[48..50].copy_from_slice(&1u16.to_le_bytes()); // SW_SHOWNORMAL
                store(vm, *info, &s).then_some(0).ok_or(998)
            }
            ("GetModuleHandleA" | "GetModuleHandleW", [module]) => {
                let module = opt_text(vm, *module, wide)?;
                state(vm).map_err(|_| 8u32)?.kernel.process.module_handle(module.as_deref())
            }
            ("GetModuleHandleExW", [flags, module, out]) => {
                let flags = word(*flags)?;
                if null(*out) || flags & !7 != 0 {
                    return Err(INVALID_PARAMETER);
                }
                let h = if flags & 4 != 0 {
                    // FROM_ADDRESS: the executable image or a module range.
                    let address = word(*module)?;
                    if (process::IMAGE_BASE..process::IMAGE_BASE + 0x0100_0000).contains(&address) {
                        process::IMAGE_BASE
                    } else if let Some(h) = state(vm).map_err(|_| 8u32)?.kernel.process.native_at(address) {
                        h
                    } else {
                        let base = address & !0x000f_ffff;
                        state(vm).map_err(|_| 8u32)?.kernel.process.module_file_name(base).map(|_| base)?
                    }
                } else {
                    let module = opt_text(vm, *module, true)?;
                    state(vm).map_err(|_| 8u32)?.kernel.process.module_handle(module.as_deref())?
                };
                if flags & 2 == 0 && h != process::IMAGE_BASE {
                    let p = &mut state(vm).map_err(|_| 8u32)?.kernel.process;
                    if let Some(m) = p.native_mut(h) {
                        m.refs += 1;
                    } else {
                        let name = p.module_file_name(h)?;
                        p.load_library(&name)?;
                    }
                }
                put32(vm, *out, h).map(|_| 1)
            }
            ("LoadLibraryA" | "LoadLibraryW" | "LoadLibraryExA" | "LoadLibraryExW", [module, rest @ ..]) => {
                if let [file, _] = rest
                    && !null(*file)
                {
                    return Err(INVALID_PARAMETER);
                }
                let module = text(vm, *module, wide)?;
                if module.is_empty() || Process::is_builtin(&module) || module.eq_ignore_ascii_case("game.exe") {
                    return state(vm).map_err(|_| 8u32)?.kernel.process.load_library(&module);
                }
                // Search-path flags (0x8, 0x100..0x1000) select the same game
                // folder; mapping flags are in `native::load_ex`.
                let flags = match rest {
                    [_, flags] => word(*flags)?,
                    _ => 0,
                };
                super::native::load_ex(vm, &module, flags)
            }
            ("FreeLibrary", [h]) => match super::native::free(vm, word(*h)?) {
                Some(r) => r.map(|_| 1),
                None => state(vm).map_err(|_| 8u32)?.kernel.process.free_library(word(*h)?).map(|_| 1),
            },
            ("GetProcAddress", [h, export]) => {
                let h = if null(*h) { process::IMAGE_BASE } else { word(*h)? };
                let (name, ordinal) = match *export {
                    Value::Int(n) if (0..0x10000).contains(&n) => (Err(127), Some(n as u16)),
                    v => (text(vm, v, false), None),
                };
                if h == process::IMAGE_BASE {
                    return Err(127);
                }
                state(vm).map_err(|_| 8u32)?.kernel.process.proc_address(h, name.as_deref().map_err(|e| *e), ordinal)
            }
            ("GetModuleFileNameA" | "GetModuleFileNameW", [h, out, size]) => {
                let name = state(vm).map_err(|_| 8u32)?.kernel.process.module_file_name(word(*h)?)?;
                module_name_out(vm, &name, wide, *out, word(*size)?)
            }
            ("DisableThreadLibraryCalls", [h]) => {
                let h = word(*h)?;
                if super::native::disable_thread_calls(vm, h).is_some() {
                    return Ok(1);
                }
                state(vm).map_err(|_| 8u32)?.kernel.process.module_file_name(h).map(|_| 1)
            }
            ("EncodePointer", [p]) => Ok(state(vm).map_err(|_| 8u32)?.kernel.process.cookie.encode(word(*p)?)),
            ("DecodePointer", [p]) => Ok(state(vm).map_err(|_| 8u32)?.kernel.process.cookie.decode(word(*p)?)),
            ("IsDebuggerPresent", []) => Ok(0),
            ("IsProcessorFeaturePresent", [f]) => Ok(u32::from(process::processor_feature(word(*f)?))),
            ("SetErrorMode", [mode]) => {
                let p = &mut state(vm).map_err(|_| 8u32)?.kernel.process;
                Ok(std::mem::replace(&mut p.error_mode, word(*mode)? & 0x8007))
            }
            ("SetHandleCount", [n]) => Ok(word(*n)?),
            ("SetUnhandledExceptionFilter", [f]) => {
                let p = &mut state(vm).map_err(|_| 8u32)?.kernel.process;
                Ok(std::mem::replace(&mut p.exception_filter, word(*f)?))
            }
            ("UnhandledExceptionFilter", [_]) => Ok(0), // EXCEPTION_CONTINUE_SEARCH
            ("RemoveVectoredExceptionHandler", [h]) => {
                let h = word(*h)?;
                Ok(u32::from(state(vm).map_err(|_| 8u32)?.kernel.process.remove_vectored(h)))
            }
            ("AddVectoredExceptionHandler", [first, handler]) => {
                let handler = word(*handler)?;
                if handler == 0 {
                    return Err(INVALID_PARAMETER);
                }
                let first = word(*first)? != 0;
                Ok(state(vm).map_err(|_| 8u32)?.kernel.process.add_vectored(first, handler))
            }
            ("OutputDebugStringA", [msg]) => {
                if let Some(msg) = opt_text(vm, *msg, false)? {
                    log::debug!(target: "crysirror_rgss::win32", "OutputDebugString: {msg}");
                }
                Ok(0)
            }
            ("GetExitCodeProcess", [h, out]) => {
                let h = word(*h)?;
                let b = state(vm).map_err(|_| 8u32)?;
                if h != process::CURRENT_PROCESS && b.kernel.process_handles.get(&h) != Some(&true) {
                    return Err(INVALID_HANDLE);
                }
                put32(vm, *out, process::STILL_ACTIVE).map(|_| 1)
            }
            ("GetThreadPriority", [h]) => {
                thread_handle(vm, *h)?;
                Ok(state(vm).map_err(|_| 8u32)?.kernel.process.thread_priority as u32)
            }
            ("SetThreadPriority", [h, n]) => {
                thread_handle(vm, *h)?;
                let n = word(*n)? as i32;
                if !matches!(n, -15 | -2..=2 | 15) {
                    return Err(INVALID_PARAMETER);
                }
                state(vm).map_err(|_| 8u32)?.kernel.process.thread_priority = n;
                Ok(1)
            }
            ("SetPriorityClass", [h, class]) => {
                process_handle(vm, *h)?;
                let class = word(*class)?;
                if !matches!(class, 0x20 | 0x40 | 0x80 | 0x100 | 0x4000 | 0x8000 | 0x100000 | 0x200000) {
                    return Err(INVALID_PARAMETER);
                }
                if class & 0x300000 == 0 {
                    state(vm).map_err(|_| 8u32)?.kernel.process.priority_class = class;
                }
                Ok(1)
            }
            ("SetThreadDescription", [h, desc]) => {
                thread_handle(vm, *h).map_err(|_| 0x8007_0006u32)?;
                let d = units(vm, *desc, true).ok_or(0x8007_0057u32)?;
                state(vm).map_err(|_| 8u32)?.kernel.process.thread_description = d;
                Ok(0) // S_OK
            }
            ("SetThreadStackGuarantee", [size]) => {
                if null(*size) {
                    return Err(INVALID_PARAMETER);
                }
                let requested = u32::from_le_bytes(read_fixed(vm, *size).ok_or(998u32)?);
                if requested > 0x10_0000 {
                    return Err(INVALID_PARAMETER);
                }
                put32(vm, *size, 0).map(|_| 1)
            }
            ("CreateThread", [_security, _stack, start, param, flags, tid]) => {
                let start = word(*start)?;
                if start == 0 {
                    return Err(INVALID_PARAMETER);
                }
                let h = super::guest::create_thread(vm, start, word(*param)?, word(*flags)? & 4 != 0).map_err(|_| 8u32)?;
                let id = state(vm).map_err(|_| 8u32)?.guest.threads.last().map(|t| t.id).unwrap_or(0);
                put32(vm, *tid, id)?;
                Ok(h)
            }
            ("ResumeThread", [h]) => {
                let h = word(*h)?;
                if let Some(previous) = super::guest::resume_thread(vm, h) {
                    return Ok(previous);
                }
                thread_handle(vm, Value::Int(h.into()))?;
                Ok(0)
            }
            ("GetExitCodeThread", [h, out]) => {
                let h = word(*h)?;
                let code = match super::guest::thread_exit_code(vm, h) {
                    Some(c) => c,
                    None if h == process::CURRENT_THREAD => process::STILL_ACTIVE,
                    None => return Err(INVALID_HANDLE),
                };
                put32(vm, *out, code).map(|_| 1)
            }
            ("TerminateThread", [h, code]) => match super::guest::terminate_thread(vm, word(*h)?, word(*code)?) {
                Ok(Some(())) => Ok(1),
                Ok(None) => Err(INVALID_HANDLE),
                Err(_) => Err(5), // ERROR_ACCESS_DENIED
            },
            ("TerminateProcess", _) => Err(INVALID_HANDLE),
            ("CreateProcessA" | "CreateProcessW", _) => Err(NOT_SUPPORTED),
            ("DuplicateHandle", [src_proc, src, dst_proc, out, _access, _inherit, options]) => {
                process_handle(vm, *src_proc)?;
                process_handle(vm, *dst_proc)?;
                let src = word(*src)?;
                let options = word(*options)?;
                let b = state(vm).map_err(|_| 8u32)?;
                let h = match src {
                    process::CURRENT_PROCESS | process::CURRENT_THREAD => {
                        b.kernel.next_handle += 4;
                        let h = OBJECT_BASE + b.kernel.next_handle;
                        b.kernel.process_handles.insert(h, src == process::CURRENT_PROCESS);
                        h
                    }
                    h if b.win32_events.handles(h) => b.win32_events.duplicate(h)?,
                    h if b.kernel.process_handles.contains_key(&h) => {
                        let kind = b.kernel.process_handles[&h];
                        b.kernel.next_handle += 4;
                        let n = OBJECT_BASE + b.kernel.next_handle;
                        b.kernel.process_handles.insert(n, kind);
                        n
                    }
                    h if b.kernel.pipes.handles(h) => b.kernel.pipes.duplicate(h)?,
                    h if b.win32_files.handles(h) || b.kernel.mappings.handles(h) => return Err(NOT_SUPPORTED),
                    _ => return Err(INVALID_HANDLE),
                };
                if options & 1 != 0 && src != process::CURRENT_PROCESS && src != process::CURRENT_THREAD {
                    let _ = super::close_handle(state(vm).map_err(|_| 8u32)?, src);
                }
                put32(vm, *out, h).map(|_| 1)
            }
            ("GetTimeZoneInformation", [out]) => {
                let bias = -(crysirror_win32::time::current_utc_offset() / 60) as i32;
                let mut tz = [0u8; 172];
                tz[..4].copy_from_slice(&bias.to_le_bytes());
                let hours = -bias / 60;
                let minutes = (-bias % 60).abs();
                let name: Vec<u16> = format!("UTC{}{:02}:{:02}", if hours < 0 || bias > 0 { '-' } else { '+' }, hours.abs(), minutes)
                    .encode_utf16()
                    .collect();
                for (i, w) in name.iter().enumerate() {
                    tz[4 + i * 2..6 + i * 2].copy_from_slice(&w.to_le_bytes());
                    tz[88 + i * 2..90 + i * 2].copy_from_slice(&w.to_le_bytes());
                }
                // No daylight rules are known: TIME_ZONE_ID_UNKNOWN.
                store(vm, *out, &tz).then_some(0).ok_or(998)
            }
            ("SetLocalTime", [_]) => Err(1314),
            ("GlobalAddAtomA", [s]) => {
                let u = units(vm, *s, false).ok_or(998u32)?;
                state(vm).map_err(|_| 8u32)?.kernel.process.add_atom(&u).map(u32::from)
            }
            ("HeapSetInformation", [heap, class, info, len]) => {
                let class = word(*class)?;
                match class {
                    0 => {
                        if word(*len)? < 4 || null(*info) {
                            return Err(INVALID_PARAMETER);
                        }
                        let v = u32::from_le_bytes(read_fixed(vm, *info).ok_or(998u32)?);
                        let heap = word(*heap)?;
                        state(vm).map_err(|_| 8u32)?.win32_heaps.get(heap).map_err(|_| INVALID_HANDLE)?;
                        if v == 2 || v == 0 { Ok(1) } else { Err(INVALID_PARAMETER) }
                    }
                    1 => Ok(1), // HeapEnableTerminationOnCorruption
                    _ => Err(INVALID_PARAMETER),
                }
            }
            ("NtCurrentTeb", []) => teb(vm),
            ("GetStdHandle", [n]) => {
                let n = word(*n)? as i32;
                let i = match n {
                    -10 => 0,
                    -11 => 1,
                    -12 => 2,
                    _ => return Err(INVALID_HANDLE),
                };
                Ok(state(vm).map_err(|_| 8u32)?.kernel.process.std_handles[i])
            }
            ("SetStdHandle", [n, h]) => {
                let i = match word(*n)? as i32 {
                    -10 => 0,
                    -11 => 1,
                    -12 => 2,
                    _ => return Err(INVALID_HANDLE),
                };
                state(vm).map_err(|_| 8u32)?.kernel.process.std_handles[i] = word(*h)?;
                Ok(1)
            }
            // A GUI process without a console: no console handle is valid.
            ("GetConsoleMode" | "SetConsoleMode" | "GetConsoleScreenBufferInfo" | "GetNumberOfConsoleInputEvents"
            | "PeekConsoleInputA" | "ReadConsoleA" | "ReadConsoleInputA" | "WriteConsoleA" | "WriteConsoleW", _) => {
                Err(INVALID_HANDLE)
            }
            ("GetConsoleOutputCP", []) => Err(INVALID_HANDLE),
            ("SetConsoleCtrlHandler", [handler, add]) => {
                let (handler, add) = (word(*handler)?, word(*add)? != 0);
                let list = &mut state(vm).map_err(|_| 8u32)?.kernel.process.ctrl_handlers;
                if add {
                    list.push(handler);
                } else if let Some(i) = list.iter().rposition(|&h| h == handler) {
                    list.remove(i);
                } else if handler != 0 {
                    return Err(INVALID_PARAMETER);
                }
                Ok(1)
            }
            ("InitializeCriticalSection" | "InitializeCriticalSectionAndSpinCount" | "InitializeCriticalSectionEx", [cs, rest @ ..]) => {
                let spin = rest.first().map(|v| word(*v)).transpose()?.unwrap_or(0);
                if let [_, flags] = rest
                    && word(*flags)? & !0x0700_0000 != 0
                {
                    return Err(INVALID_PARAMETER);
                }
                let mut record = [0u8; 24];
                sync::initialize_critical_section(&mut record, spin);
                store(vm, *cs, &record).then_some(1).ok_or(998)
            }
            ("EnterCriticalSection" | "LeaveCriticalSection" | "DeleteCriticalSection", [cs]) => {
                let mut record: [u8; 24] = read_fixed(vm, *cs).ok_or(998u32)?;
                match name {
                    "EnterCriticalSection" => sync::enter_critical_section(&mut record, process::THREAD_ID)?,
                    "LeaveCriticalSection" => sync::leave_critical_section(&mut record, process::THREAD_ID)?,
                    _ => sync::delete_critical_section(&mut record),
                }
                store(vm, *cs, &record).then_some(0).ok_or(998)
            }
            ("AcquireSRWLockExclusive" | "AcquireSRWLockShared" | "ReleaseSRWLockExclusive" | "ReleaseSRWLockShared"
            | "TryAcquireSRWLockExclusive", [lock]) => {
                let value = u32::from_le_bytes(read_fixed(vm, *lock).ok_or(998u32)?);
                let (next, ret) = match name {
                    "AcquireSRWLockExclusive" => (sync::acquire_srw_exclusive(value)?, 0),
                    "AcquireSRWLockShared" => (sync::acquire_srw_shared(value)?, 0),
                    "ReleaseSRWLockExclusive" => (sync::release_srw_exclusive(value)?, 0),
                    "ReleaseSRWLockShared" => (sync::release_srw_shared(value)?, 0),
                    _ => match sync::try_acquire_srw_exclusive(value) {
                        Some(n) => (n, 1),
                        None => return Ok(0),
                    },
                };
                store(vm, *lock, &next.to_le_bytes()).then_some(ret).ok_or(998)
            }
            ("InitOnceBeginInitialize", [once, flags, pending, context]) => {
                let mut value = u32::from_le_bytes(read_fixed(vm, *once).ok_or(998u32)?);
                let begin = sync::init_once_begin(&mut value, word(*flags)?)?;
                store(vm, *once, &value.to_le_bytes());
                match begin {
                    sync::Begin::Done(ctx) => {
                        put32(vm, *pending, 0)?;
                        put32(vm, *context, ctx)?;
                    }
                    sync::Begin::Pending => put32(vm, *pending, 1)?,
                }
                Ok(1)
            }
            ("InitOnceComplete", [once, flags, context]) => {
                let mut value = u32::from_le_bytes(read_fixed(vm, *once).ok_or(998u32)?);
                sync::init_once_complete(&mut value, word(*flags)?, word(*context)?)?;
                store(vm, *once, &value.to_le_bytes()).then_some(1).ok_or(998)
            }
            ("InitializeSListHead", [head]) => store(vm, *head, &[0; 8]).then_some(0).ok_or(998),
            ("CreateMutexA" | "CreateSemaphoreA", [security, a, rest @ ..]) => {
                if !null(*security) {
                    return Err(NOT_SUPPORTED);
                }
                let created = match (name, rest) {
                    ("CreateMutexA", [label]) => {
                        let label = units(vm, *label, false).ok_or(998u32)?;
                        let owned = word(*a)? != 0;
                        state(vm).map_err(|_| 8u32)?.win32_events.create_mutex(&label, owned)
                    }
                    (_, [max, label]) => {
                        let label = units(vm, *label, false).ok_or(998u32)?;
                        let (initial, max) = (word(*a)?, word(*max)?);
                        state(vm).map_err(|_| 8u32)?.win32_events.create_semaphore(&label, initial, max)
                    }
                    _ => return Err(INVALID_PARAMETER),
                };
                let (h, existed) = created?;
                state(vm).map_err(|_| 8u32)?.wininet.set_last_error(if existed { 183 } else { 0 });
                return Ok(h);
            }
            ("OpenMutexA" | "OpenEventA", [_access, _inherit, label]) => {
                let label = units(vm, *label, false).ok_or(998u32)?;
                let kind = if name == "OpenMutexA" { 1 } else { 0 };
                state(vm).map_err(|_| 8u32)?.win32_events.open(&label, kind)
            }
            ("ReleaseMutex", [h]) => state(vm).map_err(|_| 8u32)?.win32_events.release_mutex(word(*h)?).map(|_| 1),
            ("ReleaseSemaphore", [h, n, previous]) => {
                let old = state(vm).map_err(|_| 8u32)?.win32_events.release_semaphore(word(*h)?, word(*n)?)?;
                put32(vm, *previous, old).map(|_| 1)
            }
            ("FindResourceA" | "FindResourceW", [module, label, kind]) => {
                let module = word(*module)?;
                let (label, kind) = (resource_key(vm, *label, wide)?, resource_key(vm, *kind, wide)?);
                let image = module_image(vm, module)?;
                let resource = pe::Image::parse(&image)?.find(&kind, &label, None)?;
                let k = &mut state(vm).map_err(|_| 8u32)?.kernel;
                if k.resources.len() >= 4096 {
                    return Err(8);
                }
                k.resources.push((resource, None, module));
                Ok(RESOURCE_BASE + k.resources.len() as u32 * 4)
            }
            ("LoadResource" | "SizeofResource", [_module, h]) => {
                let index = resource_index(word(*h)?)?;
                let k = &state(vm).map_err(|_| 8u32)?.kernel;
                let (r, loaded, module) = *k.resources.get(index).ok_or(INVALID_HANDLE)?;
                if name == "SizeofResource" {
                    return Ok(r.size);
                }
                if let Some(p) = loaded {
                    return Ok(p);
                }
                let image = module_image(vm, module)?;
                let data = pe::Image::parse(&image)?.data(r.rva, r.size)?;
                let p = guest_alloc(vm, &data)?;
                state(vm).map_err(|_| 8u32)?.kernel.resources[index].1 = Some(p);
                Ok(p)
            }
            ("LockResource", [h]) => Ok(word(*h)?),
            ("FreeResource", [_]) => Ok(0),
            ("FormatMessageA" | "FormatMessageW", [flags, source, id, lang, buffer, size, va]) => {
                format_message(vm, wide, word(*flags)?, *source, word(*id)?, word(*lang)?, *buffer, word(*size)?, *va)
            }
            ("DeleteFileA" | "DeleteFileW", [path]) => {
                let path = text(vm, *path, wide)?;
                let b = state(vm).map_err(|_| 8u32)?;
                b.win32_files.delete_file(b.assets.storage.as_ref(), &path).map(|_| 1)
            }
            ("MoveFileA" | "MoveFileW", [from, to]) => {
                let (from, to) = (text(vm, *from, wide)?, text(vm, *to, wide)?);
                let b = state(vm).map_err(|_| 8u32)?;
                b.win32_files.move_file(b.assets.storage.as_ref(), &from, &to).map(|_| 1)
            }
            ("SetFileAttributesA" | "SetFileAttributesW", [path, attributes]) => {
                let path = text(vm, *path, wide)?;
                let attributes = word(*attributes)?;
                let b = state(vm).map_err(|_| 8u32)?;
                b.win32_files.set_file_attributes(b.assets.storage.as_ref(), &path, attributes).map(|_| 1)
            }
            ("GetFileTime", [h, created, accessed, written]) => {
                let b = state(vm).map_err(|_| 8u32)?;
                let times = b.win32_files.file_times(b.assets.storage.as_ref(), word(*h)?)?;
                for (p, t) in [created, accessed, written].into_iter().zip(times) {
                    if !null(*p) && !store(vm, *p, &t.to_le_bytes()) {
                        return Err(998);
                    }
                }
                Ok(1)
            }
            ("SetFileTime", [h, created, accessed, written]) => {
                let mut times = [None; 3];
                for (slot, p) in times.iter_mut().zip([created, accessed, written]) {
                    if !null(*p) {
                        *slot = Some(u64::from_le_bytes(read_fixed(vm, *p).ok_or(998u32)?));
                    }
                }
                let b = state(vm).map_err(|_| 8u32)?;
                b.win32_files.set_file_times(b.assets.storage.as_ref(), word(*h)?, times).map(|_| 1)
            }
            ("GetFileInformationByHandle", [h, out]) => {
                let b = state(vm).map_err(|_| 8u32)?;
                let info = b.win32_files.handle_information(b.assets.storage.as_ref(), word(*h)?)?;
                store(vm, *out, &info).then_some(1).ok_or(998)
            }
            ("LockFile" | "UnlockFile", [h, lo, hi, nlo, nhi]) => {
                let offset = u64::from(word(*hi)?) << 32 | u64::from(word(*lo)?);
                let n = u64::from(word(*nhi)?) << 32 | u64::from(word(*nlo)?);
                let f = &mut state(vm).map_err(|_| 8u32)?.win32_files;
                if name == "LockFile" { f.lock(word(*h)?, offset, n) } else { f.unlock(word(*h)?, offset, n) }.map(|_| 1)
            }
            ("OpenFile", [path, of, style]) => open_file_call(vm, *path, *of, word(*style)?),
            ("GetDiskFreeSpaceA", [root, spc, bps, free, total]) => {
                let root = opt_text(vm, *root, false)?;
                let values = state(vm).map_err(|_| 8u32)?.win32_files.disk_free_space(root.as_deref())?;
                for (p, v) in [spc, bps, free, total].into_iter().zip(values) {
                    put32(vm, *p, v)?;
                }
                Ok(1)
            }
            ("CreateFileMappingA", [file, security, protect, hi, lo, label]) => {
                if !null(*security) {
                    return Err(NOT_SUPPORTED);
                }
                let file = word(*file)?;
                let label = units(vm, *label, false).ok_or(998u32)?;
                let size = u64::from(word(*hi)?) << 32 | u64::from(word(*lo)?);
                let b = state(vm).map_err(|_| 8u32)?;
                let file_size = if file == u32::MAX { None } else { Some(b.win32_files.size(file)?) };
                let (h, existed) = b.kernel.mappings.create(file_size, size, word(*protect)?, &label)?;
                b.wininet.set_last_error(if existed { 183 } else { 0 });
                return Ok(h);
            }
            ("CreatePipe", [read, write, security, _size]) => {
                if !null(*security) {
                    return Err(NOT_SUPPORTED);
                }
                if !can_write(vm, *read, 4) || !can_write(vm, *write, 4) {
                    return Err(998);
                }
                let (r, w) = state(vm).map_err(|_| 8u32)?.kernel.pipes.create()?;
                put32(vm, *read, r)?;
                put32(vm, *write, w).map(|_| 1)
            }
            ("PeekNamedPipe", [h, buf, size, read, avail, left]) => {
                let (bytes, total) = state(vm).map_err(|_| 8u32)?.kernel.pipes.peek(word(*h)?, word(*size)? as usize)?;
                if !null(*buf) && !bytes.is_empty() && !store(vm, *buf, &bytes) {
                    return Err(998);
                }
                put32(vm, *read, if null(*buf) { 0 } else { bytes.len() as u32 })?;
                put32(vm, *avail, total)?;
                put32(vm, *left, 0).map(|_| 1)
            }
            ("GetFileVersionInfoSizeA", [path, handle]) => {
                let path = text(vm, *path, false)?;
                put32(vm, *handle, 0)?;
                let block = version_block(vm, &path)?;
                Ok(block.len() as u32 * 2 + 4)
            }
            ("GetFileVersionInfoA", [path, _handle, len, data]) => {
                let path = text(vm, *path, false)?;
                let block = version_block(vm, &path)?;
                let n = (word(*len)? as usize).min(block.len());
                if !store(vm, *data, &block[..n]) {
                    return Err(998);
                }
                Ok(1)
            }
            ("VerQueryValueA", [block, sub, out, len]) => ver_query(vm, *block, *sub, *out, *len),
            ("CoInitialize" | "OleInitialize", [_]) | ("CoInitializeEx", [_, _]) => {
                let k = &mut state(vm).map_err(|_| 8u32)?.kernel;
                k.com += 1;
                Ok(if k.com == 1 { 0 } else { 1 }) // S_OK, then S_FALSE
            }
            ("CoUninitialize", []) => {
                let k = &mut state(vm).map_err(|_| 8u32)?.kernel;
                k.com = k.com.saturating_sub(1);
                Ok(0)
            }
            // COM servers are guest code; no class is registered in this guest.
            ("CoCreateInstance", [clsid, outer, _ctx, iid, out]) => {
                // DirectInput registers its classes; others are not registered
                let c = super::memory::read_bytes(vm, *clsid, 16).ok().and_then(|c| <[u8; 16]>::try_from(c).ok());
                if let Some(c) = c.filter(|c| *c == super::dinput::CLSID_DIRECTINPUT8 || *c == super::dinput::CLSID_DIRECTINPUT) {
                    let i: [u8; 16] = super::memory::read_bytes(vm, *iid, 16)?.try_into().unwrap();
                    let slot = guest_alloc(vm, &[0; 4])?;
                    let r = super::dinput::co_create(vm, c, word(*outer)?, i, slot).map_err(|_| 1235u32)?;
                    let o = u32::from_le_bytes(read_bytes_guest(vm, slot)?);
                    put32(vm, *out, o)?;
                    return Ok(r);
                }
                put32(vm, *out, 0)?;
                Ok(0x8004_0154) // REGDB_E_CLASSNOTREG
            }
            ("InitCommonControls", []) => Ok(0),
            _ => Err(INVALID_PARAMETER),
        }
    };
    let result = run(vm);
    // HRESULT and value-returning calls do not translate failures to 0.
    let hresult = matches!(name, "CoInitialize" | "CoInitializeEx" | "OleInitialize" | "CoCreateInstance" | "SetThreadDescription");
    let invalid = match name {
        "OpenFile" | "ResumeThread" => u32::MAX,
        "GetThreadPriority" => 0x7fff_ffff, // THREAD_PRIORITY_ERROR_RETURN
        _ => 0,
    };
    let b = state(vm)?;
    let n = match result {
        Ok(n) => n,
        Err(code) if hresult => code,
        Err(code) => {
            if code == sync::STATUS_POSSIBLE_DEADLOCK || code == pipes::DEADLOCK {
                bail!("{name} would wait forever on the only guest thread");
            }
            if code == sync::STATUS_RESOURCE_NOT_OWNED {
                bail!("{name}: unhandled guest exception {code:#010x} (resource not owned)");
            }
            b.wininet.set_last_error(code);
            if name == "GetStdHandle" && code == INVALID_HANDLE { u32::MAX } else { invalid }
        }
    };
    let signed = vm.str_bytes(form).is_some_and(|r| r.eq_ignore_ascii_case(b"i"));
    Ok(Value::Int(if signed { i64::from(n as i32) } else { i64::from(n) }))
}

fn resource_index(h: u32) -> R<usize> {
    h.checked_sub(RESOURCE_BASE).filter(|n| n % 4 == 0 && *n > 0).map(|n| (n / 4 - 1) as usize).ok_or(INVALID_HANDLE)
}

fn thread_handle(vm: &mut Vm, h: Value) -> R<()> {
    let h = word(h)?;
    let b = state(vm).map_err(|_| 8u32)?;
    (h == process::CURRENT_THREAD || b.kernel.process_handles.get(&h) == Some(&false)).then_some(()).ok_or(INVALID_HANDLE)
}
fn process_handle(vm: &mut Vm, h: Value) -> R<()> {
    let h = word(h)?;
    let b = state(vm).map_err(|_| 8u32)?;
    (h == process::CURRENT_PROCESS || b.kernel.process_handles.get(&h) == Some(&true)).then_some(()).ok_or(INVALID_HANDLE)
}

pub(super) fn teb(vm: &mut Vm) -> R<u32> {
    if let Some(t) = state(vm).map_err(|_| 8u32)?.kernel.teb {
        return Ok(t);
    }
    let b = state(vm).map_err(|_| 8u32)?;
    let base = b.win32_memory.alloc(0, 0x2000, 0x3000, 4)?;
    let heap = b.win32_heaps.process(&mut b.win32_memory)?;
    let (peb, (major, minor, build)) = (base + 0x1000, process::VERSION);
    let mut t = vec![0u8; 0x1000];
    let put = |buf: &mut Vec<u8>, at: usize, v: u32| buf[at..at + 4].copy_from_slice(&v.to_le_bytes());
    put(&mut t, 0x00, u32::MAX);
    put(&mut t, 0x18, base);
    put(&mut t, 0x20, process::PROCESS_ID);
    put(&mut t, 0x24, process::THREAD_ID);
    put(&mut t, 0x30, peb);
    let mut p = vec![0u8; 0x1000];
    put(&mut p, 0x08, process::IMAGE_BASE);
    put(&mut p, 0x18, heap);
    put(&mut p, 0x64, 1);
    put(&mut p, 0xa4, major);
    put(&mut p, 0xa8, minor);
    p[0xac..0xae].copy_from_slice(&(build as u16).to_le_bytes());
    put(&mut p, 0xb0, 2);
    b.win32_memory.write(base, &t).map_err(|_| 998u32)?;
    b.win32_memory.write(peb, &p).map_err(|_| 998u32)?;
    b.kernel.teb = Some(base);
    Ok(base)
}

#[allow(clippy::too_many_arguments)]
fn format_message(vm: &mut Vm, wide: bool, flags: u32, source: Value, id: u32, lang: u32, buffer: Value, size: u32, va: Value) -> R<u32> {
    let template = if flags & message::FROM_STRING != 0 {
        text(vm, source, wide)?
    } else {
        let mut found = Err(message::ERROR_MR_MID_NOT_FOUND);
        if flags & message::FROM_HMODULE != 0 {
            let module = word(source)?;
            found = if module == 0 || module == process::IMAGE_BASE {
                game_image(vm).and_then(|image| message_table(&image, id, lang))
            } else {
                Err(message::ERROR_MR_MID_NOT_FOUND)
            };
        }
        if found.is_err() && flags & message::FROM_SYSTEM != 0 {
            found = message::system_message(id, lang);
        }
        if flags & (message::FROM_HMODULE | message::FROM_SYSTEM) == 0 {
            return Err(INVALID_PARAMETER);
        }
        found?
    };
    let mut args = GuestArgs { vm, base: va };
    let text = message::format(&template, flags, &mut args, wide)?;
    let mut bytes = encode(&text, wide);
    let width = if wide { 2 } else { 1 };
    let chars = (bytes.len() / width) as u32;
    bytes.extend_from_slice(&vec![0; width]);
    if flags & message::ALLOCATE_BUFFER != 0 {
        let n = (bytes.len() as u32).max(size * width as u32);
        let mut padded = bytes;
        padded.resize(n as usize, 0);
        let p = guest_alloc(vm, &padded)?;
        put32(vm, buffer, p)?;
    } else {
        if chars + 1 > size {
            return Err(INSUFFICIENT_BUFFER);
        }
        if !store(vm, buffer, &bytes) {
            return Err(998);
        }
    }
    Ok(chars)
}

fn open_file_call(vm: &mut Vm, path: Value, of: Value, style: u32) -> R<u32> {
    let path = text(vm, path, false)?;
    let mut record = [0u8; 136];
    record[0] = 136;
    record[1] = 1;
    let full = state(vm).map_err(|_| 8u32)?.win32_files.full_path(&path.encode_utf16().collect::<Vec<_>>())?;
    let full_name = nls::cp932::encode(&full.words);
    let n = full_name.len().min(127);
    record[8..8 + n].copy_from_slice(&full_name[..n]);
    let fail = |vm: &mut Vm, code: u32, mut record: [u8; 136]| -> R<u32> {
        record[2..4].copy_from_slice(&(code as u16).to_le_bytes());
        store(vm, of, &record);
        Err(code)
    };
    if style & open_file::OF_PARSE != 0 {
        return store(vm, of, &record).then_some(0).ok_or(998);
    }
    let b = state(vm).map_err(|_| 8u32)?;
    let storage = b.assets.storage.clone();
    if style & open_file::OF_DELETE != 0 {
        return match b.win32_files.delete_file(storage.as_ref(), &path) {
            Ok(()) => store(vm, of, &record).then_some(1).ok_or(998),
            Err(code) => fail(vm, code, record),
        };
    }
    let access = match style & 3 {
        open_file::OF_READ => 0x8000_0000,
        open_file::OF_WRITE => 0x4000_0000,
        open_file::OF_READWRITE => 0xc000_0000,
        _ => return fail(vm, INVALID_PARAMETER, record),
    };
    let share = match style & 0x70 {
        0x10 => 0,
        0x20 => 1,
        0x30 => 2,
        _ => 3,
    };
    let disposition = if style & open_file::OF_CREATE != 0 { 2 } else { 3 };
    match b.win32_files.create_file(storage.as_ref(), &path, access, share, disposition, 0x80) {
        Ok((h, _)) => {
            store(vm, of, &record);
            if style & open_file::OF_EXIST != 0 {
                let _ = state(vm).map_err(|_| 8u32)?.win32_files.close(h);
                return Ok(1);
            }
            Ok(h)
        }
        Err(code) => fail(vm, code, record),
    }
}

fn ver_query(vm: &mut Vm, block: Value, sub: Value, out: Value, len: Value) -> R<u32> {
    let header = read_bytes(vm, block, 2).map_err(|_| 998u32)?;
    let total = u16::from_le_bytes([header[0], header[1]]) as usize;
    let data = read_bytes(vm, block, total).map_err(|_| 998u32)?;
    let path = units(vm, sub, false).ok_or(998u32)?;
    let (range, is_text) = pe::query_version(&data, &path).map_err(|_| 1813u32)?;
    let (bytes, count) = if is_text {
        let w: Vec<u16> = data[range.clone()].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        let s = String::from_utf16_lossy(&w);
        let mut a = nls::cp932::encode(&s.trim_end_matches('\0').encode_utf16().collect::<Vec<_>>());
        a.push(0);
        let n = a.len() as u32;
        (a, n)
    } else {
        let n = range.len() as u32;
        (data[range.clone()].to_vec(), n)
    };
    // Binary values inside a guest block are returned in place; text and
    // values in Ruby buffers are copied to guest memory.
    let pointer = match dword(block) {
        Some(base) if !is_text && !null(block) => base + range.start as u32,
        _ => guest_alloc(vm, &bytes)?,
    };
    put32(vm, out, pointer)?;
    put32(vm, len, count)?;
    Ok(1)
}
