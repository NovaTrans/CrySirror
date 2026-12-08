/* SPDX-License-Identifier: MPL-2.0 */
/* Native i686 checks shared by the RGSS string and path fixture. */
#include <windows.h>
#include <shlwapi.h>
#include <stdio.h>
#include <string.h>

_Static_assert(sizeof(void *) == 4 && sizeof(WCHAR) == 2, "requires Win32 x86");
#define CHECK(expr) do { if (!(expr)) { fprintf(stderr, "line %d: %s, error %lu\n", __LINE__, #expr, GetLastError()); return 1; } } while (0)

int main(void) {
    char buf[64] = "Q:\\Art";
    CHECK(lstrcatA(buf, "\\menu") == buf && !strcmp(buf, "Q:\\Art\\menu"));
    CHECK(PathRemoveFileSpecA(buf) && !strcmp(buf, "Q:\\Art"));
    CHECK(PathRemoveFileSpecA(buf) && !strcmp(buf, "Q:\\"));
    CHECK(!PathRemoveFileSpecA(buf) && !strcmp(buf, "Q:\\"));
    CHECK(lstrcpyA(buf, "a\x82\xa0") == buf && !memcmp(buf, "a\x82\xa0", 4));
    CHECK(lstrcpynA(buf, "abcdef", 3) == buf && !strcmp(buf, "ab"));
    CHECK(lstrcpynA(buf, "abcdef", 0) == buf && !strcmp(buf, "ab"));
    CHECK(lstrcpynA(buf, "abcdef", -1) == buf && !strcmp(buf, "abcdef"));
    CHECK(lstrcpynA(buf, NULL, 1) == buf && buf[0] == '\0');
    WCHAR wbuf[8], src[] = {0x3042, 0xd800, 0, 0x7777};
    CHECK(lstrcpyW(wbuf, src) == wbuf && !memcmp(wbuf, src, 6));
    SetLastError(111);
    CHECK(!lstrcpyA(buf, NULL) && GetLastError() == ERROR_INVALID_PARAMETER);
    puts("Win32 string and shell path checks passed");
    return 0;
}
