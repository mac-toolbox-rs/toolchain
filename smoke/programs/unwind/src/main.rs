//! Panics that unwind (panic=unwind) on classic Mac OS: LLVM's libunwind, std's GCC-style
//! personality routine and panic_unwind. Checks:
//!   catch      catch_unwind returns Err with the String payload, panicking() is false after
//!   str        a &'static str payload
//!   drops      Drop runs for the locals of three frames during the unwind, innermost first
//!   resume     resume_unwind gives the Box back and does not call the panic hook
//!   nested     a catch_unwind inside a catch_unwind: each gets its own payload
//!   again      a second panic after the first (the unwinder's state is clean)
//!   thread     a panic in a spawned thread: join() is Err with the payload, and the next thread
//!              runs (needs the Thread Manager: not on System 3.0, where it is left out)
//! It also measures the stack that a panic uses (high-water mark under the caller's stack
//! pointer), printed as "stack ..." lines.
//! Marker "std-test unwind: P/T ok", built at run time; T is 7 with threads, 6 without.
use std::hint::black_box;
use std::panic::{self, catch_unwind, resume_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Mutex;
use std::thread;

static LOG: Mutex<Vec<u32>> = Mutex::new(Vec::new());
static HOOK_CALLS: AtomicU32 = AtomicU32::new(0);

struct D(u32);
impl Drop for D {
    fn drop(&mut self) {
        LOG.lock().unwrap().push(self.0);
    }
}

#[inline(never)]
fn f3(n: u32) -> u32 {
    let _c = D(3);
    if black_box(n) > 0 {
        panic!("deep {}", n);
    }
    black_box(n) + 1
}
#[inline(never)]
fn f2(n: u32) -> u32 {
    let _b = D(2);
    black_box(f3(n)) + 1
}
#[inline(never)]
fn f1(n: u32) -> u32 {
    let _a = D(1);
    black_box(f2(n)) + 1
}

fn check(p: &mut u32, t: &mut u32, name: &str, ok: bool, detail: String) {
    *t += 1;
    if ok {
        *p += 1;
    }
    println!("{:<7} {} {}", name, if ok { "ok" } else { "FAIL" }, detail);
}

fn payload(e: &Box<dyn std::any::Any + Send>) -> String {
    if let Some(s) = e.downcast_ref::<String>() {
        format!("String {s:?}")
    } else if let Some(s) = e.downcast_ref::<&'static str>() {
        format!("&str {s:?}")
    } else if let Some(n) = e.downcast_ref::<u32>() {
        format!("u32 {n}")
    } else {
        "other".into()
    }
}

// ---- stack high-water mark --------------------------------------------------------------------
const PAINT: u8 = 0xA5;

#[inline(never)]
fn here() -> usize {
    let x = 0u8;
    black_box(&x) as *const u8 as usize
}

/// The stack below the caller's stack pointer that `f` touches, in bytes: paint up to 24 KB below
/// (never below ApplLimit + 1 KB, the top of the heap), run f, find the lowest changed byte.
#[inline(never)]
fn stack_use(f: &mut dyn FnMut()) -> Option<usize> {
    let top = here();
    // ApplLimit (low memory 0x130): the limit of the application heap, below the stack.
    let appl_limit = unsafe { core::ptr::read_volatile(0x130 as *const u32) } as usize;
    let lo = (appl_limit + 1024).max(top.saturating_sub(24 * 1024));
    let hi = top - 512;
    if lo >= hi {
        return None;
    }
    for a in lo..hi {
        unsafe { core::ptr::write_volatile(a as *mut u8, PAINT) };
    }
    f();
    let mut a = lo;
    while a < hi && unsafe { core::ptr::read_volatile(a as *const u8) } == PAINT {
        a += 1;
    }
    if a == lo {
        None // touched all the way down: more than painted
    } else {
        Some(top - a)
    }
}

fn show(name: &str, r: Option<usize>) {
    match r {
        Some(n) => println!("stack {name}: {n} bytes"),
        None => println!("stack {name}: more than measured"),
    }
}

