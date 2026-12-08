// SPDX-License-Identifier: MPL-2.0
// Dependency of testdll.dll: loaded through testdll's import table.
int __stdcall dep_mul(int a, int b) { return a * b; }

int __stdcall DllEntry(void *module, unsigned reason, void *reserved) {
  (void)module; (void)reason; (void)reserved;
  return 1;
}
