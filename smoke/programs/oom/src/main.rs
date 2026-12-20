//! Allocation failure that is not handled: `Vec::with_capacity(1 GB)` must end in std's
//! "memory allocation of 1073741824 bytes failed" and an abort, not in a crash or a null pointer
//! that is written to. First `try_reserve` of the same size must return an error. The SIGABRT
//! handler (std's abort is the C library's `abort`) builds the marker
//! "std-libc oom: aborted ok" when the failing allocation was reached and nothing after it ran.
use std::hint::black_box;
use std::sync::atomic::{AtomicU32, Ordering};

/// 1: try_reserve failed as it should; 2: the failing allocation is next; 3: it returned.
static STAGE: AtomicU32 = AtomicU32::new(0);

extern "C" {
    fn signal(sig: i32, handler: extern "C" fn(i32)) -> usize;
    fn write(fd: i32, buf: *const u8, len: usize) -> isize;
    fn _exit(status: i32) -> !;
}
const SIGABRT: i32 = 6;

extern "C" fn on_abort(_sig: i32) {
    let ok = STAGE.load(Ordering::Relaxed) == 2;
    let marker = format!("std-libc oom: aborted {}", if ok { "ok" } else { "at the wrong place" });
    let marker = std::mem::ManuallyDrop::new(marker);
    report(marker.as_bytes());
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
    unsafe { signal(SIGABRT, on_abort) };
    let size = black_box(1usize << 30);
    let mut v: Vec<u8> = Vec::new();
    if v.try_reserve(size).is_err() {
        STAGE.store(1, Ordering::Relaxed);
    }
    println!("try_reserve({size}) failed: {}", STAGE.load(Ordering::Relaxed) == 1);
    if STAGE.load(Ordering::Relaxed) == 1 {
        STAGE.store(2, Ordering::Relaxed);
    }
    let v: Vec<u8> = Vec::with_capacity(size);
    STAGE.store(3, Ordering::Relaxed);
    println!("allocated {} bytes at {:p}: wrong", v.capacity(), v.as_ptr());
}
