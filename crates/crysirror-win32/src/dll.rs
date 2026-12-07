// SPDX-License-Identifier: Apache-2.0
//! Adapted from retrowin32 win32/system/src/dll.rs and the built-in DLL tables.
//! CrySirror binds by export name and validated guest signature, without PE
//! images, CPU emulation or host function pointers. See the crate README.

#[derive(Debug)]
pub struct Shim {
    pub name: &'static str,
    pub arguments: &'static str,
    pub result: &'static str,
}

pub struct BuiltinDLL {
    pub file_name: &'static str,
    pub shims: &'static [Shim],
}

const fn shim(name: &'static str, arguments: &'static str, result: &'static str) -> Shim {
    Shim {
        name,
        arguments,
        result,
    }
}

const DLLS: &[BuiltinDLL] = &[
    BuiltinDLL {
        file_name: "ntdll.dll",
        shims: &[shim("NtReadFile", "llllpplpp", "l")],
    },
    BuiltinDLL {
        file_name: "shlwapi.dll",
        shims: &[shim("PathRemoveFileSpecA", "p", "l")],
    },
    BuiltinDLL {
        file_name: "ucrtbase.dll",
        shims: &[
            shim("__p__environ", "", "l"),
            shim("_initialize_narrow_environment", "", "i"),
            shim("_get_initial_narrow_environment", "", "l"),
            shim("malloc", "l", "l"),
            shim("calloc", "ll", "l"),
            shim("free", "l", "v"),
            shim("memcpy", "ppl", "l"),
            shim("memset", "pll", "l"),
            shim("strlen", "p", "l"),
        ],
    },
    BuiltinDLL {
        file_name: "vcruntime140.dll",
        shims: &[
            shim("memcpy", "ppl", "l"),
            shim("memset", "pll", "l"),
            shim("memcmp", "ppl", "i"),
        ],
    },
    BuiltinDLL {
        file_name: "advapi32.dll",
        shims: &[
            shim("RegCloseKey", "l", "l"),
            shim("RegCreateKeyA", "lpp", "l"),
            shim("RegCreateKeyExA", "lplpllppp", "l"),
            shim("RegCreateKeyExW", "lplpllppp", "l"),
            shim("RegOpenKeyA", "lpp", "l"),
            shim("RegOpenKeyExA", "lpllp", "l"),
            shim("RegSetValueExA", "lpllpl", "l"),
            shim("RegSetValueExW", "lpllpl", "l"),
            shim("RegQueryValueExA", "lppppp", "l"),
            shim("RegQueryValueExW", "lppppp", "l"),
        ],
    },
    BuiltinDLL {
        file_name: "winmm.dll",
        shims: &[shim("timeGetTime", "", "l")],
    },
    BuiltinDLL {
        file_name: "wininet.dll",
        shims: &[
            shim("InternetOpenA", "plppl", "l"),
            shim("InternetConnectA", "lplpplll", "l"),
            shim("InternetOpenUrlA", "lppllp", "l"),
            shim("HttpQueryInfoA", "llppp", "l"),
            shim("InternetReadFile", "lplp", "l"),
            shim("InternetCloseHandle", "l", "l"),
        ],
    },
    BuiltinDLL {
        file_name: "kernel32.dll",
        shims: &[
            shim("IsBadReadPtr", "pl", "l"),
            shim("IsBadWritePtr", "pl", "l"),
            shim("IsBadCodePtr", "p", "l"),
            shim("GlobalAlloc", "ll", "l"),
            shim("GlobalFree", "l", "l"),
            shim("GlobalFlags", "l", "l"),
            shim("GlobalHandle", "l", "l"),
            shim("GlobalLock", "l", "l"),
            shim("GlobalUnlock", "l", "l"),
            shim("GlobalSize", "l", "l"),
            shim("GlobalReAlloc", "lll", "l"),
            shim("LocalAlloc", "ll", "l"),
            shim("LocalFree", "l", "l"),
            shim("_lopen", "pi", "i"),
            shim("_lclose", "i", "i"),
            shim("_lread", "ipl", "l"),
            shim("_hread", "ipl", "i"),
            shim("_llseek", "ili", "i"),
            shim("SetFilePointer", "llpl", "l"),
            shim("GetFileSize", "lp", "l"),
            shim("GetFileType", "l", "l"),
            shim("CreateDirectoryA", "pp", "l"),
            shim("CreateDirectoryW", "pp", "l"),
            shim("GetCurrentDirectoryA", "lp", "l"),
            shim("GetCurrentDirectoryW", "lp", "l"),
            shim("GetDriveTypeA", "p", "l"),
            shim("GetDriveTypeW", "p", "l"),
            shim("GetFullPathNameA", "plpp", "l"),
            shim("GetFullPathNameW", "plpp", "l"),
            shim("FindFirstFileA", "pp", "l"),
            shim("FindFirstFileW", "pp", "l"),
            shim("FindNextFileA", "lp", "l"),
            shim("FindNextFileW", "lp", "l"),
            shim("FindClose", "l", "l"),
            shim("GetFileAttributesA", "p", "l"),
            shim("GetFileAttributesW", "p", "l"),
            shim("GetLogicalDrives", "", "l"),
            shim("GetSystemDirectoryA", "pl", "l"),
            shim("GetWindowsDirectoryA", "pl", "l"),
            shim("RemoveDirectoryA", "p", "l"),
            shim("RemoveDirectoryW", "p", "l"),
            shim("SetCurrentDirectoryA", "p", "l"),
            shim("SetCurrentDirectoryW", "p", "l"),
            shim("CreateFileA", "pllplll", "l"),
            shim("CreateFileW", "pllplll", "l"),
            shim("CreateEventA", "pllp", "l"),
            shim("SetEvent", "l", "l"),
            shim("ResetEvent", "l", "l"),
            shim("PulseEvent", "l", "l"),
            shim("WaitForSingleObject", "ll", "l"),
            shim("WaitForMultipleObjects", "lpll", "l"),
            shim("CloseHandle", "l", "l"),
            shim("ReadFile", "lplpp", "l"),
            shim("WriteFile", "lplpp", "l"),
            shim("FlushFileBuffers", "l", "l"),
            shim("SetEndOfFile", "l", "l"),
            shim("GetEnvironmentStrings", "", "l"),
            shim("GetEnvironmentStringsW", "", "l"),
            shim("FreeEnvironmentStringsA", "p", "l"),
            shim("FreeEnvironmentStringsW", "p", "l"),
            shim("GetEnvironmentVariableA", "ppl", "l"),
            shim("GetEnvironmentVariableW", "ppl", "l"),
            shim("SetEnvironmentVariableA", "pp", "l"),
            shim("SetEnvironmentVariableW", "pp", "l"),
            shim("GetProcessHeap", "", "l"),
            shim("HeapCreate", "lll", "l"),
            shim("HeapDestroy", "l", "l"),
            shim("HeapAlloc", "lll", "l"),
            shim("HeapReAlloc", "llll", "l"),
            shim("HeapSize", "lll", "l"),
            shim("HeapFree", "lll", "l"),
            shim("HeapValidate", "lll", "l"),
            shim("HeapCompact", "ll", "l"),
            shim("HeapWalk", "lp", "l"),
            shim("VirtualAlloc", "llll", "l"),
            shim("VirtualLock", "ll", "l"),
            shim("VirtualUnlock", "ll", "l"),
            shim("VirtualFree", "lll", "l"),
            shim("VirtualProtect", "lllp", "l"),
            shim("VirtualQuery", "lpl", "l"),
            shim("GetACP", "", "l"),
            shim("GetOEMCP", "", "l"),
            shim("GetCPInfo", "lp", "l"),
            shim("IsValidCodePage", "l", "l"),
            shim("IsDBCSLeadByte", "l", "l"),
            shim("IsDBCSLeadByteEx", "ll", "l"),
            shim("lstrcatA", "pp", "l"),
            shim("lstrcpyA", "pp", "l"),
            shim("lstrcpyW", "pp", "l"),
            shim("lstrcpynA", "ppl", "l"),
            shim("lstrlenA", "p", "l"),
            shim("lstrlenW", "p", "l"),
            shim("GetLocalTime", "p", "v"),
            shim("FileTimeToDosDateTime", "ppp", "l"),
            shim("FileTimeToLocalFileTime", "pp", "l"),
            shim("LocalFileTimeToFileTime", "pp", "l"),
            shim("TlsAlloc", "", "l"),
            shim("TlsFree", "l", "l"),
            shim("TlsGetValue", "l", "l"),
            shim("TlsSetValue", "ll", "l"),
            shim("MulDiv", "iii", "i"),
            shim("InterlockedIncrement", "p", "l"),
            shim("InterlockedDecrement", "p", "l"),
            shim("SetLastError", "l", "v"),
            shim("QueryPerformanceFrequency", "p", "l"),
            shim("QueryPerformanceCounter", "p", "l"),
            shim("GetTickCount", "", "l"),
            shim("GetSystemTimeAsFileTime", "p", "v"),
            shim("GetSystemTime", "p", "v"),
            shim("SystemTimeToFileTime", "pp", "l"),
            shim("FileTimeToSystemTime", "pp", "l"),
            shim("GetLastError", "", "l"),
            shim("GetPrivateProfileIntA", "pplp", "l"),
            shim("GetPrivateProfileIntW", "pplp", "l"),
            shim("GetPrivateProfileStringW", "pppplp", "l"),
            shim("GetProfileIntW", "ppl", "l"),
            shim("GetProfileStringW", "ppppl", "l"),
            shim("WritePrivateProfileStringA", "pppp", "l"),
            shim("WriteProfileStringW", "ppp", "l"),
            shim("GetPrivateProfileStringA", "pppplp", "l"),
        ],
    },
    BuiltinDLL {
        file_name: "user32.dll",
        shims: &[
            shim("SetRect", "pllll", "l"),
            shim("SetRectEmpty", "p", "l"),
            shim("CopyRect", "pp", "l"),
            shim("PtInRect", "pll", "l"),
            shim("IsRectEmpty", "p", "l"),
            shim("InflateRect", "pll", "l"),
            shim("IntersectRect", "ppp", "l"),
            shim("FindWindowA", "pp", "l"),
            shim("GetKeyState", "i", "i"),
            shim("GetAsyncKeyState", "i", "i"),
            shim("keybd_event", "llll", "v"),
        ],
    },
];

