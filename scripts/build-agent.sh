#!/bin/sh
# Build the host agent (agent/): the Mac system extension through which a program's console and
# exit status reach the host. It goes into the toolchain as share/classic-mac/agent.bin.
#
#   build-agent.sh [--rustc FILE] --llvm DIR --sdk DIR --out FILE
#
#   --rustc the rustc that compiles the agent (it is Rust): one with core for m68k-apple-macos
#           and powerpc-apple-macos9 in its sysroot. Default: the toolchain's own, the rustc of
#           the rustup toolchain classic-mac (`rustup toolchain link classic-mac DIR`).
#           build-toolchain.sh passes the stage 1 compiler it has just built.
#   --llvm  the LLVM that scripts/build-llvm.sh installed (clang for driver.S, and lld's pef-ld)
#   --sdk   the Mac SDK's sources (DIR/sdk of scripts/fetch-sources.sh): its macapp.py links the
#           68k half and its link/macres.py writes the file
#   --out   the agent, a MacBinary file
#
# The agent is a Mac program, the same file whatever the host: it holds no path of this machine
# and its dates are SOURCE_DATE_EPOCH (0 unless set). Needs python3.
set -eu
here=$(cd "$(dirname "$0")/.." && pwd)
rustc= llvm= sdk= out=
usage() { echo "usage: $0 [--rustc FILE] --llvm DIR --sdk DIR --out FILE" >&2; exit 2; }
while [ $# -gt 0 ]; do
    case $1 in
        --rustc) rustc=$2; shift 2 ;;
        --llvm) llvm=$2; shift 2 ;;
        --sdk) sdk=$2; shift 2 ;;
        --out) out=$2; shift 2 ;;
        *) usage ;;
    esac
done
[ -n "$llvm" ] && [ -n "$sdk" ] && [ -n "$out" ] || usage
if [ -z "$rustc" ]; then
    rustc=$(rustup which rustc --toolchain classic-mac 2>/dev/null) || {
        echo "no --rustc, and no rustup toolchain classic-mac to take it from" >&2; exit 1; }
fi
case $rustc in */*) rustc=$(cd "$(dirname "$rustc")" && pwd)/$(basename "$rustc") ;; esac
llvm=$(cd "$llvm" && pwd); sdk=$(cd "$sdk" && pwd)
for f in "$llvm/bin/clang" "$llvm/bin/pef-ld" "$sdk/tools/macapp.py" "$sdk/tools/link/macres.py" \
         "$sdk/tools/link/imports.json"; do
    [ -e "$f" ] || { echo "missing $f" >&2; exit 1; }
done
for t in m68k-apple-macos powerpc-apple-macos9; do
    ls "$("$rustc" --print target-libdir --target $t)"/libcore-*.rlib >/dev/null 2>&1 ||
        { echo "$rustc has no core for $t" >&2; exit 1; }
done
command -v python3 >/dev/null || { echo "no python3 on the PATH" >&2; exit 1; }
export PYTHONDONTWRITEBYTECODE=1
work=$(mktemp -d "${TMPDIR:-/tmp}/build-agent.XXXXXX")
trap 'rm -rf "$work"' EXIT
echo "== host agent, with $("$rustc" -V) and $("$llvm/bin/clang" --version | head -1)" >&2
RUSTC="$rustc" CLANG="$llvm/bin/clang" MAC_SDK="$sdk" TMPDIR="$work" sh "$here/agent/build.sh" "$work/out"
python3 "$here/scripts/check-agent.py" "$work/out/agent.bin"
mkdir -p "$(dirname "$out")"
cp "$work/out/agent.bin" "$out"
