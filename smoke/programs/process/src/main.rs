//! std::process on classic Mac OS. On 68k the C library starts no programs: Command must fail with
//! Unsupported, not crash. On PowerPC it does: a program that is not there is NotFound, and this
//! program, which runs already, is ResourceBusy. (The SDK's own tests start programs that run.)
//! process::id works; process::exit ends the program through the C library's exit.
//! Marker "std-libc process: N/N ok" (4 checks on 68k, 5 on PowerPC), then exit(3).
use std::hint::black_box;
use std::io::ErrorKind;
use std::process::{Command, Stdio};

fn check(p: &mut u32, t: &mut u32, name: &str, ok: bool, detail: String) {
    *t += 1;
    if ok {
        *p += 1;
    }
    println!("{:<8} {} {}", name, if ok { "ok" } else { "FAIL" }, detail);
}

/// Starting a program that is not there fails with this.
const NO_PROGRAM: ErrorKind =
    if cfg!(target_arch = "m68k") { ErrorKind::Unsupported } else { ErrorKind::NotFound };

fn refused<T>(r: &std::io::Result<T>) -> bool {
    matches!(r, Err(e) if e.kind() == NO_PROGRAM)
}

/// This program, started again. Mac OS runs an application once at a time, so the C library
/// finds its file and refuses it with EBUSY (only a background-only tool runs twice).
#[cfg(not(target_arch = "m68k"))]
fn start_self() -> (bool, String) {
    // current_exe is Unsupported there: the program's name, in the current folder, is its file.
    let name = std::env::args().next().unwrap_or_default();
    let r = std::fs::canonicalize(name).and_then(|exe| Command::new(exe).arg("child").status());
    (matches!(&r, Err(e) if e.kind() == ErrorKind::ResourceBusy), format!("{r:?}"))
}

fn main() {
    let (mut p, mut t) = (0u32, 0u32);
    let r = Command::new("no such program").arg("x").spawn();
    check(&mut p, &mut t, "spawn", refused(&r), format!("{:?}", r.as_ref().err()));
    let r = Command::new("no such program").stdout(Stdio::piped()).output();
    check(&mut p, &mut t, "output", refused(&r), format!("{:?}", r.as_ref().err()));
    let r = Command::new("no such program").status();
    check(&mut p, &mut t, "status", refused(&r), format!("{:?}", r.as_ref().err()));
    #[cfg(not(target_arch = "m68k"))]
    {
        let (ok, detail) = start_self();
        check(&mut p, &mut t, "self", ok, detail);
    }
    let id = std::process::id();
    check(&mut p, &mut t, "id", id != 0, format!("{id}"));
    #[cfg(unix)]
    {
        let pp = std::os::unix::process::parent_id();
        println!("info     parent_id {pp}");
    }
    let summary = format!("std-libc process: {}/{} ok", black_box(p), black_box(t));
    println!("{summary}");
    std::mem::forget(summary);
    std::process::exit(black_box(3));
}
