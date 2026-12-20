#!/bin/sh
# Build the classic Mac OS Rust toolchain for this machine.
#
#   build-toolchain.sh --src DIR --llvm DIR --out DIR [--work DIR] [--agent FILE]
#
#   --src   the sources, as scripts/fetch-sources.sh leaves them (DIR/rust, DIR/libc, DIR/sdk,
#           DIR/picolibc, DIR/llvm). The Rust checkout is changed: the libc fork is copied
#           into its library folder and a bootstrap.toml is written.
#   --llvm  the LLVM that scripts/build-llvm.sh installed
#   --out   the toolchain: a complete rustc sysroot (see below). Replaced if it exists.
#   --work  scratch folder (default: DIR/build beside the sources)
#   --agent the host agent that scripts/build-agent.sh built; without it, it is built here (it
#           is Rust: with the stage 1 compiler as soon as that is built, from --llvm and DIR/sdk)
#
# The result can be used as it is (`rustup toolchain link classic-mac OUT`); scripts/package.py
# makes the downloads from it.
#
# OUT/
#   bin/rustc, rustdoc, cargo     the stage 1 compiler (the classic Mac OS targets built in, LLVM
#                                 linked in statically) and the cargo it was built with
#   lib/                          the compiler's libraries
#   libexec/                      rust-analyzer's proc-macro server
#   lib/rustlib/<host>/lib        the host's standard library (build scripts and proc macros)
#   lib/rustlib/<host>/bin/pef-ld, code-ld
#                                 the linkers the targets name: the driver of linker/ (one
#                                 program under two names), which adds the start code, the C
#                                 library and the resources and links with lld (mac-link/lld)
#   lib/rustlib/<target>/lib      std, core, alloc and their dependencies (panic=abort)
#   lib/rustlib/<target>/lib/self-contained
#                                 the C library, libunwind.a, the C headers and, on 68k, the
#                                 start code
#   share/classic-mac/agent.bin   the host agent (agent/), a Mac system extension: MacBinary,
#                                 the same file for every host
#   share/doc/classic-mac/        BUILD-INFO.txt and the licences
#
# Needs: python3, git, cmake's friends meson and ninja (the C library), curl (bootstrap
# downloads its stage 0 compiler), a C and C++ compiler.
set -eu

here=$(cd "$(dirname "$0")/.." && pwd)
src= llvm= out= work= agent=
usage="usage: $0 --src DIR --llvm DIR --out DIR [--work DIR] [--agent FILE]"
while [ $# -gt 0 ]; do
    case $1 in
        --src) src=$2; shift 2 ;;
        --llvm) llvm=$2; shift 2 ;;
        --out) out=$2; shift 2 ;;
        --work) work=$2; shift 2 ;;
        --agent) agent=$2; shift 2 ;;
        *) echo "$usage" >&2; exit 2 ;;
    esac
