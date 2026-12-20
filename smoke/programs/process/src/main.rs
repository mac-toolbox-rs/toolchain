//! std::process on classic Mac OS: Command must fail with Unsupported (no fork or exec), not
//! crash; process::id works; process::exit ends the program through the C library's exit.
//! Marker "std-libc process: N/N ok", then exit(3).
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

fn unsupported<T: std::fmt::Debug>(r: &std::io::Result<T>) -> bool {
    matches!(r, Err(e) if e.kind() == ErrorKind::Unsupported)
}

fn main() {
    let (mut p, mut t) = (0u32, 0u32);
    let r = Command::new("SimpleText").arg("x").spawn();
    check(&mut p, &mut t, "spawn", unsupported(&r), format!("{:?}", r.as_ref().err()));
    let r = Command::new("SimpleText").stdout(Stdio::piped()).output();
    check(&mut p, &mut t, "output", unsupported(&r), format!("{:?}", r.as_ref().err()));
    let r = Command::new("SimpleText").status();
    check(&mut p, &mut t, "status", unsupported(&r), format!("{:?}", r.as_ref().err()));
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
