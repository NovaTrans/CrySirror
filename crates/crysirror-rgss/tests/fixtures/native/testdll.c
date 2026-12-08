// SPDX-License-Identifier: MPL-2.0
// Game-DLL fixture for the RGSS guest loader (win32_native_probe.rb):
// exports, a game-DLL import, KERNEL32 imports, an unresolved import,
// implicit TLS with a TLS callback, DllMain notifications and __try.
#define TLS_ATTACH 1
typedef void(__stdcall *TlsCallback)(void *, unsigned long, void *);

__declspec(dllimport) int __stdcall dep_mul(int, int);
__declspec(dllimport) int __stdcall lstrlenA(const char *);
__declspec(dllimport) int __stdcall CrySirrorMissingExport(void);
__declspec(dllimport) void *__stdcall CreateThread(void *, unsigned long, unsigned long(__stdcall *)(void *), void *,
                                                   unsigned long, unsigned long *);
__declspec(dllimport) unsigned long __stdcall WaitForSingleObject(void *, unsigned long);
__declspec(dllimport) int __stdcall CloseHandle(void *);

// Implicit TLS without a CRT: the directory lld-link publishes as `_tls_used`.
unsigned long _tls_index;
// TEB.ThreadLocalStoragePointer offset, normally from the CRT's tlssup.
__asm__(".globl __tls_array\n.set __tls_array, 44");
#pragma section(".tls", read, write)
#pragma section(".tls$ZZZ", read, write)
__declspec(allocate(".tls")) char _tls_start = 0;
__declspec(allocate(".tls$ZZZ")) char _tls_end = 0;
#pragma section(".CRT$XLA", read)
#pragma section(".CRT$XLB", read)
#pragma section(".CRT$XLZ", read)
static void __stdcall tls_callback(void *, unsigned long, void *);
__declspec(allocate(".CRT$XLA")) TlsCallback __xl_a = 0;
__declspec(allocate(".CRT$XLB")) TlsCallback __xl_b = tls_callback;
__declspec(allocate(".CRT$XLZ")) TlsCallback __xl_z = 0;
const struct {
  void *start, *end, *index, *callbacks;
  unsigned long zero_fill, characteristics;
} _tls_used = {&_tls_start, &_tls_end, &_tls_index, &__xl_a + 1, 0, 0};

__declspec(thread) int tls_counter = 40;
static int process_attach, thread_attach, thread_detach, tls_attach;

static void __stdcall tls_callback(void *module, unsigned long reason, void *reserved) {
  (void)module; (void)reserved;
  if (reason == TLS_ATTACH) tls_attach++;
}

int __stdcall DllEntry(void *module, unsigned reason, void *reserved) {
  (void)module; (void)reserved;
  if (reason == 1) process_attach++;
  if (reason == 2) thread_attach++;
  if (reason == 3) thread_detach++;
  return 1;
}

__declspec(dllexport) int __stdcall add(int a, int b) { return a + b; }
__declspec(dllexport) int __stdcall counts(void) {
  return process_attach | tls_attach << 4 | thread_attach << 8 | thread_detach << 12;
}
__declspec(dllexport) int __stdcall fill(char *buf, int n) {
  for (int i = 0; i < n; i++) buf[i] = (char)('a' + i);
  return n;
}
__declspec(dllexport) int __stdcall mul(int a, int b) { return dep_mul(a, b); }
__declspec(dllexport) int __stdcall length(const char *s) { return lstrlenA(s); }
__declspec(dllexport) int __stdcall tls_next(void) { return ++tls_counter; }
__declspec(dllexport) int __stdcall missing(void) { return CrySirrorMissingExport(); }

// The fault is raised in a callee: clang models __try around calls.
__declspec(noinline) static void poke(volatile int *p) { *p = 1; }
__declspec(dllexport) int __stdcall seh(int fault) {
  __try {
    if (fault) poke(0);
    return 1;
  } __except (1) {
    return 2;
  }
}

static unsigned long __stdcall worker(void *p) {
  *(int *)p = tls_counter; // the new thread's own TLS block (initial 40)
  return 7;
}
__declspec(dllexport) int __stdcall thread_tls(void) {
  int seen = 0;
  void *h = CreateThread(0, 0, worker, &seen, 0, 0);
  if (!h) return -1;
  WaitForSingleObject(h, 0xffffffff);
  CloseHandle(h);
  return seen;
}
