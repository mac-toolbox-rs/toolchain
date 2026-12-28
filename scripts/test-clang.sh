#!/bin/sh
# Check a clang download: each program starts, and C code for both CPUs compiles and goes into an archive.
#
#   test-clang.sh DIR       DIR: the unpacked clang-classic-mac-nightly-<host>
set -eu
d=$(cd "$1" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
grep -q '^SDK_REV=[0-9a-f]\{40\}$' "$d/sources.env"
"$d/bin/clang" --version
"$d/bin/pef-ld" --version
"$d/bin/code-ld" --version
cat > "$work/a.c" <<'C'
#include <stddef.h>
#include <stdint.h>
uint32_t sum(const uint8_t *p, size_t n) { uint32_t s = 0; while (n--) s += *p++; return s; }
C
cat > "$work/b.cpp" <<'C'
template <class T> T twice(T x) { return x + x; }
int both(int x) { return twice(x); }
C
for t in powerpc-apple-macos9 m68k-apple-macos; do
    "$d/bin/clang" --target=$t -O2 -ffreestanding -Wall -Werror -c "$work/a.c" -o "$work/a.o"
    "$d/bin/clang++" --target=$t -O2 -ffreestanding -nostdinc++ -Wall -Werror -c "$work/b.cpp" -o "$work/b.o"
    rm -f "$work/x.a"
    "$d/bin/llvm-ar" rcs "$work/x.a" "$work/a.o" "$work/b.o"
    "$d/bin/llvm-ranlib" "$work/x.a"
    "$d/bin/llvm-nm" "$work/x.a" | grep -q sum
    "$d/bin/llvm-nm" "$work/x.a" | grep -q both
    echo "$t: ok"
done
