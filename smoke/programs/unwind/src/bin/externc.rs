//! A panic that would unwind out of an extern "C" function: std must abort ("panic in a function
//! that cannot unwind") and must not return to the catch_unwind around the call.
//! Marker "std-test externc: unwound to the boundary, aborted N" (N = 42 at run time), from a
//! SIGABRT handler. It is written only when the abort came from the unwind path: the panic hook
//! ran twice, first for the panic and then for std's "panic in a function that cannot unwind"
//! (which only the landing pad at the extern "C" boundary raises), and a Drop local inside the
//! extern "C" function ran during the unwind. With panic=abort the hook runs once and nothing
//! is dropped, so the same program built with panic=abort writes no marker.
use std::hint::black_box;
use std::panic::PanicHookInfo;
use std::sync::atomic::{AtomicU32, Ordering};

static STAGE: AtomicU32 = AtomicU32::new(0);
/// Calls of the panic hook.
static HOOKS: AtomicU32 = AtomicU32::new(0);
/// Set when a hook call's message was std's "panic in a function that cannot unwind".
static CANNOT_UNWIND: AtomicU32 = AtomicU32::new(0);
/// Set by the Drop of a local in callback, which runs only if the panic unwinds out of it.
static DROPPED: AtomicU32 = AtomicU32::new(0);

unsafe extern "C" {
    fn signal(sig: core::ffi::c_int, handler: extern "C" fn(core::ffi::c_int)) -> *const u8;
}

extern "C" fn on_abort(_sig: core::ffi::c_int) {
    let (stage, hooks, cannot, dropped) = (
        STAGE.load(Ordering::Relaxed),
        HOOKS.load(Ordering::Relaxed),
        CANNOT_UNWIND.load(Ordering::Relaxed),
        DROPPED.load(Ordering::Relaxed),
    );
    if stage == 1 && hooks == 2 && cannot == 1 && dropped == 1 {
        let marker = format!("std-test externc: unwound to the boundary, aborted {}", black_box(6) * 7);
        println!("{marker}");
        std::mem::forget(marker);
    } else {
        println!("SIGABRT at stage {stage}, hook calls {hooks}, cannot-unwind {cannot}, dropped {dropped}");
    }
}

struct Guard;
impl Drop for Guard {
    fn drop(&mut self) {
        DROPPED.store(1, Ordering::Relaxed);
    }
}

#[inline(never)]
extern "C" fn callback(n: u32) -> u32 {
    let _g = Guard;
    STAGE.store(1, Ordering::Relaxed);
    if n > 0 {
        panic!("out of an extern C fn {}", n);
    }
    n
}

fn main() {
    unsafe { signal(6, on_abort) }; // SIGABRT
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info: &PanicHookInfo<'_>| {
        HOOKS.fetch_add(1, Ordering::Relaxed);
        let msg = info.payload_as_str().unwrap_or("");
        if msg.contains("cannot unwind") {
            CANNOT_UNWIND.store(1, Ordering::Relaxed);
        }
        default_hook(info);
    }));
    let f: extern "C" fn(u32) -> u32 = black_box(callback);
    let r = std::panic::catch_unwind(|| f(black_box(3)));
    STAGE.store(2, Ordering::Relaxed);
    println!("catch_unwind returned {:?}: this must not happen", r.is_err());
}
