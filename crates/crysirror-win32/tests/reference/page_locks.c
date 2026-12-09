/* SPDX-License-Identifier: MPL-2.0 */
#include <windows.h>
#include <stdio.h>
#include <string.h>
#define CHECK(expr) do { if (!(expr)) { fprintf(stderr, "line %d: %s error=%lu\n", __LINE__, #expr, GetLastError()); return 1; } } while (0)
_Static_assert(sizeof(void *) == 4, "requires x86 ABI");

int main(void) {
    BYTE *p = VirtualAlloc(NULL, 12288, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE);
    CHECK(p);
    memcpy(p + 4095, "AB", 2);
    CHECK(VirtualLock(p + 4095, 2));
    CHECK(VirtualLock(p, 4096));
    CHECK(!memcmp(p + 4095, "AB", 2));
    memcpy(p + 4095, "CD", 2);
    CHECK(VirtualUnlock(p + 4096, 1));
    CHECK(VirtualUnlock(p, 1));
    CHECK(!memcmp(p + 4095, "CD", 2));
    SetLastError(0xface);
    BOOL repeated = VirtualUnlock(p, 1);
    DWORD error = GetLastError();
    printf("unlock unpinned: result=%d error=%lu (Win32 expects 0/158)\n", repeated, error);
    CHECK(VirtualLock(p, 4));
    CHECK(VirtualFree(p, 4096, MEM_DECOMMIT));
    CHECK(VirtualAlloc(p, 4096, MEM_COMMIT, PAGE_READWRITE) == p);
    CHECK(p[4095] == 0 && p[4096] == 'D');
    CHECK(VirtualFree(p, 0, MEM_RELEASE));
    return repeated || error != ERROR_NOT_LOCKED ? 2 : 0;
}
