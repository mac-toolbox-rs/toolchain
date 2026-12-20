//! The debugger stub (68k): gdb's remote protocol, without its framing. The host takes a packet
//! "$text#sum" from gdb, acknowledges it and sends text in a 'g' frame; the stub answers with a
//! 'G' frame, which the host wraps for gdb.
//!
//! The stub takes the processor's exception vectors for the errors, for trace and for TRAP #15
//! (gdb's breakpoint on 68k) while a program is being debugged, and stops the program once at
//! its start. Stopped, it sends 'G' "Snn" (a signal number) and then answers g and G (the
//! registers d0-d7, a0-a7, sr, pc), m and M (memory), c, s, k and D; anything else gets an empty
//! answer, which tells gdb to do without. A step over a Toolbox or system trap runs the trap
//! whole: the trap dispatcher drops the trace bit.
//!
//! driver.S has the exception handlers: each saves the registers and calls [`stub_enter`].

use crate::control::ATTACHED;
use crate::global::Global;
use crate::serial;
use crate::toolbox as tb;

unsafe extern "C" {
    /// The first exception handler (driver.S).
    fn exc_2();
    /// Where each handler is, from exc_2, in the order of VECTORS (driver.S).
    static exc_offsets: [u16; 9];
    /// Copies bytes; -1 when the memory is not there (a bus error), else 0 (driver.S).
    fn stub_copy(dst: *mut u8, src: *const u8, n: i32) -> i32;
    /// A TRAP #15 (driver.S).
    fn stub_break();
    /// _ExitToShell (driver.S).
    fn stub_exit();
}

/// The vectors the stub takes: bus and address error, illegal instruction, zero divide, CHK,
/// TRAPV, privilege violation, trace, TRAP #15.
const VECTORS: [u8; 9] = [2, 3, 4, 5, 6, 7, 8, 9, 47];
const TRAP15: u16 = 0x4E4F;
const DIGITS: &[u8; 16] = b"0123456789abcdef";

static DEBUGGING: Global<bool> = Global::new(false);
static OLD_VECTORS: [Global<u32>; 9] = [const { Global::new(0) }; 9];
/// The interrupt level a step started at.
static STEP_LEVEL: Global<u8> = Global::new(0);
/// The breakpoint of a step over a trap (0: none), and the word it took the place of.
static STEP_AT: Global<u32> = Global::new(0);
static STEP_WORD: Global<u16> = Global::new(0);
/// A packet from gdb, and the answer.
static BUF: Global<[u8; 560]> = Global::new([0; 560]);
/// Memory read or written.
static TMP: Global<[u8; 256]> = Global::new([0; 256]);

/// What driver.S saved on the stack before it called stub_enter; the processor's exception frame
/// follows.
#[repr(C)]
pub struct Saved {
    d: [u32; 8],
    a: [u32; 7],
    vector: u16,
}
const _: () = assert!(size_of::<Saved>() == 62); // as driver.S pushes it

/// Takes the vectors (on), or gives the old ones back. Taken twice, it keeps the vectors it found
/// the first time, not its own.
fn hooks(on: bool) {
    let taken = DEBUGGING.get();
    for i in 0..VECTORS.len() {
        let at = VECTORS[i] as usize * 4;
        // SAFETY: the exception vectors are long words of low memory, and exc_offsets is
        // driver.S's table of the handlers, which stay (this block is in the system heap).
        unsafe {
            if on {
                if !taken {
                    OLD_VECTORS[i].set(tb::low(at));
                }
                tb::set_low(at, exc_2 as *const () as usize as u32 + exc_offsets[i] as u32);
            } else if taken {
                tb::set_low(at, OLD_VECTORS[i].get());
            }
        }
    }
    DEBUGGING.set(on);
}

/// Turns the stub on and stops the program at once, in the attach call, before its main.
pub fn start() {
    hooks(true);
    // SAFETY: TRAP #15 goes to the stub's handler, just installed, which returns after it.
    unsafe { stub_break() };
}

/// The program ended: gives the vectors back.
pub fn stop() {
    hooks(false);
}

/// Copies memory that may not be there: false when it is not (a bus error, which stub_copy
/// catches).
///
/// # Safety
/// It reads and writes wherever it is told, as a debugger does: the program's memory, at the
/// debugger's request, or the stub's own breakpoint.
unsafe fn copy(dst: *mut u8, src: *const u8, n: usize) -> bool {
    // SAFETY: as the caller said.
    unsafe { stub_copy(dst, src, n as i32) == 0 }
}

