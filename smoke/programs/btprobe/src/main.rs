//! Backtraces on classic Mac OS: `Backtrace::force_capture` must be `Unsupported` (no unwinder)
//! and printing one must work. Marker "std-libc backtrace: unsupported ok".
use std::backtrace::{Backtrace, BacktraceStatus};
fn main() {
    let bt = Backtrace::force_capture();
    let status = bt.status();
    println!("status {status:?}");
    println!("display [{bt}] debug [{bt:?}]");
    let ok = status == BacktraceStatus::Unsupported;
    let marker = format!("std-libc backtrace: {} {}", "unsupported", if std::hint::black_box(ok) { "ok" } else { "WRONG" });
    println!("{marker}");
    std::mem::forget(marker);
}
