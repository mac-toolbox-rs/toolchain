#!/bin/sh
# Builds the host agent: agent.bin (MacBinary), a file of type INIT with the 68k code resource
# INIT 128 and the PowerPC code fragment PPCA 128. Needs a rustc that has core for
# m68k-apple-macos and powerpc-apple-macos9, clang-retro's clang (for driver.S and the SDK's
# linkers) and the Mac SDK:
#   RUSTC=.../rustc CLANG=.../clang MAC_SDK=.../clang-retro-mac-sdk sh build.sh [OUTPUT-FOLDER]
# pef-ld is taken from beside CLANG. The file is the same on every host: its dates (the
# MacBinary header's and the PEF container's) are SOURCE_DATE_EPOCH, 0 when it is not set, and
# rustc is given no path of this machine to keep.
# The toolchain builds it with scripts/build-agent.sh.
#
# The agent (src/) is compiled as a library to one object per processor and linked with no
# core library: what it uses of core is inlined. A panic or a check that might fail would leave
# a reference to core in the object, and the link stops at that undefined symbol.
set -e
here=$(cd "$(dirname "$0")" && pwd)
projects=$(cd "$here/../.." && pwd)
MAC_SDK=${MAC_SDK:-$projects/clang-retro-mac-sdk}
CLANG=${CLANG:-$projects/clang-retro-llvm/build/bin/clang}
RUSTC=${RUSTC:-$projects/rust-lang-rust/build/host/stage1/bin/rustc}
out=${1:-$here/out}
mkdir -p "$out"
export CLANG
SOURCE_DATE_EPOCH=${SOURCE_DATE_EPOCH:-0}
export SOURCE_DATE_EPOCH
bin=$(dirname "$CLANG")
work=$(mktemp -d "${TMPDIR:-/tmp}/agent.XXXXXX")
trap 'rm -rf "$work"' EXIT
# opt-level z: the smallest code (s is 15% bigger here). The 68k code resource has no A5 world:
# its code reaches its data and its functions PC-relative, so that the image needs no relocation
# (code-model small: 16-bit displacements, the image being far under 32 KB; relocation-model pic:
# calls are jsr (d16,pc) and jump tables hold offsets, not 6-byte absolute jsr and pointers for
# the start code to relocate; direct-access-external-data: driver.S's symbols are in the same
# image, reached PC-relative too, with no GOT). PowerPC: one csect for the code, as clang makes
# it (a csect per function is aligned to 32 bytes). 68k asm! and the -Z options need
# RUSTC_BOOTSTRAP on a stable or beta rustc.
rust() {
  RUSTC_BOOTSTRAP=1 "$RUSTC" --edition 2024 --crate-type lib --crate-name agent --emit obj \
    -C opt-level=z -C panic=abort -C codegen-units=1 -C debuginfo=0 -C metadata=agent \
    --remap-path-prefix "$here=agent" -D warnings "$@" "$here/src/lib.rs"
}
rust --target m68k-apple-macos -C code-model=small -C relocation-model=pic \
  -Z direct-access-external-data=yes -o "$work/m68k.o"
rust --target powerpc-apple-macos9 -Z function-sections=no -o "$work/ppc.o"
# The 68k half: the loader, the driver and the agent.
PATH=$bin:$PATH python3 "$MAC_SDK/tools/macapp.py" --cpu 68k --no-libc --no-runtime \
  --code-resource INIT,128 --type INIT --creator RDbg --name "Rust Host Agent" \
  -o "$work/m68k.bin" -- -Wall -Werror "$work/m68k.o" "$here/driver.S"
# The PowerPC half: the agent alone, a code fragment whose main symbol is agent_control.
"$bin/pef-ld" -o "$work/ppc.bin" --pef "$work/ppc.pef" --name agent \
  --entry agent_control --imports "$MAC_SDK/tools/link/imports.json" "$work/ppc.o"
python3 "$here/pack.py" "$work/m68k.bin" "$work/ppc.pef" "$out/agent.bin" "$MAC_SDK"
ls -l "$out/agent.bin"
