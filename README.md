# rust-classic-mac-toolchain

Rust for classic Mac OS, as a toolchain you download: `rustc`, `cargo` and the standard library
for

| Target | Machines | Output |
|---|---|---|
| `powerpc-apple-macos9` | Power Macintosh, System 7.1.2 to Mac OS 9 | a PEF application |
| `m68k-apple-macos` | 68k Macintosh, System 1 to Mac OS 8.1 (std: a Plus with 1 MB and System 3.0 or later), and Power Macintoshes in the 68k emulator | a `CODE` application |

for these hosts: macOS on Apple silicon (`aarch64-apple-darwin`), Linux on x86-64
(`x86_64-unknown-linux-gnu`) and Linux on ARM (`aarch64-unknown-linux-gnu`, glibc 2.35 or later
for both).

This repository holds no compiler source. It names one commit of each source repository
(`sources.env`), builds them into a toolchain (`scripts/`), and publishes the result
(`.github/workflows/toolchain.yml`).

## Install

You need [rustup](https://rustup.rs); nothing else.

### As the toolchain `classic-mac`

```bash
curl -fsSL https://raw.githubusercontent.com/mac-toolbox-rs/toolchain/main/install.sh | sh
```

This downloads the latest release for your machine, unpacks it under
`~/.local/share/rust-classic-mac` and links it into rustup. Run it again to update.

```bash
cargo new hello && cd hello
cargo +classic-mac build --release --target powerpc-apple-macos9
cargo +classic-mac build --release --target m68k-apple-macos
```

### From a rustup dist server

The `dist` branch of this repository is a rustup dist server with one channel, `nightly`:

```bash
export RUSTUP_DIST_SERVER=https://raw.githubusercontent.com/mac-toolbox-rs/toolchain/dist
rustup toolchain install nightly-<date> --profile minimal --no-self-update \
    --target powerpc-apple-macos9 --target m68k-apple-macos
```

(`<date>` is the date of a [release](https://github.com/mac-toolbox-rs/toolchain/releases)).
`rustup target add`, `rustup update` and a `rust-toolchain.toml` work as for any toolchain, as
long as `RUSTUP_DIST_SERVER` is set whenever rustup downloads.

rustup has no way to give a channel of another server a name of its own, so the toolchain is
installed under the name that Rust's own nightly of that date would have
(`nightly-<date>-aarch64-apple-darwin`), and plain `nightly` would take the place of Rust's
nightly. Install a dated toolchain, in a shell where the variable is set only for that command,
or use the `classic-mac` install above, which has no such clash.

## clang alone

For programs in C and C++, each [release](https://github.com/mac-toolbox-rs/toolchain/releases) also has
`clang-classic-mac-nightly-<host>.tar.xz`: clang, the linkers `pef-ld` (PowerPC) and `code-ld` (68k), and `llvm-ar`, `llvm-nm`,
`llvm-ranlib`, `llvm-objcopy` and `llvm-strip`, in one folder. It has no headers or libraries of the Mac: those are in
[mac-sdk](https://github.com/mac-toolbox-rs/mac-sdk), whose scripts build the C library with this clang. `sources.env` in the
folder names the commits of the SDK and of picolibc that the release was made with.

## What a build gives you

```
target/powerpc-apple-macos9/release/hello        the application, with its resource fork where
                                                 the file system has one (macOS)
target/powerpc-apple-macos9/release/hello.bin    the same as MacBinary: copy this one to a Mac
                                                 or an emulator (it survives any file system)
target/powerpc-apple-macos9/release/hello.xcoff  the debug file (hello.elf for 68k): the symbols and,
                                                 in a build with debug information, the DWARF, for
                                                 gdb on this computer. The program holds neither.
                                                 MAC_DEBUG_FILE=0 leaves it out.
```

Programs use the standard library as on any target (`println!`, `std::fs`, `std::thread`,
`std::net`), or `#![no_std]` with the Toolbox bindings of
[mac-toolbox-rs](https://github.com/mac-toolbox-rs/mac-toolbox-rs). The targets' default is
`panic = "abort"`.

On Mac OS 8.6 and later a PowerPC program whose own code calls no Toolbox function runs its
`main` in a preemptive task (Multiprocessing Services), so that it does not stop the other
applications while it computes. A program that uses the Toolbox, `dlopen`, or `longjmp` together
with signal handlers keeps `main` on the main thread; the linker decides.

Options for the linker go through rustc, for example in `.cargo/config.toml`:

```toml
[target.powerpc-apple-macos9]
rustflags = ["-C", "link-arg=--mac-creator=HELO", "-C", "link-arg=--mac-size=4096"]
```

`--mac-name`, `--mac-creator`, `--mac-type`, `--mac-size` (the memory partition, in KiB),
`--mac-min-size`, `--mac-high-level-events=0` (the program takes no Apple events, such as the Finder's
"open documents" and "quit"; without it, it does), `--mac-stack` and `--mac-stack-paint`, and for a program that uses std the
C library's memory plan: `--mac-pool`, `--mac-pool-min`, `--mac-toolbox`, `--mac-threads`,
`--mac-thread-stack`, `--mac-proxies`, `--mac-overflow-max` and `--mac-mem-flags` (the linker
then computes the partition from them). `linker/src/main.rs` describes them and the
environment variables that do the same for a whole build.

## The host agent

The toolchain comes with the host agent, `share/classic-mac/agent.bin` in the toolchain's
folder:

```bash
ls "$(rustc +classic-mac --print sysroot)/share/classic-mac/agent.bin"
```

(For a toolchain installed from the dist server, name it instead: `+nightly-<date>`.)

It is a system extension for the Mac ("Rust Host Agent", about 9 KB, for 68k Macs and Power
Macintoshes alike) through which a program's standard output, error and input and its exit
status reach a computer on the Mac's modem port. A program needs nothing for it: its C library
calls the agent when it is there and uses its own console otherwise (the calls are the SDK's
`runtime/libc/hostcon.c`; the SDK commit that `sources.env` names has it). The file is MacBinary;
copy it to the Mac decoded, for example onto a disk image with hfsutils
(`hcopy -m agent.bin ":System Folder:Extensions:Rust Host Agent"`) or with a MacBinary-aware
transfer, put it in the Extensions folder (System 7 and later) or the System Folder (earlier
systems) and restart. The line is 57600 bit/s, 8N1. The host's side, a runner for `cargo run`,
is not in the toolchain yet; `agent/README.md` describes the agent and what was tested.

## What is in the toolchain

```
bin/rustc, rustdoc, cargo            Rust with the classic Mac OS targets, LLVM linked in
lib/rustlib/<host>/bin/pef-ld        rustc's linker for PowerPC and
lib/rustlib/<host>/bin/code-ld       for 68k: the driver of linker/, which adds the start code,
                                     the C library and the program's resources and links with
                                     lld (mac-link/lld: LLVM's lld with a PEF and a
                                     CODE-resource linker)
lib/rustlib/<target>/lib             the standard library
lib/rustlib/<target>/lib/self-contained
                                     the C library the standard library runs over (picolibc
                                     and the clang-retro Mac SDK's Mac layer), libunwind.a,
                                     the C headers and the 68k start code
share/classic-mac/agent.bin          the host agent (agent/, MacBinary), the same file for
                                     every host
share/doc/classic-mac                BUILD-INFO.txt (the commits it was built from) and licences
```

## Sources

| | Repository | What it adds |
|---|---|---|
| Rust | [mac-toolbox-rs/rust](https://github.com/mac-toolbox-rs/rust) | the targets, `extern "pascal"`, the standard library's port |
| libc crate | [mac-toolbox-rs/libc](https://github.com/mac-toolbox-rs/libc) | a classic Mac OS module |
| LLVM, clang, lld | [mac-toolbox-rs/llvm](https://github.com/mac-toolbox-rs/llvm), a fork of [clang-retro/llvm](https://github.com/clang-retro/llvm) | the native linkers `pef-ld` and `code-ld`, on clang-retro's 68k and PowerPC Mac targets |
| Mac SDK | [mac-toolbox-rs/mac-sdk](https://github.com/mac-toolbox-rs/mac-sdk), a fork of [clang-retro/mac-sdk](https://github.com/clang-retro/mac-sdk) | C library changes the standard library needs |
| picolibc | [mac-toolbox-rs/picolibc](https://github.com/mac-toolbox-rs/picolibc) | a fork of clang-retro/picolibc with one fix (data written after `fflush(NULL)`) |

`agent/` is the host agent's source, in Rust (a `no_std` crate, with its driver header and
exception entries in assembly); `scripts/build-agent.sh` builds it with the toolchain's rustc
(`--rustc`), clang and `pef-ld` and the SDK's tools, and `scripts/check-agent.py` checks a built
one.

`linker/` is the linker driver, a Rust port of `tools/mac_link.py` of mac-toolbox-rs (which
also links from a source tree of the SDK and for A/UX). A patch in `patches/clib` is applied to a
copy of the SDK while the C library is built; there are none at present, because the changes are in
the forks.

## Building it yourself

```bash
sh scripts/fetch-sources.sh src
sh scripts/build-llvm.sh src/llvm llvm-build llvm-install        # about an hour
sh scripts/build-toolchain.sh --src src --llvm llvm-install --out toolchain    # and the agent
sh scripts/test-toolchain.sh toolchain test-work
rustup toolchain link classic-mac "$PWD/toolchain"
```

Needs git, Python 3, CMake, Ninja, Meson, curl and a C++ compiler. `scripts/package.py` makes
the downloads and the rustup channel manifest from the result.

## Smoke tests

`runner/` is `mac-run`, which runs programs unattended in QEMU and judges them (the exit status
and output through the host agent, the return to the Finder, or a text in RAM). The
**Smoke** workflow builds the standard library and runtime programs of `smoke/suite.toml`
(`smoke/programs/`) with the toolchain of each finished Toolchain run (or the latest release) and
runs them on QEMU's Quadra 800 with the Quadra 650 ROM and the "System 7.5.3 (Run) HD" that the
emulator site (https://mac-toolbox-rs.github.io/emulator/) hosts. mac-toolbox-rs runs its
examples the same way, through the reusable `smoke-run.yml`. Locally:

```bash
scripts/smoke.sh                       # the q800, and Mac OS 9.2.1 (PowerPC and 68k) from the
                                       # classic-mac library's install CD
scripts/smoke.sh --machines q800 --toolchain live -- --filter thread
```

`runner/README.md` describes the machines, the manifests, the verdicts and the Mac OS 9 image CI
would need (`SMOKE_OS9=hosted` then adds the Mac OS 9 rows).

## Releasing

Run the **Toolchain** workflow (Actions, "Run workflow") with **publish** ticked. It builds
LLVM for each host (kept in the cache per LLVM commit), then the three toolchains (each with
the host agent, which its stage 1 compiler builds) and tests them (the three hosts' agents must
be the same file),
creates the release `nightly-<date>` and updates the `dist` branch. To release newer sources,
change the commits in `sources.env` first.

## Licence

The scripts and the linker driver in this repository: MIT or Apache-2.0, at your option. The
toolchain itself holds software under several licences; `share/doc/classic-mac/licenses` in it
lists them.
