//! An overflow of the main thread's stack must be caught, not run into the heap. Linked with
//! the smallest stack, `--mac-stack=16384` (build-all.sh: MAC_STACK=16384), it recurses with a 1000-byte buffer
//! and a `Box` in each frame, without end. The C library checks the stack in every `malloc`: when
//! fewer than 8 KB are left it writes "stack overflow: ..." to the console and calls `abort()`.
//! The SIGABRT handler installed here then checks that the depth reached fits the stack and
//! builds the marker. Marker "std-libc overflow: main caught ok"; nothing when the overflow is
//! not caught (the program then crashes or runs on).
use std::hint::black_box;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

static DEPTH: AtomicU32 = AtomicU32::new(0);
static SIZE: AtomicUsize = AtomicUsize::new(0);

extern "C" {
    fn signal(sig: i32, handler: extern "C" fn(i32)) -> usize;
    fn write(fd: i32, buf: *const u8, len: usize) -> isize;
    fn _exit(status: i32) -> !;
    fn __mac_stack_size() -> usize;
}
const SIGABRT: i32 = 6;

extern "C" fn on_abort(_sig: i32) {
    let depth = DEPTH.load(Ordering::Relaxed) as usize;
    let size = SIZE.load(Ordering::Relaxed);
    // Each level takes more than 1000 bytes, and the check leaves 8 KB: so at least
    // (size - 8 KB - 4 KB of start-up and console) / 1200 levels, and at most size / 1000.
    let ok = depth * 1000 <= size && depth * 1200 + 12 * 1024 >= size;
    let marker = format!("std-libc overflow: main caught {}", if ok { "ok" } else { "at a wrong depth" });
    let marker = std::mem::ManuallyDrop::new(marker);
    report(marker.as_bytes());
}

#[inline(never)]
fn dig(level: u32) -> u64 {
    // The C library checks the stack in malloc. black_box keeps the Box: without it the compiler
    // puts the array on the stack and nothing allocates.
    let boxed = black_box(Box::new([level as u8; 32]));
    DEPTH.store(level, Ordering::Relaxed);
    let mut buf = [0u8; 1000];
    buf[level as usize % 1000] = level as u8;
    black_box(&mut buf);
    let below = if black_box(level) < 1_000_000 { dig(level + 1) } else { 0 };
    below + buf.iter().map(|&b| b as u64).sum::<u64>() + boxed[0] as u64
}

/// Smoke tests (T1): print the line and end with status 0, so that a runner that reads the
/// program's output through the host agent gets a verdict; the line also stays in RAM for the
/// marker check, and without a host the console window waits for a key as before.
fn report(line: &[u8]) -> ! {
    unsafe {
        write(1, line.as_ptr(), line.len());
        write(1, b"\n".as_ptr(), 1);
        _exit(0)
    }
}

fn main() {
    let size = unsafe { __mac_stack_size() };
    SIZE.store(size, Ordering::Relaxed);
    println!("main stack {size} bytes; recursing until the C library stops it");
    unsafe { signal(SIGABRT, on_abort) };
    let r = dig(0);
    println!("not caught: {r}");
}