/// # Safety
/// As for [`copy`].
unsafe fn read_word(at: u32) -> Option<u16> {
    let mut w = [0u8; 2];
    // SAFETY: as the caller said; w is ours.
    unsafe { copy(w.as_mut_ptr(), at as usize as *const u8, 2) }.then(|| u16::from_be_bytes(w))
}

/// # Safety
/// As for [`copy`].
unsafe fn write_word(at: u32, w: u16) -> bool {
    // SAFETY: as the caller said.
    unsafe { copy(at as usize as *mut u8, w.to_be_bytes().as_ptr(), 2) }
}

fn hex_digit(c: u8) -> Option<u32> {
    match c {
        b'0'..=b'9' => Some((c - b'0') as u32),
        _ => match c | 0x20 {
            c @ b'a'..=b'f' => Some((c - b'a' + 10) as u32),
            _ => None,
        },
    }
}

/// A packet being read.
struct Packet<'a> {
    text: &'a [u8],
    at: usize,
}

impl Packet<'_> {
    /// The next character (0 past the end), and steps over it.
    fn next(&mut self) -> u8 {
        let c = self.text.get(self.at).copied().unwrap_or(0);
        self.at += 1;
        c
    }

    /// A hexadecimal number (0 when there is none), and the character after it.
    fn number(&mut self) -> u32 {
        let mut v = 0;
        while let Some(d) = self.text.get(self.at).copied().and_then(hex_digit) {
            v = (v << 4) | d;
            self.at += 1;
        }
        self.at += 1;
        v
    }

    /// A byte as two hexadecimal digits.
    fn byte(&mut self) -> u8 {
        let hi = hex_digit(self.next()).unwrap_or(0xFF);
        let lo = hex_digit(self.next()).unwrap_or(0xFF);
        ((hi << 4) | lo) as u8
    }

    fn word(&mut self) -> u32 {
        u32::from_be_bytes([self.byte(), self.byte(), self.byte(), self.byte()])
    }
}

/// An answer being written.
struct Answer<'a> {
    buf: &'a mut [u8],
    len: usize,
}

impl Answer<'_> {
    fn push(&mut self, c: u8) {
        if let Some(slot) = self.buf.get_mut(self.len) {
            *slot = c;
            self.len += 1;
        }
    }

    fn hex(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.push(DIGITS[(b >> 4) as usize]);
            self.push(DIGITS[(b & 15) as usize]);
        }
    }

    fn send(self) {
        serial::send(b'G', self.buf.get(..self.len).unwrap_or(&[]), &[]);
    }
}

/// Sends a short answer.
fn reply(text: &[u8]) {
    serial::send(b'G', text, &[]);
}

