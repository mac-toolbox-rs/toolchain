#!/bin/sh
# Builds the host agent: agent.bin (MacBinary), a file of type INIT with the 68k code resource
# INIT 128 and the PowerPC code fragment PPCA 128. Needs clang-retro's clang and the Mac SDK:
#   CLANG=.../clang MAC_SDK=.../clang-retro-mac-sdk sh build.sh [OUTPUT-FOLDER]
# pef-ld is taken from beside CLANG. The file is the same on every host: its dates (the
# MacBinary header's and the PEF container's) are SOURCE_DATE_EPOCH, 0 when it is not set.
# The toolchain builds it with scripts/build-agent.sh.
set -e
here=$(cd "$(dirname "$0")" && pwd)
projects=$(cd "$here/../.." && pwd)
MAC_SDK=${MAC_SDK:-$projects/clang-retro-mac-sdk}
CLANG=${CLANG:-$projects/clang-retro-llvm/build/bin/clang}
out=${1:-$here/out}
mkdir -p "$out"
export CLANG
SOURCE_DATE_EPOCH=${SOURCE_DATE_EPOCH:-0}
export SOURCE_DATE_EPOCH
bin=$(dirname "$CLANG")
work=$(mktemp -d "${TMPDIR:-/tmp}/agent.XXXXXX")
trap 'rm -rf "$work"' EXIT
# The 68k half: the loader, the driver and the agent.
PATH=$bin:$PATH python3 "$MAC_SDK/tools/macapp.py" --cpu 68k --no-libc --no-runtime \
  --code-resource INIT,128 --type INIT --creator RDbg --name "Rust Host Agent" \
  -o "$work/m68k.bin" -- -Os -fno-builtin -Wall -Werror "$here/agent.c" "$here/driver.S"
# The PowerPC half: the agent alone, a code fragment whose main symbol is agent_control.
"$CLANG" --target=powerpc-apple-macos9 -Os -ffreestanding -fno-builtin -Wall -Werror -c "$here/agent.c" -o "$work/ppc.o"
"$bin/pef-ld" -o "$work/ppc.bin" --pef "$work/ppc.pef" --name agent \
  --entry agent_control --imports "$MAC_SDK/tools/link/imports.json" "$work/ppc.o"
python3 "$here/pack.py" "$work/m68k.bin" "$work/ppc.pef" "$out/agent.bin" "$MAC_SDK"
ls -l "$out/agent.bin"
