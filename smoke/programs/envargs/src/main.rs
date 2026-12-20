//! std::env: args (argv[0] is the application's name), environment variables, current_dir,
//! current_exe (unsupported: the C library cannot tell where the program is), temp_dir.
//! Marker "std-libc env: N/N ok".
use std::env;
use std::hint::black_box;
use std::io::ErrorKind;

fn check(p: &mut u32, t: &mut u32, name: &str, ok: bool, detail: String) {
    *t += 1;
    if ok {
        *p += 1;
    }
    println!("{:<8} {} {}", name, if ok { "ok" } else { "FAIL" }, detail);
}

fn main() {
    let (mut p, mut t) = (0u32, 0u32);

    let args: Vec<String> = env::args().collect();
    check(&mut p, &mut t, "args", args.len() == 1 && args[0] == "envargs", format!("{args:?}"));
    let os: Vec<_> = env::args_os().collect();
    check(&mut p, &mut t, "args_os", os.len() == 1, format!("{os:?}"));

    unsafe { env::set_var("STD_TEST_A", "value 1") };
    unsafe { env::set_var("STD_TEST_B", "") };
    let a = env::var("STD_TEST_A");
    check(&mut p, &mut t, "set_var", a.as_deref() == Ok("value 1"), format!("{a:?}"));
    let n = env::vars().filter(|(k, _)| k.starts_with("STD_TEST_")).count();
    check(&mut p, &mut t, "vars", n == 2, format!("{n} STD_TEST_ variables of {}", env::vars().count()));
    unsafe { env::remove_var("STD_TEST_A") };
    let gone = env::var("STD_TEST_A");
    check(&mut p, &mut t, "remove", gone == Err(env::VarError::NotPresent), format!("{gone:?}"));

    let cwd = env::current_dir();
    check(&mut p, &mut t, "cwd", cwd.as_ref().map(|d| d.is_absolute()).unwrap_or(false), format!("{cwd:?}"));
    let exe = env::current_exe();
    check(&mut p, &mut t, "exe", matches!(&exe, Err(e) if e.kind() == ErrorKind::Unsupported),
          format!("{exe:?}"));
    // What a canonicalised argv[0] gives (for information: it depends on the current folder).
    println!("info     canonicalize(argv[0]) = {:?}", std::fs::canonicalize(&args[0]));
    println!("info     temp_dir = {:?}, home_dir = {:?}", env::temp_dir(), env::home_dir());
    let joined = env::join_paths(["/a", "/b"]).map(|s| s.into_string());
    check(&mut p, &mut t, "join", matches!(&joined, Ok(Ok(s)) if s == "/a:/b"), format!("{joined:?}"));
    println!("info     consts {} {} {}", env::consts::OS, env::consts::FAMILY, env::consts::ARCH);
    check(&mut p, &mut t, "consts", env::consts::OS == "macosclassic" && env::consts::FAMILY == "unix",
          String::new());

    let summary = format!("std-libc env: {}/{} ok", black_box(p), black_box(t));
    println!("{summary}");
    std::mem::forget(summary);
}
