# The host agent

A system extension for the Mac ("Rust Host Agent", a file of type `INIT`, about 5 KB: 2.8 KB of 68k code and a 2 KB PowerPC code fragment) through
which a program talks to a computer on the Mac's modem port: its standard output, error and
input, its exit status, and where it was loaded, which a debugger on that computer needs.
The agent holds the code; a program holds only the calls (the C library's `hostcon.c`,
about 300 bytes), so a program is the same size with and without a host, and runs as before
on a Mac without the agent.

- `agent.c`: the extension, with the protocol and the driver's calls at its top.
- `driver.S`: the header of its device driver `.RDbg`, which is how a program finds it
  (`OpenDriver`; no Gestalt, so that it can work before System 6.0.4).
- `build.sh`: builds `out/agent.bin` (MacBinary) with clang-retro's clang, `pef-ld` and the
  Mac SDK; `pack.py` puts the two halves in one file.

The extension is fat: `agent.c` is compiled for both processors. The resource `INIT` 128 is
the 68k half: the loader, the driver's header and the agent, which is all that a 68k Mac
uses. The resource `PPCA` 128 is the agent as a PowerPC code fragment. On a Power Macintosh
(Gestalt `sysa`) the loader prepares it with `GetMemFragment` in the system heap, and the
driver's Control routine passes each call to it through a routine descriptor; the agent's
first frame says which code runs. It uses the serial chip directly, by polling, not the Serial Driver: that works at
any interrupt level, and Mac OS 9's Serial Driver does nothing in QEMU.

Install it in the Extensions folder (System 7 and later) or in the System Folder (before). The host's side is, for now, the
prototype `toolchain-macos9/test-programs/rust-std/tools/mac-run.py`, a runner for
`cargo run`; that folder's README ("cargo run and the host agent") has how it is used and
what was run.

Not done: the toolchain does not ship the agent yet (`scripts/` neither build nor package
it); nothing was run on a real Mac (there the line is 57600 bit/s, 8N1, and the frames have
a checksum but are not sent again; on a Macintosh Plus with System 3.0 in stock Snow it
runs, from the System Folder); the agent starts no
program by itself (the runner puts it in Startup Items); the debugger stub is in the 68k half
only (run on a Macintosh Plus in Snow and on a Quadra 800 in QEMU; for PowerPC the runner
uses QEMU's gdb server), and the host cannot interrupt a running program.
