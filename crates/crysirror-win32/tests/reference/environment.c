/* SPDX-License-Identifier: MPL-2.0 */
/* Build as i686 and run with the Japanese Windows profile for the CP932 case. */
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <string.h>
#include <wchar.h>
#include <assert.h>
#include <stdio.h>

int main(void) {
    const WCHAR key[] = L"CRYSIRROR_ENV_REFERENCE";
    const WCHAR japanese[] = {0x5024, 0};
    WCHAR buffer[4] = L"XYZ";
    char ansi[4] = "XYZ";
    assert(SetEnvironmentVariableW(key, japanese));
    assert(GetEnvironmentVariableW(key, NULL, 0) == 2);
    assert(GetEnvironmentVariableW(key, buffer, 2) == 1);
    assert(!wcscmp(buffer, japanese));
    printf("reference ACP=%u\n", GetACP());
    if (GetACP() == 932) {
        assert(GetEnvironmentVariableA("CRYSIRROR_ENV_REFERENCE", ansi, 3) == 2);
        assert(!memcmp(ansi, "\x92\x6c\0", 3));
    }
    assert(SetEnvironmentVariableA("CRYSIRROR_ENV_ANSI", "old"));
    LPCH ansi_snapshot = GetEnvironmentStringsA();
    assert(ansi_snapshot);
    assert(SetEnvironmentVariableA("CRYSIRROR_ENV_ANSI", "updated"));
    int ansi_found = 0;
    for (LPCCH it = ansi_snapshot; *it; it += strlen(it) + 1)
        if (!strcmp(it, "CRYSIRROR_ENV_ANSI=old")) ansi_found = 1;
    assert(ansi_found && FreeEnvironmentStringsA(ansi_snapshot));
    assert(SetEnvironmentVariableA("CRYSIRROR_ENV_ANSI", NULL));
    LPWCH snapshot = GetEnvironmentStringsW();
    assert(snapshot);
    assert(SetEnvironmentVariableW(key, L"new"));
    int found = 0;
    for (LPCWCH it = snapshot; *it; it += wcslen(it) + 1)
        if (!wcscmp(it, L"CRYSIRROR_ENV_REFERENCE=\x5024")) found = 1;
    assert(found);
    assert(FreeEnvironmentStringsW(snapshot));
    assert(SetEnvironmentVariableW(key, NULL));
    assert(!GetEnvironmentVariableW(key, buffer, 4));
    assert(GetLastError() == ERROR_ENVVAR_NOT_FOUND);
    HMODULE crt = LoadLibraryW(L"ucrtbase.dll");
    assert(crt);
    typedef char ***(__cdecl *cell_fn)(void);
    typedef char **(__cdecl *initial_fn)(void);
    typedef int (__cdecl *init_fn)(void);
    union { FARPROC raw; cell_fn cell; initial_fn initial; init_fn init; } fn;
    fn.raw = GetProcAddress(crt, "__p__environ");
    assert(fn.raw);
    char ***cell = fn.cell();
    fn.raw = GetProcAddress(crt, "_get_initial_narrow_environment");
    assert(fn.raw);
    char **initial = fn.initial();
    assert(cell && *cell && initial == *cell);
    for (char **p = initial; *p; ++p) assert(**p != '=');
    assert(SetEnvironmentVariableA("CRYSIRROR_AFTER_UCRT_ATTACH", "changed"));
    fn.raw = GetProcAddress(crt, "_initialize_narrow_environment");
    assert(fn.raw && !fn.init() && *cell == initial);
    assert(FreeLibrary(crt));
    return 0;
}
