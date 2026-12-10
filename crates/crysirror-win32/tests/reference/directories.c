/* SPDX-License-Identifier: MPL-2.0 */
#include <stdio.h>
#include <string.h>
#include <windows.h>
#define REQUIRE(x)                                                             \
  do {                                                                         \
    if (!(x)) {                                                                \
      printf("line %d failed, last error %lu\n", __LINE__, GetLastError());    \
      return 1;                                                                \
    }                                                                          \
  } while (0)
#ifdef WINE_PATH_CASES
struct path_case {
  const char *input, *expected, *part, *alt, *altpart;
};
static const struct path_case cases[] = {
#include "directories-cases.inc"
};
static int test_path_table(void) {
  char path[MAX_PATH], *part;
  WCHAR src[MAX_PATH], wide[MAX_PATH], *wpart;
  REQUIRE(SetCurrentDirectoryA("C:\\windows"));
  for (unsigned i = 0; i < sizeof(cases) / sizeof(cases[0]); ++i) {
    const struct path_case *c = &cases[i];
    REQUIRE(GetFullPathNameA(c->input, MAX_PATH, path, &part));
    int alt = strcmp(path, c->expected) != 0;
    if (alt && (!c->alt || strcmp(path, c->alt))) {
      printf("A %s => %s expected %s\n", c->input, path, c->expected);
      return 1;
    }
    const char *tail = alt ? c->altpart : c->part;
    REQUIRE(tail ? part && part == path + strlen(path) - strlen(tail) &&
                       !strcmp(part, tail)
                 : !part);
    REQUIRE(MultiByteToWideChar(CP_ACP, 0, c->input, -1, src, MAX_PATH));
    REQUIRE(GetFullPathNameW(src, MAX_PATH, wide, &wpart));
    REQUIRE(
        WideCharToMultiByte(CP_ACP, 0, wide, -1, path, MAX_PATH, NULL, NULL));
    alt = strcmp(path, c->expected) != 0;
    if (alt && (!c->alt || strcmp(path, c->alt))) {
      printf("W %s => %s expected %s\n", c->input, path, c->expected);
      return 1;
    }
    tail = alt ? c->altpart : c->part;
    REQUIRE(tail ? wpart == wide + strlen(path) - strlen(tail) : !wpart);
  }
  printf("%u A/W full path and filepart rows passed\n",
         (unsigned)(sizeof(cases) / sizeof(cases[0])));
  return 0;
}
#endif
int main(void) {
#ifdef WINE_PATH_CASES
  REQUIRE(test_path_table() == 0);
#endif
  char dir[MAX_PATH], tmp[MAX_PATH], cwd[MAX_PATH], output[MAX_PATH], *part;
  WCHAR wide[MAX_PATH], *wpart;
  DWORD n;
  REQUIRE(SetCurrentDirectoryA("C:\\windows"));
  REQUIRE(GetACP() == 932);
  REQUIRE(GetFullPathNameA("\x95\x5c\\\x95\x5c", MAX_PATH, output, &part) ==
          16);
  REQUIRE(part == output + 14 && (unsigned char)part[0] == 0x95 &&
          part[1] == 0x5c);
  REQUIRE(GetTempPathA(sizeof(tmp), tmp));
  REQUIRE(GetTempFileNameA(tmp, "cry", 0, dir));
  REQUIRE(DeleteFileA(dir) && CreateDirectoryA(dir, NULL) &&
          SetCurrentDirectoryA(dir));
  REQUIRE(CreateDirectoryW(L"child", NULL) && SetCurrentDirectoryW(L"child"));
  n = GetCurrentDirectoryA(sizeof(cwd), cwd);
  REQUIRE(n && GetCurrentDirectoryA(0, NULL) == n + 1);
  REQUIRE(GetCurrentDirectoryW(MAX_PATH, wide) == n);
  REQUIRE(!CreateDirectoryA(".", NULL) &&
          GetLastError() == ERROR_ALREADY_EXISTS);
  REQUIRE(!RemoveDirectoryA("."));
  printf("remove cwd error=%lu\n", GetLastError());
  REQUIRE(GetFullPathNameA("..\\child\\result.bin", sizeof(output), output,
                           &part) == n + 11);
  REQUIRE(part && !strcmp(part, "result.bin") && part - output == (int)n + 1);
  REQUIRE(GetFullPathNameW(L".\\result.bin", MAX_PATH, wide, &wpart) ==
              n + 11 &&
          wpart - wide == (int)n + 1);
  printf("drive types NULL=%u empty=%u dot=%u Crel=%u root=%u missing=%u "
         "existing=%u\n",
         GetDriveTypeA(NULL), GetDriveTypeA(""), GetDriveTypeW(L"."),
         GetDriveTypeA("C:"), GetDriveTypeW(L"C:\\"),
         GetDriveTypeA("C:\\nonexistent-cry"), GetDriveTypeA(cwd));
  REQUIRE(GetLogicalDrives() & 4);
  REQUIRE(GetWindowsDirectoryA(output, sizeof(output)) &&
          GetSystemDirectoryA(output, sizeof(output)));
  REQUIRE(!SetCurrentDirectoryW(L"missing"));
  printf("set missing error=%lu\n", GetLastError());
  HANDLE f = CreateFileA("state.txt", GENERIC_WRITE, 0, NULL, CREATE_NEW,
                         FILE_ATTRIBUTE_NORMAL, NULL);
  REQUIRE(f != INVALID_HANDLE_VALUE && CloseHandle(f));
  printf("drive file=%u childdot=%u parent=%u missingroot=%u\n",
         GetDriveTypeA("state.txt"), GetDriveTypeA("./"), GetDriveTypeA(".."),
         GetDriveTypeA("Q:\\"));
  REQUIRE(!SetCurrentDirectoryA("state.txt"));
  printf("set file error=%lu\n", GetLastError());
  REQUIRE(!SetCurrentDirectoryA("missing\\nested"));
  printf("set missing parent error=%lu\n", GetLastError());
  REQUIRE(!RemoveDirectoryA("absent"));
  printf("remove absent error=%lu\n", GetLastError());
  REQUIRE(!RemoveDirectoryA("state.txt"));
  printf("remove file error=%lu\n", GetLastError());
  part = (char *)1;
  strcpy(output, "@@@");
  n = GetFullPathNameA("state.txt", 2, output, &part);
  printf("short full A ret=%lu out=%d part=%d\n", n, (int)output[0],
         part == (char *)1);
  wpart = (WCHAR *)1;
  wide[0] = '@';
  n = GetFullPathNameW(L"state.txt", 2, wide, &wpart);
  printf("short full W ret=%lu out=%d part=%d\n", n, (int)wide[0],
         wpart == (WCHAR *)1);
  REQUIRE(SetCurrentDirectoryA("..") && !RemoveDirectoryW(L"child") &&
          GetLastError() == ERROR_DIR_NOT_EMPTY);
  REQUIRE(DeleteFileA("child\\state.txt") && RemoveDirectoryW(L"child"));
  REQUIRE(SetCurrentDirectoryA(tmp) && RemoveDirectoryA(dir));
  puts("directories reference passed");
  return 0;
}
