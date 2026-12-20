//! The main thread's stack and a spawned thread's: how big they are, how much std's start-up,
//! `println!` and `format!` use (measured on stacks painted by the C library: link with
//! `--mac-stack-paint`, which build-all.sh does through MAC_STACK_PAINT=1), and a recursion of
//! 1 KB frames to a stated depth: 48 frames with the default 64 KB stack, 200 when the program was linked with
//! `--mac-stack` of 256 KB or more; 24 frames in a thread with std's default thread stack.
//! Writes the numbers to `std-result.txt` (on `std-test:` when that volume is there).
//! At the end it panics, and the panic hook measures what the panic used (to the hook, and the
//! default hook's message), writes the result file and builds the marker; then std aborts.
//! Marker "std-libc stack: 48 main, 24 thread ok" (200 main with the big stack; "no threads"
//! instead of "24 thread" without a Thread Manager).
use std::fmt::Write as _;
use std::hint::black_box;
use std::io::Write as _;

#[repr(C)]
#[derive(Default, Debug)]
struct StackInfo {
    system_size: u32,
    asked: u32,
    given: u32,
    error: i32,
}

extern "C" {
    fn __mac_stack_size() -> usize;
    fn __mac_stack_free() -> usize;
    fn __mac_stack_peak() -> usize;
    fn __mac_stack_paint();
    fn __mac_stack_get_info(info: *mut StackInfo);
}

/// The C library's reserve at the bottom of each stack (macstack.h).
const RESERVE: usize = 8192;

/// How deep the current thread's stack is used now: from its top down to here.
fn depth() -> usize {
    unsafe { __mac_stack_size() - __mac_stack_free() - RESERVE }
}

/// The most stack `f` uses below the caller, measured on a freshly painted stack.
fn cost(f: impl FnOnce()) -> usize {
    let here = depth();
    unsafe { __mac_stack_paint() };
    f();
    unsafe { __mac_stack_peak() }.saturating_sub(here)
}

/// Recurses to `target` with a 1000-byte buffer in each frame; gives the sum of the frames'
/// values (checked by the caller) and records the address of the first two frames' buffers.
#[inline(never)]
fn recurse(level: u32, target: u32, frames: &mut [usize; 2]) -> u64 {
    let mut buf = [0u8; 1000];
    buf[level as usize % 1000] = (level % 251) as u8;
    let at = black_box(&buf) as *const _ as usize;
    if (level as usize) < 2 {
        frames[level as usize] = at;
    }
    let below = if level < target { recurse(level + 1, target, frames) } else { 0 };
    black_box(&mut buf);
    below + buf.iter().map(|&b| b as u64).sum::<u64>()
}

fn expected(target: u32) -> u64 {
    (0..=target).map(|l| (l % 251) as u64).sum()
}

fn main() {
    // How much the C library's start-up and std's (up to here) used: the stack was painted by
    // __crt_main before anything else ran.
    let startup = unsafe { __mac_stack_peak() };
    let mut info = StackInfo::default();
    unsafe { __mac_stack_get_info(&mut info) };
    let size = unsafe { __mac_stack_size() };
    let mut out = String::new();
    let _ = writeln!(out, "stack test, {}", if cfg!(target_arch = "m68k") { "68k" } else { "ppc" });
    let _ = writeln!(
        out,
        "main stack: system {} asked {} given {} error {}; size {} free {} at main {}",
        info.system_size, info.asked, info.given, info.error, size, unsafe { __mac_stack_free() }, depth()
    );
    let _ = writeln!(out, "start-up peak (crt + std, painted): {startup}");

    let first = cost(|| println!("first println (opens the console)"));
    let second = cost(|| println!("second println {}", black_box(2)));
    let fmt = cost(|| {
        let s = format!("{:>12.3} {:?} {:x}", black_box(3.14159f64), black_box([1u8, 2, 3]), black_box(48879u32));
        black_box(s);
    });
    let _ = writeln!(out, "stack used: first println {first}, second println {second}, format! with float {fmt}");

    let target: u32 = if size >= 200 * 1024 { 200 } else { 48 };
    let mut frames = [0usize; 2];
    let mut sum = 0;
    let rec = cost(|| sum = recurse(0, black_box(target), &mut frames));
    let frame = frames[0].abs_diff(frames[1]);
    let main_ok = sum == expected(target);
    let _ = writeln!(
        out,
        "recursion: depth {target}, frame {frame} bytes, stack used {rec}, sum {}",
        if main_ok { "ok" } else { "WRONG" }
    );

    let thread = std::thread::Builder::new().spawn(|| {
        let at_start = unsafe { __mac_stack_peak() };
        let size = unsafe { __mac_stack_size() };
        let pr = cost(|| println!("println in a thread"));
        let mut frames = [0usize; 2];
        let mut sum = 0;
        let rec = cost(|| sum = recurse(0, black_box(24), &mut frames));
        (at_start, size, pr, rec, sum == expected(24))
    });
    let thread_part = match thread {
        Ok(h) => match h.join() {
            Ok((at_start, tsize, pr, rec, ok)) => {
                let _ = writeln!(
                    out,
                    "thread: stack {tsize}, std thread start-up peak {at_start}, println {pr}, recursion 24 used {rec}, sum {}",
                    if ok { "ok" } else { "WRONG" }
                );
                if ok { "24 thread" } else { "thread WRONG" }
            }
            Err(_) => "thread panicked",
        },
        Err(e) => {
            let _ = writeln!(out, "thread: {e:?}");
            if e.kind() == std::io::ErrorKind::WouldBlock { "no threads" } else { "thread FAILED" }
        }
    };
    print!("{out}");
    let summary = format!(
        "std-libc stack: {} main, {} {}",
        black_box(target),
        thread_part,
        if main_ok { "ok" } else { "FAILED" }
    );
    // The panic: the hook finishes the test.
    let at_panic = depth();
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let to_hook = unsafe { __mac_stack_peak() }.saturating_sub(at_panic);
        default_hook(info);
        let with_message = unsafe { __mac_stack_peak() }.saturating_sub(at_panic);
        let mut out = std::mem::take(&mut *RESULT.lock().unwrap());
        let _ = writeln!(out, "panic: {to_hook} to the hook, {with_message} with the default hook's message");
        print!("{}", &out[out.rfind("panic:").unwrap_or(0)..]);
        write_result(&out);
        let summary = SUMMARY.lock().unwrap().take().unwrap_or_default();
        println!("{summary}");
        std::mem::forget(summary);
    }));
    *RESULT.lock().unwrap() = out;
    *SUMMARY.lock().unwrap() = Some(summary);
    unsafe { __mac_stack_paint() };
    panic!("the planned panic, {}", black_box(42));
}

static RESULT: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());
static SUMMARY: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// Writes the result file and flushes it to the disk: fsync flushes the volume, and once more
/// after the file is closed, which on the Plus's MFS floppy is when its length is written.
fn write_result(text: &str) {
    for path in ["std-test:std-result.txt", "std-result.txt"] {
        if let Ok(mut f) = std::fs::File::create(path) {
            let _ = f.write_all(text.as_bytes());
            drop(f);
            if let Ok(f) = std::fs::File::open(path) {
                let _ = f.sync_all();
            }
            return;
        }
    }
    println!("no result file");
}
