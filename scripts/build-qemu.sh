#!/bin/sh
# Build the QEMU that runner/qemu.lock names, with only the two machines the smoke tests use
# (qemu-system-m68k for the q800, qemu-system-ppc for mac99), into PREFIX.
#
#   scripts/build-qemu.sh PREFIX
#
# Needs a C compiler, ninja, meson's Python, pkg-config, glib, pixman, libslirp (user networking:
# the network rows and guestfwd) and libfdt. On Ubuntu 24.04:
#   apt-get install build-essential ninja-build python3-venv pkg-config libglib2.0-dev \
#     libpixman-1-dev libslirp-dev libfdt-dev zlib1g-dev
set -eu
prefix=${1:?usage: build-qemu.sh PREFIX}
here=$(cd "$(dirname "$0")/.." && pwd)
. "$here/runner/qemu.lock"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
curl -fL --retry 3 -o "$work/qemu.tar.xz" "$QEMU_URL"
echo "$QEMU_SHA256  $work/qemu.tar.xz" | sha256sum -c -
tar -xJf "$work/qemu.tar.xz" -C "$work"
cd "$work/qemu-$QEMU_VERSION"
./configure --prefix="$prefix" --target-list=m68k-softmmu,ppc-softmmu \
    --enable-slirp --enable-fdt=system --disable-docs --disable-gtk --disable-sdl \
    --disable-opengl --disable-vnc-sasl --disable-guest-agent --disable-werror
make -j"$(nproc 2>/dev/null || sysctl -n hw.ncpu)"
make install
"$prefix/bin/qemu-system-m68k" --version
"$prefix/bin/qemu-system-ppc" --version
