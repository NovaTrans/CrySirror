#!/bin/sh
# Regenerate dep.dll, res.dll, testdll.dll, dx.dll and ui.dll (clang, lld-link, llvm-dlltool,
# llvm-rc; no SDK).
set -eu
cd "$(dirname "$0")"
tmp=$(mktemp -d)
cc="clang -target i686-pc-windows-msvc -O1 -fno-stack-protector -fms-extensions -c"
for d in kernel32 msvcrt dep-import; do llvm-dlltool -m i386 -k -d $d.def -l "$tmp/$d.lib"; done
$cc dep.c -o "$tmp/dep.obj"
lld-link /dll /nodefaultlib /entry:DllEntry /out:dep.dll /def:dep.def /base:0x10000000 "$tmp/dep.obj"
llvm-rc /fo "$tmp/testdll.res" testdll.rc
llvm-rc /fo "$tmp/res.res" res.rc
$cc res.c -o "$tmp/res.obj"
lld-link /dll /nodefaultlib /noentry /out:res.dll /export:res_value=_res_value@0 /base:0x10000000 "$tmp/res.obj" "$tmp/res.res"
$cc testdll.c -o "$tmp/testdll.obj"
$cc -fexceptions -fcxx-exceptions cxx.cpp -o "$tmp/cxx.obj"
lld-link /dll /nodefaultlib /entry:DllEntry /out:testdll.dll /def:testdll.def /base:0x10000000 \
  "$tmp/testdll.obj" "$tmp/cxx.obj" "$tmp/testdll.res" "$tmp/kernel32.lib" "$tmp/msvcrt.lib" "$tmp/dep-import.lib"
for d in ddraw dsound kernel32-dx; do llvm-dlltool -m i386 -k -d $d.def -l "$tmp/$d.lib"; done
$cc -fno-builtin dx.c -o "$tmp/dx.obj"
lld-link /dll /nodefaultlib /entry:DllEntry /out:dx.dll /def:dx.def /base:0x10000000 \
  "$tmp/dx.obj" "$tmp/ddraw.lib" "$tmp/dsound.lib" "$tmp/kernel32-dx.lib"
for d in user32-ui dinput8 dinput ole32 kernel32-ui; do llvm-dlltool -m i386 -k -d $d.def -l "$tmp/$d.lib"; done
$cc -fno-builtin ui.c -o "$tmp/ui.obj"
lld-link /dll /nodefaultlib /entry:DllEntry /out:ui.dll /def:ui.def /base:0x10000000 \
  "$tmp/ui.obj" "$tmp/user32-ui.lib" "$tmp/dinput8.lib" "$tmp/dinput.lib" "$tmp/ole32.lib" "$tmp/kernel32-ui.lib"
rm -rf "$tmp" ui.lib ui.exp testdll.lib dep.lib res.lib dx.lib testdll.exp dep.exp res.exp dx.exp
