//! One stack frame larger than the whole main stack must be caught at the next allocation. A
//! 100 KB local that is not initialised, on the default 64 KB main stack, moves the stack pointer
//! below the stack's bottom without writing the reserve or the guard words; then the function
//! allocates. The C library's check in malloc sees the stack pointer below the main stack while
//! the main thread runs, writes "stack overflow: the stack pointer is below the stack" and calls
//! `abort()`. The SIGABRT handler builds the marker "std-libc bigframe: caught ok" in a local
//! array (no allocation; the stack pointer is inside the heap now) and waits. Nothing when the
//! overflow is not caught: the program then prints "ran on".
use std::hint::black_box;
use std::mem::MaybeUninit;
use std::sync::atomic::{AtomicU32, Ordering};

static STAGE: AtomicU32 = AtomicU32::new(0);

extern "C" {
    fn signal(sig: i32, handler: extern "C" fn(i32)) -> usize;
    fn write(fd: i32, buf: *const u8, len: usize) -> isize;
    fn _exit(status: i32) -> !;
}
const SIGABRT: i32 = 6;

extern "C" fn on_abort(_sig: i32) {
    // Caught at the first allocation in the big frame: stage 2.
    let ok = STAGE.load(Ordering::Relaxed) == 2;
    let mut m = [0u8; 40];
    let parts: [&[u8]; 3] = [b"std-libc big", b"frame: caught ", if ok { b"ok" } else { b"late" }];
    let mut n = 0;
    for p in parts {
        for &b in p {
            m[n] = b;
            n += 1;
        }
    }
    black_box(&mut m);
    report(&m[..n]);
}

#[inline(never)]
fn big() -> u64 {
    let mut buf: [MaybeUninit<u8>; 100_000] = [MaybeUninit::uninit(); 100_000];
    let p = black_box(&mut buf);
    p[99_999].write(1);
    STAGE.store(2, Ordering::Relaxed);
    let b = black_box(Box::new(41u64));
    STAGE.store(3, Ordering::Relaxed);
    let c = black_box(vec![1u8; 300]);
    *b + unsafe { p[99_999].assume_init() } as u64 + c.len() as u64 - 300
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
    println!("one 100 KB frame on the default 64 KB main stack, then an allocation");
    unsafe { signal(SIGABRT, on_abort) };
    STAGE.store(1, Ordering::Relaxed);
    let s = big();
    println!("ran on: {s}");
}
