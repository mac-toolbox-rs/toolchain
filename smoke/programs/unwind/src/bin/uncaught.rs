//! A panic that nobody catches, with panic=unwind: std prints the message, the stack unwinds to
//! std's start-up (lang_start's catch_unwind), the Drop of main's local runs on the way, main's
//! caller returns 101 and the C library's exit ends the program: the console window then shows
//! "[Finished: press a key or click]" (from _exit), with no "fatal runtime error" line (check the
//! screenshot).
//! Marker "std-test uncaught: N dropped" (N = 42 at run time), printed by the Drop, so only if
//! the unwind reached main's frame.
//! (An atexit handler was tried first as the proof of exit: on this C library build it is never
//! called, with panic=unwind or not, since exit only runs __libc_fini_array.)
use std::hint::black_box;

struct D;
impl Drop for D {
    fn drop(&mut self) {
        let marker = format!("std-test uncaught: {} dropped", black_box(6) * 7);
        println!("{marker}");
        std::mem::forget(marker);
    }
}

fn main() {
    let _d = D;
    println!("before the panic");
    panic!("nobody catches this {}", black_box(1));
}
