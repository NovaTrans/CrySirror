// SPDX-License-Identifier: MPL-2.0
// C++ exception handling through __CxxFrameHandler3 / _CxxThrowException.
// The RTTI type descriptors point at type_info's vftable; without a CRT a
// local object stands in (only its identity is used).
__asm__(".section .rdata,\"dr\"\n.globl \"??_7type_info@@6B@\"\n\"??_7type_info@@6B@\":\n.long 0\n.text");
struct Error {
  int code;
};
extern "C" __declspec(dllexport) int __stdcall cxx(int x) {
  try {
    if (x) throw Error{x * 3};
    return 0;
  } catch (const Error &e) {
    return e.code + 1;
  }
}
