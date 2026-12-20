//! A panic inside a Drop during an unwind: std must abort ("panic in a destructor during
//! cleanup", "thread caused non-unwinding panic. aborting.") and must not return to the
//! catch_unwind. abort() raises SIGABRT; our handler prints the marker if the second panic was
//! reached and the catch_unwind did not return.
//! Marker "std-test dtor: aborted N" (N = 42 at run time).
use std::hint::black_box;
use std::sync::atomic::{AtomicU32, Ordering};

static STAGE: AtomicU32 = AtomicU32::new(0);

unsafe extern "C" {
    fn signal(sig: core::ffi::c_int, handler: extern "C" fn(core::ffi::c_int)) -> *const u8;
}

extern "C" fn on_abort(_sig: core::ffi::c_int) {
    if STAGE.load(Ordering::Relaxed) == 2 {
        let marker = format!("std-test dtor: aborted {}", black_box(6) * 7);
        println!("{marker}");
        std::mem::forget(marker);
    } else {
        println!("SIGABRT at stage {}", STAGE.load(Ordering::Relaxed));
    }
}

struct PanicOnDrop;
impl Drop for PanicOnDrop {
    fn drop(&mut self) {
        STAGE.store(2, Ordering::Relaxed);
        panic!("second panic, in Drop {}", black_box(2));
    }
}

fn main() {
    unsafe { signal(6, on_abort) }; // SIGABRT
    let r = std::panic::catch_unwind(|| {
        let _d = PanicOnDrop;
        STAGE.store(1, Ordering::Relaxed);
        panic!("first panic {}", black_box(1));
    });
    STAGE.store(3, Ordering::Relaxed);
    println!("catch_unwind returned {:?}: this must not happen", r.is_err());
}