/// The program stopped: talk to the debugger until it says to go on.
///
/// # Safety
/// Only driver.S's exception handlers call it, with the registers they saved, followed by the
/// processor's exception frame.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn stub_enter(s: *mut Saved) {
    const SIZES: [u8; 16] = [8, 8, 12, 12, 16, 8, 8, 60, 8, 20, 32, 92, 8, 8, 8, 8];
    let frame = s.wrapping_add(1) as *mut u16;
    // SAFETY: driver.S's saved registers, which stay for the call.
    let s = unsafe { &mut *s };
    let vector = s.vector;
    // SAFETY: CPUFlag is a byte of low memory.
    let (srp, size) = if unsafe { tb::low::<u8>(tb::CPU_FLAG) } == 0 {
        // A 68000: its frames have no format word, and a bus or address error's has 8 bytes
        // more before the sr.
        if vector == 2 || vector == 3 { (frame.wrapping_add(4), 14) } else { (frame, 6) }
    } else {
        // SAFETY: a 68010's frame and later ones: sr, pc, then the format and vector word.
        (frame, SIZES[(unsafe { *frame.add(3) } >> 12) as usize] as u32)
    };
    // SAFETY: the frame's sr and pc (a long word at an even address, as a 68k reads it), apart
    // from the saved registers and from each other.
    let (sr, pc) = unsafe { (&mut *srp, &mut *(srp.add(1) as *mut u32)) };
    let sp = frame as u32 + size;
    *sr &= 0x7FFF; // trace off
    // A step that an interrupt got in front of: this trace is in the interrupt's handler (QEMU's
    // 68040 traces there). Let it run: when it returns to the program, the program's own sr has
    // the trace bit still.
    if vector == 9 && ((*sr >> 8) & 7) as u8 > STEP_LEVEL.get() {
        return;
    }
    if STEP_AT.get() != 0 {
        // SAFETY: the stub's own breakpoint of a step over a trap, which it takes out.
        unsafe { write_word(STEP_AT.get(), STEP_WORD.get()) };
        STEP_AT.set(0);
    }
    // gdb wants a breakpoint's own address, not the one after the trap.
    if vector == 47 {
        *pc -= 2;
    }
    let sig: u8 = match vector {
        9 | 47 => 5, // SIGTRAP
        4 | 8 => 4,  // SIGILL
        5 => 8,      // SIGFPE
        2 | 3 => 10, // SIGBUS
        _ => 6,      // SIGABRT
    };
    reply(&[b'S', DIGITS[(sig >> 4) as usize], DIGITS[(sig & 15) as usize]]);
    // SAFETY: the stub is entered once at a time (the handlers mask the interrupts, and a fault
    // of its own memory access goes back to stub_copy), and nothing else uses its buffers.
    let (buf, tmp) = unsafe { (BUF.borrow_mut(), TMP.borrow_mut()) };
    loop {
        let Some((b'g', n)) = serial::receive(buf, 0) else { continue };
        let mut p = Packet { text: buf.get(..n as usize).unwrap_or(&[]), at: 0 };
        // Each reads the request whole before the answer takes the buffer.
        match p.next() {
            b'g' => {
                let mut answer = Answer { buf, len: 0 };
                for &r in s.d.iter().chain(&s.a).chain(&[sp, *sr as u32, *pc]) {
                    answer.hex(&r.to_be_bytes());
                }
                answer.send();
            }
            b'G' => {
                for r in s.d.iter_mut().chain(&mut s.a) {
                    *r = p.word();
                }
                p.word(); // the stack pointer stays
                *sr = p.word() as u16;
                *pc = p.word();
                reply(b"OK");
            }
            b'm' => {
                let addr = p.number();
                let tmp = &mut tmp[..p.number().min(256) as usize];
                let mut answer = Answer { buf, len: 0 };
                // SAFETY: gdb reads the program's memory.
                if unsafe { copy(tmp.as_mut_ptr(), addr as usize as *const u8, tmp.len()) } {
                    answer.hex(tmp);
                    answer.send();
                } else {
                    reply(b"E01");
                }
            }
            b'M' => {
                let addr = p.number();
                let tmp = &mut tmp[..p.number().min(256) as usize];
                for b in tmp.iter_mut() {
                    *b = p.byte();
                }
                // SAFETY: gdb writes the program's memory (a variable, a breakpoint).
                let ok = unsafe { copy(addr as usize as *mut u8, tmp.as_ptr(), tmp.len()) };
                reply(if ok { b"OK" } else { b"E01" });
            }
            command @ (b's' | b'c' | b'D') => {
                // A trap that is still there is not gdb's (it takes its own out before it goes
                // on or detaches): the stop at the program's start. Go past it.
                // SAFETY: the program's code, at its pc.
                if unsafe { read_word(*pc) } == Some(TRAP15) {
                    *pc += 2;
                }
                if command == b'D' {
                    reply(b"OK");
                    hooks(false);
                    break;
                }
                if command == b'c' {
                    break;
                }
                // The trap dispatcher forgets the trace bit, so a step at a trap word is a
                // breakpoint after it. In ROM that cannot be written.
                // SAFETY: as above.
                if unsafe { read_word(*pc) }.is_some_and(|w| w & 0xF000 == 0xA000) {
                    let at = *pc + 2;
                    // SAFETY: the next instruction, where the breakpoint goes.
                    if let Some(w) = unsafe { read_word(at) } {
                        // SAFETY: as above; the stub takes it out at the next stop.
                        if unsafe { write_word(at, TRAP15) && read_word(at) == Some(TRAP15) } {
                            STEP_AT.set(at);
                            STEP_WORD.set(w);
                            break;
                        }
                    }
                }
                *sr |= 0x8000;
                STEP_LEVEL.set(((*sr >> 8) & 7) as u8);
                break;
            }
            b'k' => {
                hooks(false);
                ATTACHED.set(false);
                *pc = stub_exit as *const () as usize as u32;
                break;
            }
            _ => reply(b""),
        }
    }
    // Before the program goes on: gdb's breakpoints (M) and the stub's own (a step over a trap)
    // are written as data, and taken out the same way.
    tb::flush_code_cache();
}
