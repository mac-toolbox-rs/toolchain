//! The host agent: a system extension (an INIT, 68k code that also serves PowerPC programs)
//! through which a program on the Mac talks to a computer on the Mac's serial port: its standard
//! output and input, its exit status, and where it was loaded (for a debugger on that computer).
//!
//! The extension is fat. Its INIT resource is 68k code: the loader, the driver's header and a
//! 68k copy of the agent, which is all that a 68k Macintosh uses. Its PPCA resource is this same
//! crate compiled for PowerPC, a code fragment: on a Power Macintosh the loader prepares it
//! (GetMemFragment) and the driver passes each call on to it, through a routine descriptor.
//!
//! The agent keeps the code that every program would otherwise carry. A program holds only the
//! calls: it opens the driver ".RDbg" and makes Control calls ([`control`]). When the driver is
//! not there, or the host does not answer, the program's console is what it was without the
//! agent.
//!
//! The serial port is used directly, by polling the serial chip (the Zilog 8530 that every
//! Macintosh has, at the addresses in the low-memory globals SCCRd and SCCWr), not through the
//! Serial Driver: that works at any interrupt level, which a debugger needs, and Mac OS 9's
//! Serial Driver for PowerPC does nothing in QEMU. While the agent is installed, the modem port
//! is the agent's.
//!
//! The line: 8 data bits, no parity, 1 stop bit, 57600 bit/s. A frame, in either direction:
//!
//! ```text
//!   01 'R' type length(2 bytes, big-endian) payload sum
//! ```
//!
//! where sum is the low byte of the sum of the type, the two length bytes and the payload. A
//! damaged frame, or one of a type that is not awaited, is dropped (not sent again). From the
//! Mac:
//!
//! ```text
//!   'H' version(1) code(1)              the agent was installed (at startup);
//!                                       code 1: 68k, 2: its PowerPC code
//!   'L' version(1) cpu(1) a(4) b(4) name   a program started: cpu 1 is 68k
//!                                       (a: the address of its image), 2
//!                                       PowerPC (a, b: the code address and
//!                                       the TOC of __crt_main). The host
//!                                       answers 'l' within 60 ticks, or
//!                                       first 'w' ("wait for me") and 'l'
//!                                       when it is ready.
//!                                       'l' with a first byte of 1 turns
//!                                       the debugger stub on (stub.rs).
//!   'O' bytes, 'E' bytes                standard output, standard error
//!   'I' max(2)                          the program reads standard input:
//!                                       the host answers 'i' with up to
//!                                       max bytes (none: the end)
//!   'X' status(4)                       the program ended
//! ```
//!
//! The debugger stub (68k so far, [`stub`]) serves gdb's remote protocol in 'g' and 'G' frames.
//!
//! How it is built (build.sh): rustc compiles this crate to one object per processor, as a
//! library, and the SDK's linkers link it, with no `core` library: everything the agent uses of
//! `core` is inlined into the object. A panic, a bounds check that might fail or any
//! formatting would reference a function of `core`, and the link would stop at that undefined
//! symbol. So nothing here can panic, and there is no panic handler.
//!
//! The 68k half is a code resource with no A5 world. Its code and data are one block, which the
//! loader copies into the system heap; the code reaches its data, its functions and driver.S
//! PC-relative (`-C code-model=small -C relocation-model=pic -Z
//! direct-access-external-data=yes`: no GOT, and jump tables of offsets). The only absolute
//! pointer in the image is the SDK start code's own jump to `main`, which the start code
//! (start-coderes.S) relocates where the block is. So statics work there as in an application,
//! and on PowerPC they are the fragment's data section.
#![no_std]
#![cfg_attr(target_arch = "m68k", feature(asm_experimental_arch))]

mod control;
mod global;
mod serial;

#[cfg(target_arch = "m68k")]
mod loader;
#[cfg(target_arch = "m68k")]
mod stub;
#[cfg(target_arch = "m68k")]
mod toolbox;

pub use control::agent_control;

/// The protocol's version, in 'H' and 'L'.
const VERSION: u8 = 1;
