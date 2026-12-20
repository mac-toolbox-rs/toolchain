//! std::fs, stdout and std::net from threads (MP tasks on Mac OS 9; the C library hands each call
//! to the main thread). fs: 4 threads each make a folder, write, read back, list, rename and
//! remove files under "/std-test" (--os9-volume) or the current folder, while main keeps
//! counting. print: 4 threads println! 5 lines each. net: one thread talks to the runner's echo
//! server at 10.0.2.2:47652 (TCP then UDP) as nettest does; with no network it must fail cleanly.
//! Marker "std-mp io: 3/3 ok" (network) or "std-mp io: 2/2 ok, no network <kind>".
use std::fs;
use std::hint::black_box;
use std::io::{Read, Write};
use std::net::{Shutdown, SocketAddr, TcpStream, UdpSocket};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::*};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

unsafe extern "C" {
    fn __mac_thread_mode() -> i32;
}

fn check(p: &mut u32, t: &mut u32, name: &str, ok: bool, detail: String) {
    *t += 1;
    if ok {
        *p += 1;
    }
    println!("{:<6} {} {}", name, if ok { "ok" } else { "FAIL" }, detail);
}

fn fs_work(base: &Path, k: u32) -> std::io::Result<String> {
    let dir = base.join(format!("mp-io-{k}"));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir(&dir)?;
    let mut sizes = 0u64;
    for f in 0..4u32 {
        let data: Vec<u8> = (0..(5000 + 1000 * f + k)).map(|i| (i * (k + 3) + f) as u8).collect();
        let p = dir.join(format!("f{f}.bin"));
        fs::File::create(&p)?.write_all(&data)?;
        let mut back = Vec::new();
        fs::File::open(&p)?.read_to_end(&mut back)?;
        if back != data {
            return Err(std::io::Error::other(format!("{} read back differs", p.display())));
        }
        sizes += fs::metadata(&p)?.len();
    }
    let n = fs::read_dir(&dir)?.count();
    fs::rename(dir.join("f0.bin"), dir.join("renamed.bin"))?;
    let renamed = dir.join("renamed.bin").exists() && !dir.join("f0.bin").exists();
    // not remove_dir_all: see main()
    for e in fs::read_dir(&dir)?.collect::<Vec<_>>() {
        fs::remove_file(e?.path())?;
    }
    fs::remove_dir(&dir)?;
    Ok(format!("t{k}: {n} files, {sizes} bytes, renamed {renamed}, gone {}", !dir.exists()))
}

fn tcp(addr: SocketAddr) -> std::io::Result<(String, String)> {
    let mut s = TcpStream::connect_timeout(&addr, Duration::from_secs(10))?;
    s.set_read_timeout(Some(Duration::from_secs(10)))?;
    let mut greeting = Vec::new();
    let mut byte = [0u8; 1];
    while !greeting.ends_with(b"\n") {
        if s.read(&mut byte)? == 0 {
            break;
        }
        greeting.push(byte[0]);
    }
    s.write_all(b"ping-tcp")?;
    let mut echo = [0u8; 8];
    s.read_exact(&mut echo)?;
    s.shutdown(Shutdown::Write)?;
    Ok((String::from_utf8_lossy(&greeting).into_owned(), String::from_utf8_lossy(&echo).into_owned()))
}

fn udp(addr: SocketAddr) -> std::io::Result<String> {
    let u = UdpSocket::bind("0.0.0.0:0")?;
    u.set_read_timeout(Some(Duration::from_secs(10)))?;
    u.send_to(b"ping-udp", addr)?;
    let mut buf = [0u8; 64];
    let (n, from) = u.recv_from(&mut buf)?;
    Ok(format!("{} from {from}", String::from_utf8_lossy(&buf[..n])))
}

fn main() {
    let (mut p, mut t) = (0u32, 0u32);
    let mut fs_lines = String::new();
    let mode = unsafe { __mac_thread_mode() };
    println!("thread mode {mode} (2 MP, 1 cooperative, 0 none)");

    let base = ["/std-test", "/Macintosh HD"]
        .iter()
        .map(PathBuf::from)
        .find(|d| fs::metadata(d).map(|m| m.is_dir()).unwrap_or(false))
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_default());
    println!("base {}", base.display());

    // remove_dir_all on the main thread, of a folder of 3 files (a check of the C library's
    // readdir while entries are deleted, independent of threads).
    {
        let d = base.join("mp-io-rda");
        let _ = fs::create_dir(&d);
        for f in 0..3 {
            let _ = fs::write(d.join(format!("x{f}")), b"x");
        }
        let r = fs::remove_dir_all(&d);
        fs_lines += &format!("main remove_dir_all of 3 files: {r:?}, gone {}\n", !d.exists());
        if d.exists() {
            for e in fs::read_dir(&d).into_iter().flatten().flatten() {
                let _ = fs::remove_file(e.path());
            }
            let _ = fs::remove_dir(&d);
        }
    }

    // fs from 4 threads; main counts while they work.
    {
        let busy = Arc::new(AtomicBool::new(true));
        let hs: Vec<_> = (0..4u32)
            .map(|k| {
                let base = base.clone();
                thread::spawn(move || fs_work(&base, k))
            })
            .collect();
        let t0 = Instant::now();
        let mut loops = 0u64;
        while hs.iter().any(|h| !h.is_finished()) && t0.elapsed() < Duration::from_secs(60) {
            loops += 1;
            thread::yield_now();
        }
        busy.store(false, Relaxed);
        let rs: Vec<_> = hs.into_iter().map(|h| h.join().unwrap()).collect();
        for r in &rs {
            fs_lines += &format!("  {r:?}\n");
        }
        let ok = rs.iter().all(|r| matches!(r, Ok(s) if s.contains("4 files") && s.contains("renamed true, gone true")));
        check(&mut p, &mut t, "fs", ok, format!("4 threads in {} ms, main looped {loops} times meanwhile", t0.elapsed().as_millis()));
    }

    // println! from 4 threads at once.
    {
        let hs: Vec<_> = (0..4u32)
            .map(|k| {
                thread::spawn(move || {
                    for i in 0..5 {
                        println!("  print t{k} line {i:02} {}", "=".repeat((k * 7 + i) as usize % 20));
                    }
                })
            })
            .collect();
        let all = hs.into_iter().map(|h| h.join().is_ok()).all(|x| x);
        check(&mut p, &mut t, "print", all, "20 lines from 4 threads".into());
    }

    print!("{fs_lines}");
    // std::net from a thread.
    let addr: SocketAddr = ([10, 0, 2, 2], 47652).into();
    let h = thread::spawn(move || tcp(addr).map(|r| (r, udp(addr))));
    match h.join().unwrap() {
        Ok(((greeting, echo), u)) => {
            check(&mut p, &mut t, "net", greeting.starts_with("hello from the host") && echo == "ping-tcp"
                && matches!(&u, Ok(s) if s.starts_with("ping-udp")), format!("{greeting:?} {echo:?} {u:?}"));
            let summary = format!("std-mp io: {}/{} ok", black_box(p), black_box(t));
            if p == t {
                println!("{summary}");
            } else {
                println!("FAILED {p}/{t}");
            }
            std::mem::forget(summary);
        }
        Err(e) => {
            println!("net    no network from a thread: {e} ({:?}, os error {:?})", e.kind(), e.raw_os_error());
            let summary = format!("std-mp io: {}/{} ok, no network {:?}", black_box(p), black_box(t), e.kind());
            if p == t {
                println!("{summary}");
            } else {
                println!("FAILED {p}/{t}");
            }
            std::mem::forget(summary);
        }
    }
}
