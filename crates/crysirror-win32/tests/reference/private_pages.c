/* SPDX-License-Identifier: MPL-2.0 */
/* i686 native reference for the RGSS private-page and CRT probe. */
#include <windows.h>
#include <stddef.h>
#include <stdio.h>
#include <string.h>

_Static_assert(sizeof(void *) == 4, "requires x86 ABI");
_Static_assert(sizeof(MEMORY_BASIC_INFORMATION) == 28, "x86 MBI");
_Static_assert(offsetof(MEMORY_BASIC_INFORMATION, RegionSize) == 12, "region offset");
#define CHECK(expr) do { if (!(expr)) { fprintf(stderr, "line %d: %s, error %lu\n", __LINE__, #expr, GetLastError()); return 1; } } while (0)

int main(void) {
    MEMORY_BASIC_INFORMATION info;
    DWORD old = 0xabcdef;
    unsigned char *p = VirtualAlloc(NULL, 0xfffc, MEM_RESERVE, PAGE_NOACCESS);
    CHECK(p && !((UINT_PTR)p & 0xffff));
    CHECK(VirtualQuery(p, &info, sizeof(info)) == 28);
    CHECK(info.BaseAddress == p && info.AllocationBase == p && info.RegionSize == 65536);
    CHECK(info.State == MEM_RESERVE && info.AllocationProtect == PAGE_NOACCESS && info.Type == MEM_PRIVATE);
    CHECK(!VirtualProtect(p, 2, PAGE_READWRITE, &old) && GetLastError() == ERROR_INVALID_ADDRESS);
    CHECK(VirtualAlloc(p + 4095, 2, MEM_COMMIT, PAGE_READWRITE) == p);
    CHECK(VirtualQuery(p, &info, sizeof(info)) == 28 && info.RegionSize == 8192);
    LPCSTR libraries[] = {"ucrtbase.dll", "vcruntime140.dll"};
    for (unsigned i = 0; i < 2; ++i) {
        HMODULE dll = LoadLibraryA(libraries[i]);
        CHECK(dll);
        void *(__cdecl *copy)(void *, const void *, size_t);
        void *(__cdecl *fill)(void *, int, size_t);
        FARPROC symbol = GetProcAddress(dll, "memcpy");
        memcpy(&copy, &symbol, sizeof(copy));
        symbol = GetProcAddress(dll, "memset");
        memcpy(&fill, &symbol, sizeof(fill));
        CHECK(copy && fill);
        CHECK(fill(p, 0x155, 8192) == p);
        CHECK(copy(p + 4095, "\x80\xfe\0Z", 4) == p + 4095);
        CHECK(p[4094] == 0x55 && p[4095] == 0x80 && p[4096] == 0xfe && p[4098] == 'Z');
        if (i == 0) {
            size_t (__cdecl *length)(const char *);
            symbol = GetProcAddress(dll, "strlen");
            memcpy(&length, &symbol, sizeof(length));
            CHECK(length && length((const char *)p) == 4097);
        } else {
            int (__cdecl *compare)(const void *, const void *, size_t);
            symbol = GetProcAddress(dll, "memcmp");
            memcpy(&compare, &symbol, sizeof(compare));
            CHECK(compare && compare(p+4095, "\x7f", 1) > 0);
        }
        FreeLibrary(dll);
    }
    CHECK(VirtualProtect(p+4096, 1, PAGE_READONLY, &old) && old == PAGE_READWRITE);
    CHECK(IsBadWritePtr(p+4095, 2) && !IsBadReadPtr(p+4095, 2) && IsBadCodePtr(NULL));
    CHECK(!VirtualProtect(p, 3*4096, PAGE_READWRITE, &old));
    CHECK(VirtualQuery(p+4096, &info, sizeof(info)) == 28 && info.Protect == PAGE_READONLY);
    CHECK(VirtualFree(p+4095, 2, MEM_DECOMMIT));
    CHECK(VirtualAlloc(p, 8192, MEM_COMMIT, PAGE_READWRITE) == p);
    CHECK(p[4095] == 0 && p[4096] == 0);
    CHECK(VirtualFree(p, 0, MEM_RELEASE));
    puts("private pages and CRT reference passed");
    return 0;
}
