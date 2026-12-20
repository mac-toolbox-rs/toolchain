//! The modem port, by polling the serial chip, and the protocol's frames.
//!
//! The functions that stay out of line in the PowerPC code have fixed names there
//! (`export_name`, and `inline(never)` to keep it so): PowerPC traceback tables
//! hold the function's name, and a mangled name holds the crate's hash, which changes with the
//! rustc version. With fixed names agent.bin does not depend on the compiler's commit; build.sh
//! stops when a mangled name gets into it.

use core::ptr;

/// Low-memory globals: the serial chip's read and write base addresses, and the tick count.
const SCC_RD: usize = 0x1D8;
const SCC_WR: usize = 0x1DC;
const TICKS: usize = 0x16A;
/// Channel A (the modem port): its control and data registers, from the base addresses.
const CTL: usize = 2;
const DATA: usize = 6;

/// Ticks (1/60 s) that a byte of a frame may take before the frame is given up.
const BYTE_WAIT: u32 = 60;

#[inline(always)]
pub fn ticks() -> u32 {
    // SAFETY: Ticks is a long word of low memory, which every Mac has (on Mac OS 9 too: low
    // memory is mapped for PowerPC code); the system changes it at interrupt time.
    unsafe { ptr::read_volatile(TICKS as *const u32) }
}

#[inline(always)]
fn read(reg: usize) -> u8 {
    // SAFETY: SCCRd holds the address of the serial chip's read registers, set up by the system
    // at startup; the register is read in place.
    unsafe { ptr::read_volatile((*(SCC_RD as *const *const u8)).add(reg)) }
}

#[inline(always)]
fn write(reg: usize, value: u8) {
    // SAFETY: as for read, with SCCWr, the chip's write registers.
    unsafe { ptr::write_volatile((*(SCC_WR as *const *mut u8)).add(reg), value) }
}

/// Masks the interrupts (68k), and gives the status register to put back with [`unmask`]. A
/// register of the chip is written in two steps, its number to WR0 and then its value; the
/// system's interrupt handler for the chip (the mouse on a Macintosh Plus or SE, AppleTalk on the
/// printer port) also writes channel A's WR0, to read RR3, and between the two steps it would
/// take the number written here for its own and write a register of the modem port.
#[cfg(target_arch = "m68k")]
#[inline(always)]
fn mask() -> u16 {
    let sr: u16;
    // SAFETY: the Mac runs in supervisor mode, where the status register may be read and set.
    // move.w %sr, %d0 and ori.w #0x0700, %sr as words: LLVM's assembler has no ori to sr, and
    // with no processor named it encodes move.w %sr, %d0 as move.w %d0, %d0.
    unsafe { core::arch::asm!(".short 0x40C0", ".short 0x007C, 0x0700", out("d0") sr) };
    sr
}

#[cfg(target_arch = "m68k")]
#[inline(always)]
fn unmask(sr: u16) {
    // SAFETY: as for mask, with the status register that mask gave.
    unsafe { core::arch::asm!("move.w {0}, %sr", in(reg_data) sr) };
}

// PowerPC code runs in user mode and cannot mask the interrupts. A Power Macintosh's mouse is on
// ADB, so only AppleTalk on the printer port could get in between there.
#[cfg(not(target_arch = "m68k"))]
fn mask() -> u16 {
    0
}

#[cfg(not(target_arch = "m68k"))]
fn unmask(_: u16) {}

/// Sets the port up. It leaves the interrupt registers as they are: on a Macintosh Plus the mouse
/// comes in through them.
pub fn init() {
    const REGS: [u8; 14] = [
        4, 0x44, // x16 clock, 1 stop bit, no parity
        3, 0xC1, // receive 8 bits, on
        5, 0xEA, // DTR, send 8 bits, on, RTS
        11, 0x50, // both clocks from the baud rate generator
        12, 0x00, 13, 0x00, // 57600 bit/s from 3.6864 MHz
        14, 0x01, // the generator on
    ];
    let sr = mask();
    read(CTL); // the next write names a register
    for &r in &REGS {
        write(CTL, r);
    }
    unmask(sr);
}

/// Drops what is left in the receiver (of an earlier program).
pub fn drain() {
    while read(CTL) & 0x01 != 0 {
        read(DATA);
    }
}

#[cfg_attr(target_arch = "powerpc", unsafe(export_name = "serial_put"), inline(never))]
fn put(c: u8) {
    let give_up = ticks().wrapping_add(60);
    while read(CTL) & 0x04 == 0 && ticks() < give_up {}
    write(DATA, c);
}

/// Gives the next byte, or None after `wait` ticks without one (0: no limit).
#[cfg_attr(target_arch = "powerpc", unsafe(export_name = "serial_get"), inline(never))]
fn get(wait: u32) -> Option<u8> {
    let give_up = ticks().wrapping_add(wait);
    loop {
        if read(CTL) & 0x01 != 0 {
            return Some(read(DATA));
        }
        if wait != 0 && ticks() >= give_up {
            return None;
        }
    }
}

/// Sends a frame whose payload is `head` and then `body`.
#[cfg_attr(target_arch = "powerpc", unsafe(export_name = "serial_send"), inline(never))]
pub fn send(kind: u8, head: &[u8], body: &[u8]) {
    let len = head.len() + body.len();
    let mut sum = kind.wrapping_add((len >> 8) as u8).wrapping_add(len as u8);
    put(0x01);
    put(b'R');
    put(kind);
    put((len >> 8) as u8);
    put(len as u8);
    for &c in head.iter().chain(body) {
        sum = sum.wrapping_add(c);
        put(c);
    }
    put(sum);
}

/// Receives a frame: its type and the length of its payload, or None (no frame in time, or a
/// damaged one). Up to `buf.len()` bytes of the payload go to `buf`; the length given is of
/// those. `wait` is for the frame's start, in ticks (0: no limit).
#[cfg_attr(target_arch = "powerpc", unsafe(export_name = "serial_receive"), inline(never))]
pub fn receive(buf: &mut [u8], wait: u32) -> Option<(u8, u16)> {
    let mut c = get(wait)?;
    loop {
        if c == 0x01 {
            // (a byte that does not come in time is not the start of a frame either)
            match get(if wait != 0 { wait } else { BYTE_WAIT }) {
                Some(b'R') => break,
                // Not 'R': it may be the 01 of a frame that a stray 01 came before.
                Some(next) => {
                    c = next;
                    continue;
                }
                None => {}
            }
        }
        c = get(wait)?;
    }
    let kind = get(BYTE_WAIT)?;
    let hi = get(BYTE_WAIT)?;
    let lo = get(BYTE_WAIT)?;
    let n = u16::from_be_bytes([hi, lo]) as usize;
    let mut sum = kind.wrapping_add(hi).wrapping_add(lo);
    for i in 0..n {
        let c = get(BYTE_WAIT)?;
        sum = sum.wrapping_add(c);
        if let Some(slot) = buf.get_mut(i) {
            *slot = c;
        }
    }
    if get(BYTE_WAIT)? != sum {
        return None;
    }
    Some((kind, n.min(buf.len()) as u16))
}
