// SPDX-License-Identifier: MPL-2.0
// res.dll has resources and one export, and no entry point.
__declspec(dllexport) int __stdcall res_value(void) { return 9; }
