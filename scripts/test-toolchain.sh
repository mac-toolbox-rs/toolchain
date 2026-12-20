#!/bin/sh
# Build a new cargo project for both classic Mac OS targets with a toolchain, and check what
# comes out. The project uses the standard library and has a build script, so the host's
# standard library and the linker driver are both exercised.
#
#   test-toolchain.sh DIR WORK       DIR: a toolchain folder (build-toolchain.sh's output)
#   test-toolchain.sh +NAME WORK     NAME: a toolchain that rustup knows (cargo +NAME)
#
# Nothing is run on a Mac here: the check is that each program links and has the right shape
# (a MacBinary file of type APPL, with a PEF container on PowerPC and a resource fork on 68k),
# and that the toolchain holds the host agent (share/classic-mac/agent.bin, with its resources
# INIT 128 and PPCA 128).
set -eu
here=$(cd "$(dirname "$0")" && pwd)
tc=$1; work=$2
mkdir -p "$work"
work=$(cd "$work" && pwd)
case $tc in
    +*) cargo() { command cargo "$tc" "$@"; }
        sysroot=$(rustc "$tc" --print sysroot) ;;
    *)  tc=$(cd "$tc" && pwd)
        cargo() { RUSTC="$tc/bin/rustc" RUSTDOC="$tc/bin/rustdoc" "$tc/bin/cargo" "$@"; }
        sysroot=$tc ;;
esac
echo "== the host agent" >&2
python3 "$here/check-agent.py" "$sysroot/share/classic-mac/agent.bin"
rm -rf "$work/hello"
mkdir -p "$work/hello/src"
cd "$work/hello"
cat > Cargo.toml <<'EOF'
[package]
name = "hello"
version = "0.1.0"
edition = "2021"
build = "build.rs"
EOF
cat > build.rs <<'EOF'
fn main() {
    println!("cargo:rustc-env=HELLO_FROM_BUILD_SCRIPT=built by {}", std::env::var("HOST").unwrap());
}
EOF
cat > src/main.rs <<'EOF'
use std::collections::BTreeMap;

fn main() {
    let mut words = BTreeMap::new();
    for word in "hello from rust on a classic mac".split(' ') {
        *words.entry(word.len()).or_insert(0) += 1;
    }
    println!("Hello, world! {words:?}");
    println!("{}", env!("HELLO_FROM_BUILD_SCRIPT"));
}
EOF
# The last one is fat LTO, where std is inside the program's one object (the standard library
# for 68k carries bitcode for it).
for build in powerpc-apple-macos9:off m68k-apple-macos:off m68k-apple-macos:fat; do
    t=${build%:*}
    echo "== cargo build --release --target $t (lto ${build#*:})" >&2
    CARGO_PROFILE_RELEASE_LTO=${build#*:} cargo build --release --target $t
    python3 - "target/$t/release/hello.bin" $t <<'PY'
import struct, sys
path, target = sys.argv[1:]
data = open(path, "rb").read()
name = data[2:2 + data[1]].decode("mac_roman")
ftype = data[65:69]
dlen, rlen = struct.unpack(">II", data[83:91])
fork = data[128:128 + dlen]
print(f"{path}: {len(data)} bytes, name {name!r}, type {ftype.decode()}, data fork {dlen}, resource fork {rlen}")
assert data[0] == 0 and name == "hello" and ftype == b"APPL", "not a MacBinary application"
assert rlen > 0, "no resource fork"
if target.startswith("powerpc"):
    assert fork[:12] == b"Joy!peffpwpc", "the data fork is not a PEF container"
else:
    assert dlen == 0, "a 68k application has no data fork"
PY
done
echo "== ok" >&2
