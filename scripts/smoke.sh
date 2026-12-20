#!/bin/sh
# Run the smoke tests on this computer: build smoke/suite.toml's programs (or take prebuilt ones),
# then run them in QEMU on the q800 (the hosted ROM and Run disk, from a local checkout of the
# emulator site) and on Mac OS 9.2.1 (the classic-mac library's install CD).
#
#   scripts/smoke.sh                                 # +classic-mac, every machine
#   scripts/smoke.sh --toolchain live                # the development trees ($CLASSIC_MAC_PROJECTS)
#   scripts/smoke.sh --programs DIR                  # prebuilt programs (repeatable); no build
#   scripts/smoke.sh --machines q800 -- --filter 'thread'   # after --: more `mac-run suite` options
#   MANIFEST=../mac-toolbox-rs/smoke/examples.toml scripts/smoke.sh    # another manifest
#
# CLASSIC_MAC_PROJECTS: the folder of the sibling repositories (default: this repository's parent).
# The library (roms/, disks/) is its parent. Results go to target/smoke/ (OUT= names another).
# MAC_RUN_WORK: the parent of the short work folder for QEMU's sockets (default /tmp).
set -eu
here=$(cd "$(dirname "$0")/.." && pwd)
: "${CLASSIC_MAC_PROJECTS:=$(dirname "$here")}"
export CLASSIC_MAC_PROJECTS
manifest=${MANIFEST:-$here/smoke/suite.toml}
out=${OUT:-$here/target/smoke}
toolchain=+classic-mac
machines=q800,os9-ppc,os9-68k
programs=""
while [ $# -gt 0 ]; do
    case "$1" in
        --toolchain) toolchain=$2; shift 2 ;;
        --programs) programs="$programs --programs $2"; shift 2 ;;
        --machines) machines=$2; shift 2 ;;
        --) shift; break ;;
        *) echo "smoke.sh: unknown option $1 (see the header of $0)" >&2; exit 2 ;;
    esac
done
emulator=$CLASSIC_MAC_PROJECTS/mac-toolbox-rs-emulator
library=${CLASSIC_MAC_LIBRARY:-$(dirname "$CLASSIC_MAC_PROJECTS")}
mkdir -p "$out"

if [ -z "$programs" ]; then
    python3 "$here/runner/mac-run" build "$manifest" --toolchain "$toolchain" --out "$out/programs" \
        --machines "$machines" --jobs 2
    programs="--programs $out/programs"

fi
assets=""
[ -d "$emulator" ] && assets="--emulator-dir $emulator"
# QEMU's sockets live in the work folder, so keep its path short (macOS's TMPDIR is too long):
# /tmp unless MAC_RUN_WORK names another parent.
work=$(mktemp -d "${MAC_RUN_WORK:-/tmp}/mac-run.XXXXXX")
trap 'rm -rf "$work"' EXIT
# shellcheck disable=SC2086
python3 "$here/runner/mac-run" suite "$manifest" $programs $assets --library "$library" \
    --machines "$machines" --jobs 2 --nice 15 --work "$work" \
    --out "$out/results" --junit "$out/results/junit.xml" --markdown "$out/results/summary.md" "$@"
