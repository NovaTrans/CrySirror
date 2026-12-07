/* SPDX-License-Identifier: MPL-2.0 */
/* Native Win32 comparison for the heap/handle player probe. */
#include <windows.h>
#include <stddef.h>
#include <stdio.h>
#include <string.h>

_Static_assert(sizeof(void *) == 4, "requires x86 ABI");
_Static_assert(sizeof(PROCESS_HEAP_ENTRY) == 28, "x86 heap entry ABI");
_Static_assert(offsetof(PROCESS_HEAP_ENTRY, wFlags) == 10, "flags offset");
#define CHECK(expr) do { if (!(expr)) { fprintf(stderr, "line %d: %s, error %lu\n", __LINE__, #expr, GetLastError()); return 1; } } while (0)

int main(void) {
    HANDLE heap = HeapCreate(0, 4096, 16384);
    CHECK(heap && heap != GetProcessHeap());
    char *p = HeapAlloc(heap, HEAP_ZERO_MEMORY, 13);
    CHECK(p && !memcmp(p, (char[13]){0}, 13));
    memcpy(p, "abcdefghijklm", 13);
    CHECK(HeapSize(heap, 0, p) >= 13 && HeapValidate(heap, 0, p));
    CHECK(!HeapReAlloc(heap, HEAP_REALLOC_IN_PLACE_ONLY, p, 32000));
    CHECK(!memcmp(p, "abcdefghijklm", 13));
    PROCESS_HEAP_ENTRY entry = {0};
    BOOL found = FALSE;
    while (HeapWalk(heap, &entry)) {
        if (entry.lpData == p && (entry.wFlags & PROCESS_HEAP_ENTRY_BUSY)) found = TRUE;
    }
    CHECK(GetLastError() == ERROR_NO_MORE_ITEMS && found);
    CHECK(HeapFree(heap, 0, p) && HeapDestroy(heap));

    HGLOBAL h = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, 16);
    CHECK(h && GlobalSize(h) >= 16);
    p = GlobalLock(h);
    CHECK(p && GlobalLock(h) == p && GlobalHandle(p) == h);
    CHECK(!memcmp(p, (char[16]){0}, 16) && (GlobalFlags(h) & GMEM_LOCKCOUNT) == 2);
    memcpy(p, "abcdefghijklmnop", 16);
    CHECK(GlobalUnlock(h));
    SetLastError(12345);
    CHECK(!GlobalUnlock(h) && !GetLastError());
    CHECK(!GlobalUnlock(h) && GetLastError() == ERROR_NOT_LOCKED);
    CHECK(GlobalReAlloc(h, 100000, GMEM_MOVEABLE | GMEM_ZEROINIT) == h);
    p = GlobalLock(h);
    CHECK(p && !memcmp(p, "abcdefghijklmnop", 16) && p[99999] == 0);
    CHECK(!GlobalUnlock(h) && !GetLastError());
    CHECK(GlobalReAlloc(h, 0, GMEM_MOVEABLE) == h);
    CHECK((GlobalFlags(h) & GMEM_DISCARDED) && !GlobalSize(h));
    CHECK(!GlobalLock(h) && GetLastError() == ERROR_DISCARDED);
    CHECK(!GlobalFree(h));
    HLOCAL l = LocalAlloc(LPTR, 31);
    CHECK(l && !memcmp(l, (char[31]){0}, 31) && !LocalFree(l));
    puts("heap and handle reference passed");
    return 0;
}
