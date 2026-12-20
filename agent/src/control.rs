//! The driver's Control calls: what a program asks of the agent (hostcon.c in the SDK's C
//! library). driver.S passes each call here, or on a Power Macintosh to the PowerPC copy of this
//! code, with the parameter block; the result goes back to the program in d0.

use crate::global::Global;
use crate::serial;

/// The debugger stub, which the host asks for in its answer to attach: in the 68k half only.
#[cfg(target_arch = "m68k")]
use crate::stub as debugger;
#[cfg(not(target_arch = "m68k"))]
mod debugger {
    pub fn start() {}
    pub fn stop() {}
}

/// The program starts: cpu, a, b, name (a Pascal string). noErr when the host answered.
const ATTACH: i16 = 100;
/// descriptor (1 or 2), address, length.
const WRITE: i16 = 101;
/// address, length; gives back the count in the third long word.
const READ: i16 = 102;
/// status.
const EXIT: i16 = 103;

/// notOpenErr: no host (or it did not answer).
const NO_HOST: i32 = -28;
/// controlErr: not a call of ours.
const CONTROL_ERR: i32 = -17;

/// Ticks to wait for the host's first answer.
const HOST_WAIT: u32 = 60;
/// The most bytes in one frame of output or input.
const CHUNK: usize = 1024;

/// The Device Manager's parameter block for a Control call (CntrlParam), as far as the agent
/// reads it. csParam holds long words. Packed to 2 bytes: a 68k caller aligns it to 2, which
/// PowerPC code must not take for 4.
#[repr(C, packed(2))]
pub struct ControlParam {
    _header: [u8; 26],
    cs_code: i16,
    arg0: i32,
    arg1: i32,
    arg2: i32,
    arg3: i32,
}

/// The host answered the running program.
pub static ATTACHED: Global<bool> = Global::new(false);

/// The driver's Control routine (after killIO, which driver.S answers itself). PowerPC: the
/// fragment's main symbol, called through a routine descriptor (C convention, a long result,
/// one long parameter).
///
/// # Safety
/// `pb` is the Device Manager's parameter block of the call, and the addresses in it are the
/// program's, as hostcon.c makes them.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn agent_control(pb: *mut ControlParam) -> i32 {
    // SAFETY: the Device Manager passes a parameter block that stays for the call.
    let pb = unsafe { &mut *pb };
    match pb.cs_code {
        ATTACH => {
            let name = pb.arg3 as usize as *const u8;
            let [a0, a1, a2, a3] = pb.arg1.to_be_bytes();
            let [b0, b1, b2, b3] = pb.arg2.to_be_bytes();
            let head = [crate::VERSION, pb.arg0 as u8, a0, a1, a2, a3, b0, b1, b2, b3];
            ATTACHED.set(false);
            // The program before may have ended without its exit call, with the debugger stub
            // on: give the vectors back before anything else.
            debugger::stop();
            serial::init();
            serial::drain();
            // SAFETY: the name is a Pascal string of the program's (CurApName): a length byte
            // and that many characters.
            let name = unsafe { core::slice::from_raw_parts(name.add(1), *name as usize) };
            serial::send(b'L', &head, name);
            // The host has HOST_WAIT ticks to answer, 'l' or 'w' (then no limit). A damaged
            // frame or another type in that time does not end the wait.
            let give_up = serial::ticks().wrapping_add(HOST_WAIT);
            let mut waiting = false;
            let mut reply = [0; 4];
            loop {
                let wait = if waiting {
                    0
                } else {
                    match give_up.wrapping_sub(serial::ticks()) as i32 {
                        left @ 1.. => left as u32,
                        _ => return NO_HOST,
                    }
                };
                match serial::receive(&mut reply, wait) {
                    Some((b'w', _)) => waiting = true,
                    Some((b'l', n)) => {
                        ATTACHED.set(true);
                        if n >= 1 && reply[0] == 1 {
                            debugger::start(); // the program stops here, before its main
                        }
                        return 0;
                    }
                    _ => {}
                }
            }
        }
        WRITE => {
            if !ATTACHED.get() {
                return NO_HOST;
            }
            let kind = if pb.arg0 == 2 { b'E' } else { b'O' };
            let mut p = pb.arg1 as usize as *const u8;
            let mut left = pb.arg2 as u32 as usize;
            while left != 0 {
                let k = left.min(CHUNK);
                // SAFETY: the program's bytes, as many as it gave.
                serial::send(kind, &[], unsafe { core::slice::from_raw_parts(p, k) });
                // SAFETY: still within those bytes, or just past them.
                p = unsafe { p.add(k) };
                left -= k;
            }
            0
        }
        READ => {
            if !ATTACHED.get() {
                return NO_HOST;
            }
            let max = (pb.arg1 as u32 as usize).min(CHUNK);
            let p = pb.arg0 as usize as *mut u8;
            let buf: &mut [u8] = if p.is_null() {
                &mut []
            } else {
                // SAFETY: the program's buffer of at least `max` bytes.
                unsafe { core::slice::from_raw_parts_mut(p, max) }
            };
            serial::send(b'I', &(max as u16).to_be_bytes(), &[]);
            let n = loop {
                if let Some((b'i', n)) = serial::receive(buf, 0) {
                    break n;
                }
            };
            pb.arg2 = n as i32;
            0
        }
        EXIT => {
            if !ATTACHED.get() {
                return NO_HOST;
            }
            serial::send(b'X', &pb.arg0.to_be_bytes(), &[]);
            ATTACHED.set(false);
            debugger::stop();
            0
        }
        _ => CONTROL_ERR,
    }
}
