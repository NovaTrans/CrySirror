// SPDX-License-Identifier: MPL-2.0
//! One router from a resolved export name to its implementation, shared by
//! Ruby `Win32API#call` and calls from guest code through import thunks.
use super::state;
use anyhow::Result;
use crysirror_ruby::{Value, Vm};

const DIRECTORIES: &[&str] = &[
    "FindFirstFileA", "FindFirstFileW", "FindNextFileA", "FindNextFileW", "FindClose", "GetFileAttributesA",
    "GetFileAttributesW", "CreateDirectoryA", "CreateDirectoryW", "GetCurrentDirectoryA", "GetCurrentDirectoryW",
    "GetDriveTypeA", "GetDriveTypeW", "GetFullPathNameA", "GetFullPathNameW", "GetLogicalDrives",
    "GetSystemDirectoryA", "GetWindowsDirectoryA", "RemoveDirectoryA", "RemoveDirectoryW", "SetCurrentDirectoryA",
    "SetCurrentDirectoryW",
];
const EVENTS: &[&str] = &["CreateEventA", "SetEvent", "ResetEvent", "PulseEvent", "WaitForSingleObject", "WaitForMultipleObjects"];
const FILES: &[&str] = &[
    "_lopen", "_lclose", "_lread", "_hread", "_llseek", "SetFilePointer", "GetFileSize", "GetFileType", "SetEndOfFile",
    "NtReadFile", "CreateFileA", "CreateFileW", "ReadFile", "WriteFile", "CloseHandle", "FlushFileBuffers",
];
const ENVIRONMENT: &[&str] = &[
    "__p__environ", "_initialize_narrow_environment", "_get_initial_narrow_environment", "GetEnvironmentStrings",
    "GetEnvironmentStringsW", "FreeEnvironmentStringsA", "FreeEnvironmentStringsW", "GetEnvironmentVariableA",
    "GetEnvironmentVariableW", "SetEnvironmentVariableA", "SetEnvironmentVariableW",
];
const HEAP: &[&str] = &[
    "LocalAlloc", "LocalFree", "GlobalAlloc", "GlobalFree", "GlobalFlags", "GlobalHandle", "GlobalLock", "GlobalUnlock",
    "GlobalSize", "GlobalReAlloc", "GetProcessHeap", "HeapCreate", "HeapDestroy", "HeapAlloc", "HeapReAlloc", "HeapSize",
    "HeapFree", "HeapValidate", "HeapCompact", "HeapWalk", "malloc", "calloc", "free",
];
const MEMORY: &[&str] = &[
    "lstrcpyA", "lstrcpyW", "lstrcpynA", "lstrcatA", "PathRemoveFileSpecA", "IsBadReadPtr", "IsBadWritePtr",
    "IsBadCodePtr", "VirtualAlloc", "VirtualLock", "VirtualUnlock", "VirtualFree", "VirtualProtect", "VirtualQuery",
    "memcmp", "memcpy", "memset", "strlen", "RtlMoveMemory", "RtlZeroMemory", "RtlFillMemory", "RtlCompareMemory",
];
const INTERNET: &[&str] = &[
    "GetLastError", "InternetOpenA", "InternetConnectA", "InternetOpenUrlA", "HttpQueryInfoA", "InternetReadFile",
    "InternetCloseHandle",
];
const PROFILE: &[&str] = &[
    "GetPrivateProfileStringA", "GetPrivateProfileStringW", "GetPrivateProfileIntA", "GetPrivateProfileIntW",
    "GetProfileStringW", "GetProfileIntW", "WritePrivateProfileStringA", "WriteProfileStringW",
];

/// The host operation for an export, or None for the generic route.
pub(super) fn family(dll: &str, name: &str) -> Option<&'static str> {
    let dll = dll.to_ascii_lowercase();
    if dll == "advapi32" || dll == "advapi32.dll" {
        return Some("win32_registry");
    }
    Some(if DIRECTORIES.contains(&name) {
        "win32_directories"
    } else if EVENTS.contains(&name) {
        "win32_events"
    } else if FILES.contains(&name) {
        "win32_files"
    } else if ENVIRONMENT.contains(&name) {
        "win32_environment"
    } else if HEAP.contains(&name) {
        "win32_heap"
    } else if MEMORY.contains(&name) {
        "win32_memory"
    } else if INTERNET.contains(&name) {
        "win32_internet"
    } else if PROFILE.contains(&name) {
        "win32_profile"
    } else {
        return None;
    })
}

/// Call an export with integer/pointer arguments as guest code does. The
/// result is the raw 32-bit EAX value.
pub(super) fn call_export(vm: &mut Vm, dll: &str, name: &str, args: &[Value]) -> Result<u32> {
    let form = vm.str_new(b"l");
    let name_v = vm.str_new(name.as_bytes());
    let value = match (family(dll, name), name) {
        (_, "GetAsyncKeyState" | "GetKeyState") => {
            let vk = args.first().copied().unwrap_or(Value::Int(0));
            let mode = Value::Int(i64::from(name == "GetAsyncKeyState"));
            super::super::dispatch(vm, "vk", &[vk, mode])?
        }
        (_, "FindWindowA") => {
            let class = args.first().copied().unwrap_or(Value::Nil);
            let title = args.get(1).copied().unwrap_or(Value::Nil);
            super::window::find_window(vm, class, title)?
        }
        (_, "keybd_event") => super::window::keybd_event(vm, args)?,
        (Some(op @ ("win32_registry" | "win32_environment" | "win32_heap" | "win32_internet")), _) => {
            let mut a = vec![name_v];
            a.extend_from_slice(args);
            super::invoke(vm, op, &a)?
        }
        (Some(op), _) => {
            let mut a = vec![name_v, form];
            a.extend_from_slice(args);
            super::invoke(vm, op, &a)?
        }
        (None, _) => {
            let mut a = vec![name_v, form];
            a.extend_from_slice(args);
            super::invoke(vm, "win32_call", &a)?
        }
    };
    Ok(match value {
        Value::Int(n) => n as u32,
        Value::Nil => 0,
        _ => {
            // A pointer-valued result of the Ruby form; guest code receives 0.
            let _ = state(vm)?;
            0
        }
    })
}