done
[ -n "$src" ] && [ -n "$llvm" ] && [ -n "$out" ] || { echo "$usage" >&2; exit 2; }
abspath() { case $1 in /*) echo "$1" ;; *) echo "$(pwd)/$1" ;; esac; }
src=$(cd "$src" && pwd); llvm=$(cd "$llvm" && pwd); out=$(abspath "$out")
work=$(abspath "${work:-$src/build}")
[ -z "$agent" ] || agent=$(abspath "$agent")

case "$(uname -s)-$(uname -m)" in
    Darwin-arm64) HOST=aarch64-apple-darwin; dylib=dylib ;;
    Darwin-x86_64) HOST=x86_64-apple-darwin; dylib=dylib ;;
    Linux-x86_64) HOST=x86_64-unknown-linux-gnu; dylib=so ;;
    Linux-aarch64) HOST=aarch64-unknown-linux-gnu; dylib=so ;;
    *) echo "unsupported host $(uname -sm)" >&2; exit 1 ;;
esac
TARGETS="powerpc-apple-macos9 m68k-apple-macos"
CLANG=$llvm/bin/clang
RUST=$src/rust
export PYTHONDONTWRITEBYTECODE=1

say() { printf '== %s\n' "$*" >&2; }
sha256() { python3 -c 'import hashlib,sys; print(hashlib.sha256(open(sys.argv[1],"rb").read()).hexdigest())' "$1"; }
rev() { git -C "$1" rev-parse HEAD 2>/dev/null || echo unknown; }

for f in "$CLANG" "$llvm/bin/llvm-config" "$llvm/bin/lld" "$RUST/x" "$src/libc/Cargo.toml" \
         "$src/sdk/runtime/build.sh" "$src/picolibc/meson.build" "$src/llvm/libunwind/src/libunwind.cpp"; do
    [ -e "$f" ] || { echo "missing $f" >&2; exit 1; }
done
for t in python3 git meson ninja patch; do
    command -v $t >/dev/null || { echo "no $t on the PATH" >&2; exit 1; }
done
mkdir -p "$work"

# ---------------------------------------------------------------- 0. the host agent, if given
# (else it is built after the compiler, in 2.)
[ -z "$agent" ] || python3 "$here/scripts/check-agent.py" "$agent" >/dev/null

# ---------------------------------------------------------------- 1. the Rust sources
# std's libc is the classic Mac OS fork. It goes inside the library folder: cargo hashes the
# path of a path dependency into the libraries' file names unless it lies under the workspace.
say "sources"
libc=$RUST/library/libc-classic-mac-aux
if [ ! -f "$libc/Cargo.toml" ]; then
    mkdir -p "$libc"
    (cd "$src/libc" && git ls-files -z | tar -cf - --null -T -) | tar -xf - -C "$libc"
fi
python3 - "$RUST/library/Cargo.toml" <<'PY'
import re, sys
path = sys.argv[1]
text = open(path).read()
text, n = re.subn(r'(?m)^libc = \{ path = "[^"]*" \}', 'libc = { path = "libc-classic-mac-aux" }', text)
if n != 1:
    sys.exit(f"{path}: expected one [patch] line for libc, found {n}")
if '"libc-classic-mac-aux"' not in text.split("[patch", 1)[0]:
    text, n = re.subn(r'(?m)^(  "windows_link")(,?)$', r'\1,\n  "libc-classic-mac-aux"', text, count=1)
    if n != 1:
        sys.exit(f"{path}: cannot add libc-classic-mac-aux to the workspace's exclude list")
open(path, "w").write(text)
PY

cat > "$RUST/bootstrap.toml" <<EOF
# Written by rust-classic-mac-toolchain's build-toolchain.sh.
change-id = "ignore"

[llvm]
download-ci-llvm = false
$([ $dylib = so ] && echo 'static-libstdcpp = true')

[build]
build = "$HOST"
host = ["$HOST"]
target = ["$HOST", "powerpc-apple-macos9", "m68k-apple-macos"]
build-dir = "$work/rust"
docs = false
extended = false
# compiler_builtins in Rust, as the port was tested (the C versions come from compiler-rt, and
# the classic Mac OS targets take theirs from the C library's libmacrt.a).
optimized-compiler-builtins = false

[rust]
channel = "nightly"
lld = false
llvm-tools = false
download-rustc = false
codegen-backends = ["llvm"]
remap-debuginfo = true

[target.$HOST]
llvm-config = "$llvm/bin/llvm-config"

# core and alloc only: the standard library for these is built below, over the C library.
[target.powerpc-apple-macos9]
no-std = true
cc = "$CLANG"
ar = "$llvm/bin/llvm-ar"

[target.m68k-apple-macos]
no-std = true
cc = "$CLANG"
ar = "$llvm/bin/llvm-ar"
EOF

# ---------------------------------------------------------------- 2. the compiler
say "compiler (stage 1) for $HOST"
(cd "$RUST" && ./x build --stage 1 library src/tools/rustdoc proc-macro-srv-cli)
STAGE1=$work/rust/$HOST/stage1
STAGE0=$work/rust/$HOST/stage0

# The host agent: a Mac program in Rust (scripts/build-agent.sh), compiled by this stage 1
# compiler with the core of its sysroot, and linked with the clang, pef-ld and SDK that the C
# library is built with. It takes seconds, so it comes before the C library and std.
if [ -z "$agent" ]; then
    say "host agent"
    agent=$work/agent.bin
    sh "$here/scripts/build-agent.sh" --rustc "$STAGE1/bin/rustc" --llvm "$llvm" --sdk "$src/sdk" \
        --out "$agent"
fi

say "toolchain in $out"
rm -rf "$out"
mkdir -p "$out/bin" "$out/lib/rustlib/$HOST" "$out/libexec" "$out/share/doc/classic-mac"
cp "$STAGE1/bin/rustc" "$STAGE1/bin/rustdoc" "$STAGE0/bin/cargo" "$out/bin/"
for f in "$STAGE1"/lib/*.$dylib; do
    case $(basename "$f") in librustc-*_rt.*) continue ;; esac     # sanitizer runtimes
    cp "$f" "$out/lib/"
done
cp "$STAGE1/libexec/rust-analyzer-proc-macro-srv" "$out/libexec/"
cp -R "$STAGE1/lib/rustlib/$HOST/lib" "$out/lib/rustlib/$HOST/lib"
bin=$out/lib/rustlib/$HOST/bin
mkdir -p "$bin/mac-link"
# rustc strips host programs (build scripts, proc macros) with rust-objcopy from this folder.
cp "$llvm/bin/llvm-objcopy" "$bin/rust-objcopy"
"$out/bin/rustc" -vV
"$out/bin/cargo" -V

# ---------------------------------------------------------------- 3. the linkers
say "linkers"
# The driver, built with the compiler it goes with. rustc puts this folder first on the PATH it
# links with, and the targets name pef-ld and code-ld.
RUSTC="$out/bin/rustc" CARGO_TARGET_DIR="$work/mac-link" \
    RUSTFLAGS="--remap-path-prefix=$here/linker=/mac-link" \
    "$out/bin/cargo" build --locked --release --manifest-path "$here/linker/Cargo.toml"
cp "$work/mac-link/release/mac-link" "$bin/pef-ld"
cp "$work/mac-link/release/mac-link" "$bin/code-ld"
cp "$src/sdk/tools/link/imports.json" "$bin/mac-link/"
cp "$llvm/bin/lld" "$bin/mac-link/lld"
"$llvm/bin/llvm-strip" -x "$bin/mac-link/lld" "$bin/rust-objcopy" 2>/dev/null || true
if [ $dylib = dylib ]; then
    for f in "$bin/mac-link/lld" "$bin/rust-objcopy" "$bin/pef-ld" "$bin/code-ld"; do codesign -f -s - "$f" 2>/dev/null; done
    if otool -L "$out/bin/rustc" "$out/bin/rustdoc" "$out"/lib/*.dylib "$bin/mac-link/lld" |
            grep -E '^\s+/(opt|usr/local|Users|home)/'; then
        echo "a program of the toolchain loads a library from outside the system (above)" >&2
        exit 1
    fi
fi
"$bin/mac-link/lld" -flavor pef --version
"$bin/mac-link/lld" -flavor maccode --version
"$bin/pef-ld" --version
"$bin/code-ld" --version

# ---------------------------------------------------------------- 4. the C library
# The SDK's own runtime/build.sh and runtime/build-libc.sh build it, from a copy of the SDK with
# patches/clib applied: libmacrt.a with the plain flags, and libc.a, libmacos.a and
# libmacconsole.a with -ffunction-sections -fdata-sections so that the linker drops what a
# program does not use. Source and build paths are mapped (-ffile-prefix-map) so that the
# archives name no folder of this machine. The SDK's build-libc.sh sets the flags of each CPU
# itself: on PowerPC errno is a function (__mac_errno_location, one per Multiprocessing Services
# task) and picolibc has its stdio locks; on 68k it is single-threaded.
say "C library (picolibc, Mac layer, console, compiler-rt builtins) for both CPUs"
info=$work/BUILD-INFO.txt
{
    echo "classic Mac OS Rust toolchain for $HOST, built $(date -u +%Y-%m-%dT%H:%M:%SZ) on $(uname -sm)"
    echo "sources:"
    for r in rust libc sdk picolibc llvm; do printf '  %-10s %s\n' "$r" "$(rev "$src/$r")"; done
    echo "  rust-classic-mac-toolchain $(rev "$here")"
    echo "rustc: $("$out/bin/rustc" -V)"
    echo "cargo: $("$out/bin/cargo" -V) (the stage 0 cargo of the Rust build)"
    echo "clang: $("$CLANG" --version | head -1)"
    echo "std: panic=abort, features compiler-builtins-mem"
    echo "C library: meson $(meson --version), ninja $(ninja --version)"
} > "$info"
cs=$work/sdk
rm -rf "$cs" "$work/llvm-src" "$work/clib" "$work/clib-tmp" "$work/clib-shim" "$work/clib-bin-plain" "$work/clib-bin-gc"
mkdir -p "$cs" "$work/llvm-src/compiler-rt/lib" "$work/clib/gc" "$work/clib-tmp" "$work/clib-shim"
cp -R "$src/sdk/runtime" "$src/sdk/include" "$cs/"
cp -R "$src/llvm/compiler-rt/lib/builtins" "$work/llvm-src/compiler-rt/lib/builtins"
cp -R "$src/llvm/libunwind" "$work/llvm-src/libunwind"
for pf in "$here"/patches/clib/*.patch; do
    [ -f "$pf" ] || continue        # none at present
    if patch -s -p1 -N --dry-run -d "$cs" <"$pf" >/dev/null 2>&1; then
        patch -s -p1 -N -d "$cs" <"$pf"
        echo "  applied $(basename "$pf")" >> "$info"
    elif patch -s -p1 -R --dry-run -d "$cs" <"$pf" >/dev/null 2>&1; then
        echo "  $(basename "$pf") is already in the SDK" >> "$info"
    else
        echo "$pf applies neither way to the SDK" >&2; exit 1
    fi
done
maps="-ffile-prefix-map=$cs=/clang-retro-mac-sdk -ffile-prefix-map=$src/picolibc=/clang-retro-picolibc"
maps="$maps -ffile-prefix-map=$work/llvm-src=/clang-retro-llvm -ffile-prefix-map=$work/clib-tmp=/build"
for v in plain gc; do
    d=$work/clib-bin-$v
    mkdir -p "$d"
    for t in llvm-ar llvm-nm llvm-strip llvm-ranlib; do ln -sf "$llvm/bin/$t" "$d/$t"; done
    extra=""; [ $v = gc ] && extra="-ffunction-sections -fdata-sections"
    printf '#!/bin/sh\nexec "%s" %s %s "$@"\n' "$CLANG" "$extra" "$maps" > "$d/clang"
    chmod +x "$d/clang"
done
# The SDK scripts make their build folders with mktemp -d "$TMPDIR/name.XXXXXX": fixed names.
cat > "$work/clib-shim/mktemp" <<'EOF'
#!/bin/sh
[ "$1" = -d ] && [ $# = 2 ] || exec /usr/bin/mktemp "$@"
d=$(printf '%s' "$2" | sed 's/X*$//')build
rm -rf "$d" && mkdir -p "$d" && echo "$d"
EOF
chmod +x "$work/clib-shim/mktemp"
clib=$work/clib
( export PATH="$work/clib-shim:$PATH" TMPDIR="$work/clib-tmp"
  CLANG="$work/clib-bin-plain/clang" LLVM_SRC="$work/llvm-src" \
      sh "$cs/runtime/build.sh" "$clib/gc" > "$work/clib-macrt.log" 2>&1 ||
      { cat "$work/clib-macrt.log" >&2; exit 1; }
  CLANG="$work/clib-bin-gc/clang" PICOLIBC_SRC="$src/picolibc" \
      sh "$cs/runtime/build-libc.sh" "$clib/gc" > "$work/clib-libc.log" 2>&1 ||
      { cat "$work/clib-libc.log" >&2; exit 1; } )

# LLVM's libunwind (the SDK's runtime/build-libstdcxx.sh recipe), with patches/libunwind. A
# program links it only when rustc asks for -lunwind (panic=unwind).
say "libunwind.a for both CPUs"
for pf in "$here"/patches/libunwind/*.patch; do
    [ -f "$pf" ] || continue
    patch -s -p1 -N -d "$work/llvm-src/libunwind" <"$pf"
    echo "  libunwind: applied $(basename "$pf")" >> "$info"
done
umap="-ffile-prefix-map=$work/llvm-src=/clang-retro-llvm -ffile-prefix-map=$cs=/clang-retro-mac-sdk -ffile-prefix-map=$clib=/clib"
for cpu in m68k ppc; do
    case $cpu in
        m68k) target=m68k-apple-macos; cflags="-mcpu=68000 -mcmodel=large -D_LIBUNWIND_IS_BAREMETAL" ;;
        ppc) target=powerpc-apple-macos9; cflags="" ;;
    esac
    uw=$work/unwind-$cpu
    rm -rf "$uw"; mkdir -p "$uw"
    uwflags="--target=$target $cflags -ffunction-sections -fdata-sections -O2 -isystem $clib/gc/include
      -I$work/llvm-src/libunwind/include -D_LIBUNWIND_HAS_NO_THREADS -D_LIBUNWIND_IS_NATIVE_ONLY
      -DNDEBUG -funwind-tables $umap"
    for f in libunwind.cpp UnwindLevel1.c UnwindLevel1-gcc-ext.c Unwind_AIXExtras.cpp \
             UnwindRegistersSave.S UnwindRegistersRestore.S; do
        case $f in
            *.cpp) cc="$llvm/bin/clang++ -std=c++17 -fno-exceptions -fno-rtti -nostdinc++" ;;
            *.c) cc="$llvm/bin/clang -std=c99" ;;
            *.S) [ $cpu = ppc ] && continue; cc="$llvm/bin/clang" ;;
        esac
        # shellcheck disable=SC2086
        (cd "$work/llvm-src/libunwind/src" && $cc $uwflags -c "$f" -o "$uw/${f%.*}.o")
    done
    if [ $cpu = ppc ]; then
        # shellcheck disable=SC2086
        (cd "$cs/runtime/unwind" && "$llvm/bin/clang" $uwflags -Wall -Wextra -Werror -c xcoff-ppc.c -o "$uw/xcoff-ppc.o")
    fi
    (cd "$uw" && "$llvm/bin/llvm-ar" rcsD libunwind.a ./*.o)
    cp "$uw/libunwind.a" "$clib/gc/$cpu/libunwind.a"
done

for t in $TARGETS; do
    case $t in powerpc-*) cpu=ppc ;; m68k-*) cpu=m68k ;; esac
    sc=$out/lib/rustlib/$t/lib/self-contained
    mkdir -p "$sc"
    for a in libmacconsole.a libmacos.a libc.a libmacrt.a libunwind.a; do
        cp "$clib/gc/$cpu/$a" "$sc/"
        echo "  $t/$a: $(wc -c < "$sc/$a" | tr -d ' ') bytes, sha256 $(sha256 "$sc/$a")" >> "$info"
    done
    cp -RL "$clib/gc/include" "$sc/include"
    if [ $cpu = m68k ]; then
        "$CLANG" --target=m68k-apple-macos -c "$src/sdk/tools/link/start.S" -o "$sc/start.o"
        "$CLANG" --target=m68k-apple-macos -c -DMAC_LIBC "$src/sdk/tools/link/start.S" -o "$sc/start-libc.o"
    fi
    # the checks the linker driver makes on a C library (old-systems guards, 1024 pthread keys)
    grep -q __mac_fcb_info "$sc/libmacos.a"
    [ "$(sed -n 's/^#define PTHREAD_KEYS_MAX \([0-9]*\).*/\1/p' "$sc/include/pthread.h")" -ge 1024 ]
done

# ---------------------------------------------------------------- 5. the standard library
# Built once by the toolchain's own rustc, as bootstrap builds it: the `sysroot` package of the
# library workspace (std, proc_macro, test, panic_abort), with the workspace's own profile.
# Paths are remapped as bootstrap remaps them, through a RUSTC_WRAPPER.
commit=$(rev "$RUST")
libc_version=$(sed -n 's/^version = "\(.*\)"/\1/p' "$libc/Cargo.toml" | head -1)
remap="--remap-path-prefix=$work=/rustc/$commit/build"
for d in "${CARGO_HOME:-$HOME/.cargo}"/registry/src/*/; do
    [ -d "$d" ] && remap="$remap --remap-path-prefix=${d%/}=/rust/deps"
done
remap="$remap --remap-path-prefix=$RUST/library=/rustc/$commit/library"
remap="$remap --remap-path-prefix=$libc=/rust/deps/libc-$libc_version"
for t in $TARGETS; do
    say "std for $t"
    case $t in
        # rustc cannot read bitcode back out of XCOFF objects, so no LTO over std on PowerPC;
        # on 68k embed it, so that a program can use lto = "fat" over the prebuilt std.
        powerpc-*) bitcode=no ;;
        m68k-*) bitcode=yes ;;
    esac
    (
        cd "$RUST/library"
        # __CARGO_DEFAULT_LIB_METADATA: as bootstrap sets it, so that the libraries' names do
        # not depend on the host.
        RUSTC="$out/bin/rustc" RUSTC_BOOTSTRAP=1 __CARGO_DEFAULT_LIB_METADATA=classic-mac \
        CARGO_TARGET_DIR="$work/std-$t" CARGO_PROFILE_RELEASE_PANIC=abort \
        RUSTC_WRAPPER="$here/scripts/rustc-remap" CLASSIC_MAC_REMAP="$remap" \
        RUSTFLAGS="-Cembed-bitcode=$bitcode -Zforce-unstable-if-unmarked" \
        "$out/bin/cargo" build --locked --release --target "$t" \
            -p sysroot --no-default-features --features compiler-builtins-mem
    )
    # (cargo keeps them in deps/, or with its newer layout in build/<package>/<hash>/out/)
    find "$work/std-$t/$t/release" -name 'lib*-*.rlib' ! -name 'libsysroot-*' \
        -exec cp {} "$out/lib/rustlib/$t/lib/" \;
done

# ---------------------------------------------------------------- 6. the agent, notes and licences
mkdir -p "$out/share/classic-mac"
cp "$agent" "$out/share/classic-mac/agent.bin"
echo "host agent: share/classic-mac/agent.bin, $(wc -c < "$agent" | tr -d ' ') bytes, sha256 $(sha256 "$agent")" >> "$info"
cp "$info" "$out/share/doc/classic-mac/"
lic=$out/share/doc/classic-mac/licenses
mkdir -p "$lic"
take() { [ -f "$1" ] && cp "$1" "$lic/$2" || true; }
for f in COPYRIGHT LICENSE-APACHE LICENSE-MIT; do take "$RUST/$f" "rust-$f"; done
take "$src/libc/LICENSE-MIT" libc-LICENSE-MIT
take "$src/libc/LICENSE-APACHE" libc-LICENSE-APACHE
take "$src/sdk/LICENSE" clang-retro-mac-sdk-LICENSE
take "$src/sdk/docs/license.md" clang-retro-mac-sdk-license.md
take "$src/sdk/defs/COPYING.multiversal" clang-retro-mac-sdk-COPYING.multiversal
take "$src/llvm/llvm/LICENSE.TXT" llvm-LICENSE.TXT
take "$src/llvm/lld/LICENSE.TXT" lld-LICENSE.TXT
take "$src/llvm/compiler-rt/LICENSE.TXT" compiler-rt-LICENSE.TXT
take "$src/llvm/libunwind/LICENSE.TXT" libunwind-LICENSE.TXT
for f in COPYING.picolibc COPYING.NEWLIB COPYING.GPL2; do take "$src/picolibc/$f" "picolibc-$f"; done
take "$here/LICENSE-MIT" rust-classic-mac-toolchain-LICENSE-MIT
take "$here/LICENSE-APACHE" rust-classic-mac-toolchain-LICENSE-APACHE
cat > "$lic/README.txt" <<'EOF'
Licences of what this toolchain holds

bin/rustc, bin/rustdoc, bin/cargo, lib/, libexec/, lib/rustlib/*/lib/*.rlib
    Rust (compiler, cargo, standard library), with LLVM linked into the compiler:
    rust-COPYRIGHT, rust-LICENSE-APACHE, rust-LICENSE-MIT, llvm-LICENSE.TXT.
    The standard library includes the libc crate (libc-LICENSE-*) and crates.io crates under
    MIT or Apache-2.0, listed in rust-COPYRIGHT.
lib/rustlib/*/bin/mac-link/lld, lib/rustlib/*/bin/rust-objcopy
    LLVM's lld and llvm-objcopy: llvm-LICENSE.TXT, lld-LICENSE.TXT
lib/rustlib/*/bin/pef-ld, code-ld
    The linker driver, from this toolchain's repository: MIT or Apache-2.0
    (rust-classic-mac-toolchain-LICENSE-*), with Rust's standard library linked in
lib/rustlib/*/bin/mac-link/imports.json, lib/rustlib/m68k-*/lib/self-contained/start*.o,
the Mac layer in libmacos.a and libmacconsole.a
    clang-retro Mac SDK: clang-retro-mac-sdk-LICENSE (Apache-2.0 WITH LLVM-exception),
    clang-retro-mac-sdk-license.md. imports.json lists the names that Apple's Mac OS shared
    libraries export (names only). clang-retro-mac-sdk-COPYING.multiversal: the MIT notice of
    Multiversal Interfaces, from which the SDK's Toolbox definitions are made.
lib/rustlib/*/lib/self-contained/libc.a and include/
    picolibc: picolibc-COPYING.picolibc
lib/rustlib/*/lib/self-contained/libmacrt.a, libunwind.a
    compiler-rt builtins and libunwind: compiler-rt-LICENSE.TXT, libunwind-LICENSE.TXT
share/classic-mac/agent.bin
    The host agent, from this toolchain's repository: MIT or Apache-2.0
    (rust-classic-mac-toolchain-LICENSE-*); its 68k code resource starts with the clang-retro
    Mac SDK's start-coderes.S (clang-retro-mac-sdk-LICENSE)
EOF

# ---------------------------------------------------------------- 7. checks
say "checks"
for t in $TARGETS; do
    "$out/bin/rustc" --print target-libdir --target "$t" >/dev/null
    ls "$out/lib/rustlib/$t/lib"/libstd-*.rlib >/dev/null
done
python3 "$here/scripts/check-agent.py" "$out/share/classic-mac/agent.bin"
# Nothing a program is built from may name a folder of this machine.
python3 - "$out" "$HOST" "$src" "$work" "$llvm" "$here" "$HOME" <<'PY'
import os, sys
out, host = sys.argv[1], sys.argv[2]
needles = [n.encode() for n in sys.argv[3:] if len(n) > 3]
bad = []
for root, _, files in os.walk(os.path.join(out, "lib", "rustlib")):
    rel_root = os.path.relpath(root, out)
    if f"rustlib/{host}/lib" in rel_root:
        continue        # the host's std, as bootstrap built it
    for f in files:
        if f in ("lld", "rust-objcopy"):
            continue    # host programs: paths in them are data (assertion messages)
        p = os.path.join(root, f)
        data = open(p, "rb").read()
        hits = [n.decode() for n in needles if n in data]
        if hits:
            bad.append((os.path.relpath(p, out), hits))
for rel, hits in bad:
    print(f"error: {rel} names a folder of this machine: {hits}", file=sys.stderr)
sys.exit(1 if bad else 0)
PY
du -sh "$out" >&2
say "done: $out"
