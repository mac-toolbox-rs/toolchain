# The host agent

A system extension for the Mac ("Rust Host Agent", a file of type `INIT`, about 9 KB: 6.2 KB of
68k code, with the debugger stub, and a 2 KB PowerPC code fragment) through which a program
talks to a computer on the Mac's modem port: its standard output, error and input, its exit
status, and where it was loaded, which a debugger on that computer needs. The agent holds the
code; a program holds only the calls (the C library's `hostcon.c`, about 300 bytes), so a
program is the same size with and without a host, and runs as before on a Mac without the
agent.

- `src/`: the agent, a `no_std` Rust crate. `lib.rs` has the protocol; `control.rs` the
  driver's Control calls (attach 100, write 101, read 102, exit 103); `serial.rs` the serial
  chip and the frames; `loader.rs` (68k) what runs at startup; `stub.rs` (68k) the debugger
  stub; `toolbox.rs` (68k) the few traps and low-memory globals the loader uses; `global.rs`
  the statics they share.
- `driver.S`: what stays in assembly: the header of the device driver `.RDbg` (how a program
  finds the agent: `OpenDriver`, no Gestalt, so that it works before System 6.0.4) and its
  Control routine, which passes a call to the 68k agent or through a routine descriptor to the
  PowerPC one; the glue of `GetMemFragment` (a dispatch trap with seven Pascal arguments); and
  for the debugger stub the exception handlers (which save the registers and return with
  `rte`), the memory copy that survives a bus error (it resets the stack pointer), `TRAP #15`
  and `_ExitToShell`. These need registers and instructions that Rust cannot name.
- `build.sh`: builds `out/agent.bin` (MacBinary) with a rustc (`RUSTC`), clang-retro's clang,
  `pef-ld` and the Mac SDK; `pack.py` puts the two halves in one file. Its dates are
  `SOURCE_DATE_EPOCH` (0 unless set), and rustc is given no path of the machine, so the file is
  the same whatever the host and the folder it is built in.

How it is built. rustc compiles the crate as a library to one object per processor
(`--emit obj`, `opt-level=z`, one codegen unit, `panic=abort`), and the same tools as before
link it: the SDK's `macapp.py --code-resource INIT,128` with `driver.S` for 68k (the SDK's
`start-coderes.S` first), `pef-ld --entry agent_control` for PowerPC, and `pack.py`. The objects
are linked without `core`: what the agent uses of it is inlined, and anything else (a panic, a
bounds check that might fail, formatting, `memcpy`) would be an undefined symbol, which stops
the link. So the agent has no panic handler and no formatting, and allocates nothing. The 68k
code resource has no A5 world: its code and data are one block, which the loader copies into
the system heap, and the code reaches its data PC-relative (`-C code-model=small`, as clang's
default; `start-coderes.S` relocates the remaining absolute addresses, such as calls), so its
statics work as an application's. On PowerPC they are the fragment's data section. The 68k
traps are `asm!` (`asm_experimental_arch`; build.sh sets `RUSTC_BOOTSTRAP`). The PowerPC half is
compiled with `-Z function-sections=no`: one code csect, as clang makes it (a csect per function
is aligned to 32 bytes).

The toolchain ships it as `share/classic-mac/agent.bin`: `scripts/build-agent.sh` builds it
with a rustc (`--rustc`; by default the rustup toolchain `classic-mac`'s), the toolchain's clang
and `pef-ld` and the SDK of `sources.env`, and checks it (`scripts/check-agent.py`: type
`INIT`, creator `RDbg`, the resources `INIT` 128 and a PEF container in `PPCA` 128).
`build-toolchain.sh` builds it with its stage 1 compiler as soon as that is built (or takes
`--agent FILE`) and copies it into the toolchain. It is in the `rustc` component, so a rustup
install and the one-folder download both have it, at
`$(rustc +classic-mac --print sysroot)/share/classic-mac/agent.bin`. `scripts/package.py`
refuses a toolchain without it and stops when two hosts' agents differ, and
`scripts/test-toolchain.sh` checks the installed one. The file does not depend on the rustc
commit either: the PowerPC traceback tables name the functions that stay out of line, which have
fixed names (`src/serial.rs`), since a mangled name holds the crate's hash and that changes with
the rustc version; `pack.py` stops when a mangled name gets into the file. Built with two
different version strings (`RUSTC_FORCE_RUSTC_VERSION`), the file is the same.

The extension is fat: the crate is compiled for both processors. The resource `INIT` 128 is
the 68k half: the loader, the driver's header and the agent, which is all that a 68k Mac
uses. The resource `PPCA` 128 is the agent as a PowerPC code fragment. On a Power Macintosh
(Gestalt `sysa`) the loader prepares it with `GetMemFragment` in the system heap, and the
driver's Control routine passes each call to it through a routine descriptor; the agent's
first frame says which code runs. It uses the serial chip directly, by polling, not the Serial
Driver: that works at any interrupt level, and Mac OS 9's Serial Driver does nothing in QEMU.

Install it in the Extensions folder (System 7 and later) or in the System Folder (before). The
host's side is, for now, the prototype `toolchain-macos9/test-programs/rust-std/tools/mac-run.py`,
a runner for `cargo run`; that folder's README ("cargo run and the host agent") has how it is
used. `sources.env` names mac-sdk a81355b, which has `runtime/libc/hostcon.c`, so programs built
with the toolchain call the agent.

## Sizes

| | C (until 2026-12-20) | Rust |
|---|---|---|
| `INIT` 128 (68k) | 6512 bytes | 6188 bytes |
| `PPCA` 128 (PowerPC) | 2100 bytes | 2068 bytes |
| `agent.bin` | 9088 bytes | 8832 bytes |

68k: 4254 bytes of code (C: 4752), about 950 bytes of data and buffers as before, and a relocation
table of 100 addresses (C: 56; each call is an absolute `jsr`, and `opt-level=z` makes more of
them). With `opt-level=s` the agent was 6736 and 2372 bytes.

## Tested (2026-12-20)

With `mac-run.py --agent`, the stage 1 compiler of rust-lang-rust and the C library of
`toolchain-macos9/test-programs/rust-std/clib`, each against the C agent of the commit before:
a std program that writes to standard output and error, flushes a line without a newline,
reads a line from standard input and exits with status 3, on the main thread on Mac OS 9
(PowerPC; the agent runs its PowerPC code), the same from a std thread (an MP task) on Mac OS 9,
the 68k program on Mac OS 9 (served by the PowerPC code), on the Quadra 800 (System 7.6.1, the
68k code, main thread and a cooperative thread) and on the Macintosh Plus with System 3.0 in
stock Snow: the same output, status and load addresses as with the C agent. The same programs
without the agent (`run-std-test.py`, on all three machines): they run with their console
window as before. The debugger stub, through gdb on the Plus and on the Quadra 800: the stop
before `main`, the registers, memory read and written, a register written, a breakpoint by
name, a step, a step over the `_Control` trap (which runs the whole call), a fault
(`SIGILL` with the backtrace), kill, and detach at a breakpoint: as with the C agent.

Not done: the toolchain ships the agent but not the host's side (the runner above is a
prototype outside this repository); nothing was run on a real Mac (there the line is 57600
bit/s, 8N1, and the frames have a checksum but are not sent again); the agent starts no program
by itself (the runner puts it in Startup Items); the debugger stub is in the 68k half only (for
PowerPC the runner uses QEMU's gdb server), and the host cannot interrupt a running program. A
detach at the stop before `main` leaves the program at the stub's `TRAP #15` with the vectors
given back, so it does not go on (as with the C agent).
