//! An overflow of a thread's stack must be caught. A thread with a 32 KB stack recurses with a
//! 1000-byte buffer in each frame and yields in each (`thread::yield_now`, which is the C
//! library's `sched_yield`); the C library checks the current thread's stack whenever a thread
//! yields, writes "stack overflow: ..." when fewer than 8 KB are left, and calls `abort()`. The
//! SIGABRT handler checks the depth and builds the marker "std-libc overflow: thread caught ok".
//! Without a Thread Manager (the Plus) the marker is "std-libc overflow: no threads ok".
use std::hint::black_box;
use std::sync::atomic::{AtomicU32, Ordering};

static DEPTH: AtomicU32 = AtomicU32::new(0);
const STACK: usize = 32 * 1024;

extern "C" {
    fn signal(sig: i32, handler: extern "C" fn(i32)) -> usize;
    fn write(fd: i32, buf: *const u8, len: usize) -> isize;
    fn _exit(status: i32) -> !;
}
const SIGABRT: i32 = 6;

extern "C" fn on_abort(_sig: i32) {
    let depth = DEPTH.load(Ordering::Relaxed) as usize;
    // At least (32 KB - 8 KB reserve - 3 KB of std's thread start) / 1200, at most 32 KB / 1000
    // (the Thread Manager may give a little more than asked).
    let ok = depth * 1000 <= STACK + 8 * 1024 && depth * 1200 + 11 * 1024 >= STACK;
    let marker = format!("std-libc overflow: thread caught {}", if ok { "ok" } else { "at a wrong depth" });
    let marker = std::mem::ManuallyDrop::new(marker);
    report(marker.as_bytes());
}

#[inline(never)]
fn dig(level: u32) -> u64 {
    std::thread::yield_now(); // the C library checks the stack when a thread yields
    DEPTH.store(level, Ordering::Relaxed);
    let mut buf = [0u8; 1000];
    buf[level as usize % 1000] = level as u8;
    black_box(&mut buf);
    let below = if black_box(level) < 1_000_000 { dig(level + 1) } else { 0 };
    below + buf.iter().map(|&b| b as u64).sum::<u64>()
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
    println!("a thread with a {STACK}-byte stack recurses until the C library stops it");
    unsafe { signal(SIGABRT, on_abort) };
    match std::thread::Builder::new().stack_size(STACK).spawn(|| dig(0)) {
        Ok(h) => {
            let r = h.join();
            println!("not caught: {r:?}");
        }
        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
            let marker = format!("std-libc overflow: no threads {}", black_box("ok"));
            println!("{marker}");
            std::mem::forget(marker);
        }
        Err(e) => println!("spawn failed: {e:?}"),
    }
}
