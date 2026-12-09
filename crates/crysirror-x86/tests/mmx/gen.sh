#!/bin/sh
# Regenerate vectors.txt from real MMX execution (x86_64 host, or Rosetta 2).
set -eu
cd "$(dirname "$0")"
tmp=$(mktemp -d)
clang -target x86_64-apple-macos11 -O1 -mmmx -msse gen.c -o "$tmp/gen"
arch -x86_64 "$tmp/gen" > vectors.txt
rm -rf "$tmp"
