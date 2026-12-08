#!/bin/sh
# Regenerate the i386 images and host expectations (clang, ld.lld, llvm-objcopy).
set -eu
cd "$(dirname "$0")"
tmp=$(mktemp -d)
for variant in x87:"-mno-sse -mfpmath=387 -march=i686" sse2:"-msse2 -mfpmath=sse -march=pentium4"; do
  name=${variant%%:*}; flags=${variant#*:}
  clang -target i386-unknown-none-elf -O2 -ffreestanding -fno-stack-protector -fno-pic -fno-math-errno $flags -c suite.c -o "$tmp/$name.o"
  ld.lld -m elf_i386 --image-base=0x10000 -Ttext=0x10000 -e 0 --no-dynamic-linker -static "$tmp/$name.o" -o "$tmp/$name.elf"
  llvm-objcopy -O binary "$tmp/$name.elf" "$name.bin"
  llvm-nm "$tmp/$name.elf" | awk '$3 ~ /^t_/ {print $3, $1}' | sort > "$name.sym"
done
clang -O0 host_main.c -o "$tmp/host" && "$tmp/host" > expected.txt
rm -rf "$tmp"