/// RGSS tries the exact export and then the ANSI suffix. DLL names are
/// case-insensitive. Only the reviewed 32-bit calling shapes are admitted.
pub fn resolve(library: &str, name: &str, args: &str, result: &str) -> Option<&'static Shim> {
    let library = library.to_ascii_lowercase();
    let dll = DLLS
        .iter()
        .find(|d| d.file_name == library || d.file_name.strip_suffix(".dll") == Some(&library))?;
    let name = if dll.file_name == "kernel32.dll" && name == "GetEnvironmentStringsA" {
        "GetEnvironmentStrings"
    } else {
        name
    };
    let export = dll.shims.iter().find(|s| s.name == name).or_else(|| {
        dll.shims
            .iter()
            .find(|s| s.name.strip_suffix('A') == Some(name))
    })?;
    let result = if result.is_empty() { "v" } else { result };
    if matches!(
        export.name,
        "GetPrivateProfileIntA"
            | "GetPrivateProfileIntW"
            | "GetProfileIntW"
            | "GetPrivateProfileStringA"
            | "GetPrivateProfileStringW"
            | "GetProfileStringW"
            | "WritePrivateProfileStringA"
            | "WriteProfileStringW"
            | "_lopen"
            | "_lclose"
            | "_llseek"
            | "_lread"
            | "_hread"
            | "SetFilePointer"
            | "GetFileSize"
            | "GetFileType"
            | "CreateEventA"
            | "SetEvent"
            | "ResetEvent"
            | "PulseEvent"
            | "WaitForSingleObject"
            | "WaitForMultipleObjects"
            | "ReadFile"
            | "WriteFile"
            | "CreateDirectoryA"
            | "CreateDirectoryW"
            | "GetCurrentDirectoryA"
            | "GetCurrentDirectoryW"
            | "GetDriveTypeA"
            | "GetDriveTypeW"
            | "GetFullPathNameA"
            | "GetFullPathNameW"
            | "FindFirstFileA"
            | "FindFirstFileW"
            | "FindNextFileA"
            | "FindNextFileW"
            | "FindClose"
            | "GetFileAttributesA"
            | "GetFileAttributesW"
            | "GetLogicalDrives"
            | "GetSystemDirectoryA"
            | "GetWindowsDirectoryA"
            | "RemoveDirectoryA"
            | "RemoveDirectoryW"
            | "SetCurrentDirectoryA"
            | "SetCurrentDirectoryW"
            | "CreateFileW"
            | "NtReadFile"
            | "CreateFileA"
            | "CloseHandle"
            | "FlushFileBuffers"
            | "SetEndOfFile"
    ) {
        let integer = |c: u8| matches!(c.to_ascii_lowercase(), b'i' | b'l');
        let args_match = args.len() == export.arguments.len()
            && args
                .bytes()
                .zip(export.arguments.bytes())
                .all(|(a, b)| a.eq_ignore_ascii_case(&b) || integer(a) && integer(b));
        return (args_match && result.len() == 1 && integer(result.as_bytes()[0]))
            .then_some(export);
    }
    let discard_pointer =
        matches!(export.name, "memcpy" | "memset") && result.eq_ignore_ascii_case("v");
    let string_pointer = matches!(
        export.name,
        "lstrcatA" | "lstrcpyA" | "lstrcpyW" | "lstrcpynA"
    ) && (result.eq_ignore_ascii_case("p")
        || result.eq_ignore_ascii_case("v"));
    ((export.arguments.eq_ignore_ascii_case(args)
        || matches!(
            export.name,
            "FreeEnvironmentStringsA" | "FreeEnvironmentStringsW"
        ) && args.eq_ignore_ascii_case("l"))
        && (discard_pointer || string_pointer || export.result.eq_ignore_ascii_case(result)))
    .then_some(export)
}
