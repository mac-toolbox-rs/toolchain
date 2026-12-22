# The host agent

A system extension for the Mac ("Rust Host Agent", a file of type `INIT`, about 8.4 KB: 5.7 KB
of 68k code, with the debugger stub, and a 2 KB PowerPC code fragment) through which a program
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
the system heap, and the code reaches its data, its functions and `driver.S` PC-relative (`-C
code-model=small -C relocation-model=pic -Z direct-access-external-data=yes`: calls are `jsr
(d16,pc)`, jump tables hold offsets, and there is no GOT; `driver.S` is written the same way, its
table of exception handlers as offsets), so its statics work as an application's and the image
has one absolute address for `start-coderes.S` to relocate, the start code's own jump to `main`.
On PowerPC they are the fragment's data section. The 68k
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
used. The mac-sdk commit that `sources.env` names has `runtime/libc/hostcon.c`, so programs built
with the toolchain call the agent.

## Sizes

| | C (until 2026-12-20) | Rust, first port | Rust |
|---|---|---|---|
| `INIT` 128 (68k) | 6512 bytes | 6188 bytes | 5820 bytes |
| `PPCA` 128 (PowerPC) | 2100 bytes | 2068 bytes | 2084 bytes |
| `agent.bin` | 9088 bytes | 8832 bytes | 8448 bytes |

The first port's 68k code made every call an absolute `jsr` (6 bytes, and an entry in the
relocation table: 100 of them; C: 56). Built position-independent it has one relocation, and
INIT 128 was 5640 bytes; the fixes after the review (below) brought it to 5820: the interrupt
mask around the serial chip's set-up and the instruction-cache flush (88 bytes), and attach and
frame handling that survive damaged input (92 bytes, and 48 in PowerPC, where fixed names had
saved 32). With `opt-level=s` the first port was 6736 and 2372 bytes.

### Fixed after the review (2026-12-20)

All but the first two were in the C agent too.

- Size: the 68k half is position-independent (above).
- The file no longer depends on the rustc commit (fixed names in the traceback tables, above).
- `serial::init` writes the serial chip's registers in pairs through WR0 (the register's number,
  then its value), and the system's interrupt handler for the chip (the mouse on a Plus or SE,
  AppleTalk on the printer port) writes channel A's WR0 too: between a pair it would set a
  register of the modem port. On 68k the interrupts are masked around the pairs. PowerPC code
  runs in user mode and cannot mask them; there the mouse is on ADB.
- The debugger stub writes code as data (gdb's breakpoints with `M`, and its own `TRAP #15` for a
  step over a trap). Before the program goes on it flushes the instruction cache:
  `_FlushCodeCache` where it is implemented, else `_HWPriv`'s FlushInstructionCache, and nothing
  on a 68000 or 68010 or a 64K ROM. On a 68040 that also writes back the data cache.
- A stray `01` byte before a frame no longer loses the frame; a damaged frame (or one of another
  type) in the 60 ticks the host has to answer attach no longer makes attach give up.
- gdb's detach at the stop before `main` lets the program run on (it hung on the stub's
  `TRAP #15`).
- A second start of the stub without an exit in between (a program that attaches twice, or one
  that ended without its exit call) no longer saves the stub's own handlers as the system's
  vectors, and attach gives back the vectors a stub left on by the program before.
- `agent_driver` is declared as the header's first word (it was a byte read as a word), `gestalt`
  is an `unsafe fn`, and `get_mem_fragment` returns its 16-bit result sign-extended, as rustc's
  m68k C convention expects (`signext i16` in the call).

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

All of it was run again with the agent after the review's fixes (8448 bytes), with the same
results, the load addresses aside (the agent's size changed); detach at the stop before `main`
now lets the program run to its exit, on the Plus and on the Quadra 800. And a host that
misbehaves on purpose (a slow answer, damaged and foreign frames, no answer, an answer 0.6 and
1.6 s late, a modem port connected to nothing, all 256 byte values, 5000 bytes in one write,
four threads writing at once, two or four programs in one boot), and gdb sessions with register
and memory writes, ten steps, a read of unmapped memory and a 68000 address error, each run
with this agent and the C one side by side on Mac OS 9 (PowerPC and 68k programs), the Quadra
800 and the Plus: the same output, statuses and frames, but where the fixes change them: with a
stray `01` before each input frame the C agent lost all 24 and this one none; with a damaged
first answer to attach the C agent gave up and this one attached; a program that starts the
stub twice and then exits finds the system's vector 4 again with this agent and the stub's with
the C one. A Plus with no host at all (snow-harness): the program uses its console window, the
screen the same as with the C agent.

Not done: the toolchain ships the agent but not the host's side (the runner above is a
prototype outside this repository); nothing was run on a real Mac (there the line is 57600
bit/s, 8N1, and the frames have a checksum but are not sent again), so the interrupt mask and the
cache flush are checked only by reading the code (the emulators model neither the race nor the
caches); the agent starts no program by itself (the runner puts it in Startup Items); the
debugger stub is in the 68k half only (for PowerPC the runner uses QEMU's gdb server), and the
host cannot interrupt a running program. In PowerPC code the serial chip's set-up is not
protected from an interrupt (above).
