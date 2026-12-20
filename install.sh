#!/bin/sh
# Install the classic Mac OS Rust toolchain as the rustup toolchain `classic-mac`.
#
#   curl -fsSL https://raw.githubusercontent.com/mac-toolbox-rs/toolchain/main/install.sh | sh
#
# It downloads the latest release for this machine, unpacks it under
# ~/.local/share/rust-classic-mac (CLASSIC_MAC_HOME names another folder) and runs
# `rustup toolchain link classic-mac <that folder>`. Then:
#
#   cargo +classic-mac build --release --target powerpc-apple-macos9
#   cargo +classic-mac build --release --target m68k-apple-macos
#
# CLASSIC_MAC_RELEASE=nightly-2026-12-16 installs that release instead of the latest;
# CLASSIC_MAC_TOOLCHAIN=name links it under another name.
set -eu
repo=https://github.com/mac-toolbox-rs/toolchain
case "$(uname -s)-$(uname -m)" in
    Darwin-arm64) host=aarch64-apple-darwin ;;
    Linux-x86_64) host=x86_64-unknown-linux-gnu ;;
    Linux-aarch64 | Linux-arm64) host=aarch64-unknown-linux-gnu ;;
    *) echo "install.sh: no toolchain is published for $(uname -sm)" >&2; exit 1 ;;
esac
for t in curl tar rustup; do
    command -v $t >/dev/null || { echo "install.sh: $t is needed and was not found" >&2; exit 1; }
done
name=${CLASSIC_MAC_TOOLCHAIN:-classic-mac}
home=${CLASSIC_MAC_HOME:-$HOME/.local/share/rust-classic-mac}
file=rust-classic-mac-nightly-$host.tar.xz
if [ -n "${CLASSIC_MAC_RELEASE:-}" ]; then
    url=$repo/releases/download/$CLASSIC_MAC_RELEASE/$file
else
    url=$repo/releases/latest/download/$file
fi
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
echo "downloading $url"
curl -fL --retry 3 -o "$tmp/$file" "$url"
mkdir -p "$tmp/unpacked" "$home"
tar -xJf "$tmp/$file" -C "$tmp/unpacked"
new=$home/toolchain.new.$$
mv "$tmp/unpacked/rust-classic-mac-nightly-$host" "$new"
"$new/bin/rustc" -V
if [ -d "$home/toolchain" ]; then
    mv "$home/toolchain" "$home/toolchain.old.$$"
    mv "$new" "$home/toolchain"
    rm -rf "$home/toolchain.old.$$"
else
    mv "$new" "$home/toolchain"
fi
rustup toolchain link "$name" "$home/toolchain"
echo
echo "installed as the rustup toolchain '$name':"
echo "  cargo +$name build --release --target powerpc-apple-macos9"
echo "  cargo +$name build --release --target m68k-apple-macos"