fn main() {
    let (mut p, mut t) = (0u32, 0u32);
    let default_hook = panic::take_hook();
    panic::set_hook(Box::new(move |info| {
        HOOK_CALLS.fetch_add(1, Ordering::Relaxed);
        default_hook(info)
    }));

    // catch
    let r = catch_unwind(|| -> u32 { panic!("boom {}", black_box(7)) });
    let ok = matches!(&r, Err(e) if e.downcast_ref::<String>().map(|s| s == "boom 7") == Some(true));
    check(&mut p, &mut t, "catch", ok && !thread::panicking(),
          format!("{:?}", r.as_ref().map_err(payload)));

    // str
    let r = catch_unwind(|| -> u32 { panic!("static") });
    let ok = matches!(&r, Err(e) if e.downcast_ref::<&str>() == Some(&"static"));
    check(&mut p, &mut t, "str", ok, format!("{:?}", r.as_ref().map_err(payload)));

    // drops
    LOG.lock().unwrap().clear();
    let r = catch_unwind(|| f1(black_box(5)));
    let log = LOG.lock().unwrap().clone();
    check(&mut p, &mut t, "drops", r.is_err() && log == [3, 2, 1],
          format!("{:?} log {log:?}", r.as_ref().map_err(payload)));

    // resume
    let before = HOOK_CALLS.load(Ordering::Relaxed);
    let r = catch_unwind(|| -> u32 { resume_unwind(Box::new(black_box(42u32))) });
    let hooks = HOOK_CALLS.load(Ordering::Relaxed) - before;
    let ok = matches!(&r, Err(e) if e.downcast_ref::<u32>() == Some(&42)) && hooks == 0;
    check(&mut p, &mut t, "resume", ok, format!("{:?}, hook calls {hooks}", r.as_ref().map_err(payload)));

    // nested
    let mut inner = String::new();
    let r = catch_unwind(AssertUnwindSafe(|| -> u32 {
        let i = catch_unwind(|| -> u32 { panic!("inner {}", black_box(1)) });
        inner = match &i { Err(e) => payload(e), Ok(_) => "Ok".into() };
        panic!("outer {}", black_box(2))
    }));
    let ok = inner == "String \"inner 1\""
        && matches!(&r, Err(e) if e.downcast_ref::<String>().map(|s| s == "outer 2") == Some(true));
    check(&mut p, &mut t, "nested", ok, format!("inner {inner}, outer {:?}", r.as_ref().map_err(payload)));

    // again
    LOG.lock().unwrap().clear();
    let r1 = catch_unwind(|| f1(black_box(1)));
    let r2 = catch_unwind(|| f1(black_box(0)));
    let log = LOG.lock().unwrap().clone();
    check(&mut p, &mut t, "again", r1.is_err() && matches!(r2, Ok(3)) && log == [3, 2, 1, 3, 2, 1],
          format!("{:?} {:?} log {log:?}", r1.as_ref().map_err(payload), r2));

    // thread
    match thread::Builder::new().name("panicker".into()).spawn(|| -> u32 {
        let _d = D(9);
        panic!("in thread {}", black_box(5))
    }) {
        Ok(h) => {
            let r = h.join();
            let d9 = LOG.lock().unwrap().contains(&9);
            let next = thread::spawn(|| black_box(6u32) * 7).join();
            let ok = matches!(&r, Err(e) if e.downcast_ref::<String>().map(|s| s == "in thread 5") == Some(true))
                && d9 && matches!(next, Ok(42));
            check(&mut p, &mut t, "thread", ok,
                  format!("{:?}, drop ran {d9}, next thread {next:?}", r.as_ref().map_err(payload)));
        }
        Err(e) => println!("thread  left out: spawn: {e} ({:?})", e.kind()),
    }

    // stack use (numbers only)
    show("call, no panic", stack_use(&mut || {
        let _ = black_box(catch_unwind(|| f1(black_box(0))));
    }));
    show("resume_unwind", stack_use(&mut || {
        let _ = black_box(catch_unwind(|| -> u32 { resume_unwind(Box::new(black_box(1u32))) }));
    }));
    show("eprintln of a panic-sized message", stack_use(&mut || {
        eprintln!("thread 'main' (1) panicked at src/main.rs:{}:9:\ndeep {}", black_box(34), black_box(1));
    }));
    let saved = panic::take_hook();
    panic::set_hook(Box::new(|_| {}));
    show("panic!, silent hook", stack_use(&mut || {
        let _ = black_box(catch_unwind(|| f1(black_box(1))));
    }));
    panic::set_hook(saved);
    show("panic!, default hook", stack_use(&mut || {
        let _ = black_box(catch_unwind(|| f1(black_box(1))));
    }));

    let summary = format!("std-test unwind: {}/{} ok", black_box(p), black_box(t));
    println!("{summary}");
    std::mem::forget(summary);
}
