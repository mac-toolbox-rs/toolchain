//! std::fs over the C library's File Manager layer. Works in the first writable place of:
//! "/std-test" (the os9 runner's --os9-volume), "/Macintosh HD" (--os9-hd), the current folder
//! (the Plus's Transfer floppy, MFS, which has no folders). Marker "std-libc fs: N/N ok", built
//! at run time; every check prints a line. 15 checks where there are folders, 14 on MFS (no
//! folder for set_times).
use std::collections::BTreeSet;
use std::fs;
use std::hint::black_box;
use std::io::{ErrorKind, Read, Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

fn check(p: &mut u32, t: &mut u32, name: &str, ok: bool, detail: String) {
    *t += 1;
    if ok {
        *p += 1;
    }
    println!("{:<9} {} {}", name, if ok { "ok" } else { "FAIL" }, detail);
}

fn main() {
    let (mut p, mut t) = (0u32, 0u32);

    let cwd = std::env::current_dir();
    check(&mut p, &mut t, "cwd", cwd.is_ok(), format!("{cwd:?}"));
    let base = ["/std-test", "/Macintosh HD"]
        .iter()
        .map(PathBuf::from)
        .find(|d| fs::metadata(d).map(|m| m.is_dir()).unwrap_or(false))
        .unwrap_or_else(|| cwd.as_ref().cloned().unwrap_or_default());
    println!("base {}", base.display());

    // A folder; MFS has none, and mkdir says Unsupported there (ENOTSUP).
    let mut dir = base.join("std-libc-test");
    let _ = fs::remove_dir_all(&dir);
    let r = fs::create_dir_all(&dir);
    let flat = matches!(&r, Err(e) if e.kind() == ErrorKind::Unsupported);
    check(&mut p, &mut t, "mkdir", r.is_ok() || flat, format!("{} {r:?}", dir.display()));
    if flat {
        dir = base.clone();
    }

    let a = dir.join("a.txt");
    let text = format!("written by Rust std at {:?}\n", SystemTime::now());
    let r = fs::File::create(&a).and_then(|mut f| f.write_all(text.as_bytes()));
    check(&mut p, &mut t, "write", r.is_ok(), format!("{r:?}"));

    let mut back = String::new();
    let r = fs::File::open(&a).and_then(|mut f| f.read_to_string(&mut back));
    check(&mut p, &mut t, "read", r.is_ok() && back == text, format!("{r:?} {} bytes", back.len()));

    // Seek and partial reads, append.
    let r = (|| -> std::io::Result<String> {
        let mut f = fs::OpenOptions::new().append(true).open(&a)?;
        f.write_all(b"tail")?;
        let mut f = fs::File::open(&a)?;
        f.seek(SeekFrom::End(-4))?;
        let mut s = String::new();
        f.read_to_string(&mut s)?;
        Ok(s)
    })();
    check(&mut p, &mut t, "seek", matches!(&r, Ok(s) if s == "tail"), format!("{r:?}"));

    let m = fs::metadata(&a);
    let detail = match &m {
        Ok(m) => format!("len {} file {} modified {:?}", m.len(), m.is_file(), m.modified().is_ok()),
        Err(e) => format!("{e}"),
    };
    check(&mut p, &mut t, "metadata",
          m.as_ref().map(|m| m.is_file() && m.len() == text.len() as u64 + 4).unwrap_or(false), detail);

    // set_times through futimens, read back (Mac dates have whole seconds).
    let when = UNIX_EPOCH + Duration::from_secs(black_box(1_000_000_000));
    let r = fs::OpenOptions::new().write(true).open(&a).and_then(|f| f.set_modified(when));
    let got = fs::metadata(&a).and_then(|m| m.modified());
    check(&mut p, &mut t, "settimes", r.is_ok() && got.as_ref().ok() == Some(&when),
          format!("{r:?} {got:?}"));

    // set_times by path (utime), on the file and, where there are folders, on a folder.
    let when2 = UNIX_EPOCH + Duration::from_secs(black_box(1_100_000_000));
    let r = fs::set_times(&a, fs::FileTimes::new().set_modified(when2));
    let got = fs::metadata(&a).and_then(|m| m.modified());
    check(&mut p, &mut t, "pathtime", r.is_ok() && got.as_ref().ok() == Some(&when2),
          format!("{r:?} {got:?}"));
    if !flat {
        let r = fs::set_times(&dir, fs::FileTimes::new().set_modified(when));
        let got = fs::metadata(&dir).and_then(|m| m.modified());
        check(&mut p, &mut t, "dirtime", r.is_ok() && got.as_ref().ok() == Some(&when),
              format!("{r:?} {got:?}"));
    }

    // Permissions: the Mac's lock bit.
    let r = (|| -> std::io::Result<(bool, bool)> {
        let mut perm = fs::metadata(&a)?.permissions();
        perm.set_readonly(true);
        fs::set_permissions(&a, perm.clone())?;
        let ro = fs::metadata(&a)?.permissions().readonly();
        perm.set_readonly(false);
        fs::set_permissions(&a, perm)?;
        Ok((ro, fs::metadata(&a)?.permissions().readonly()))
    })();
    check(&mut p, &mut t, "readonly", matches!(r, Ok((true, false))), format!("{r:?}"));

    let _ = fs::write(dir.join("c.txt"), b"second");
    let names: BTreeSet<String> = fs::read_dir(&dir)
        .map(|rd| rd.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned()).collect())
        .unwrap_or_default();
    check(&mut p, &mut t, "read_dir", names.contains("a.txt") && names.contains("c.txt"),
          format!("{} names", names.len()));

    let b = dir.join("b.txt");
    let r = fs::rename(&a, &b);
    check(&mut p, &mut t, "rename", r.is_ok() && !a.exists() && b.exists(), format!("{r:?}"));

    // No links on a Mac: a clean Unsupported, no crash.
    let h = fs::hard_link(&b, dir.join("h.txt"));
    check(&mut p, &mut t, "hardlink", matches!(&h, Err(e) if e.kind() == ErrorKind::Unsupported),
          format!("{h:?}"));

    let r1 = fs::remove_file(&b);
    let r2 = fs::remove_file(dir.join("c.txt"));
    let r3 = if flat { Ok(()) } else { fs::remove_dir(&dir) };
    check(&mut p, &mut t, "remove", r1.is_ok() && r2.is_ok() && r3.is_ok() && (flat || !dir.exists()),
          format!("{r1:?} {r2:?} {r3:?}"));

    let e = fs::File::open(base.join("no-such-file-here"));
    check(&mut p, &mut t, "notfound",
          matches!(&e, Err(e) if e.kind() == ErrorKind::NotFound), format!("{:?}", e.err()));

    let summary = format!("std-libc fs: {}/{} ok", black_box(p), black_box(t));
    println!("{summary}");
    std::mem::forget(summary);
}
