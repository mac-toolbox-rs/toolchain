//! A panic: the message must show in the console window, then the program must end cleanly
//! (panic=abort: abort, raise(SIGABRT), _exit, the console's "Finished" prompt, ExitToShell).
//! Marker "std-libc panic 42", the panic payload, built at run time.
fn main() {
    println!("before the panic");
    let n = std::hint::black_box(6) * 7;
    panic!("std-libc panic {n}");
}
