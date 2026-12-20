//! Memory: a big `Vec` (512 KB, filled and checked), `try_reserve` of 1 GB, which must fail with
//! an allocation error (the C library's `malloc` returns NULL when neither the heap nor temporary
//! memory has the block), 2,000 small boxes (10,000 took more than 10 minutes on a Mac Plus, where each NewPtr walks
//! the heap's blocks), and a thread with a 256 KB stack that recurses 200
//! frames of 1 KB. Prints the times and writes them to `std-result.txt`.
//! Marker "std-libc mem: 4/4 ok" ("3/3" without a Thread Manager).
use std::hint::black_box;
use std::io::Write as _;
use std::time::Instant;

fn check(p: &mut u32, t: &mut u32, out: &mut String, name: &str, ok: bool, detail: String) {
    *t += 1;
    if ok {
        *p += 1;
    }
    let line = format!("{:<10} {} {}\n", name, if ok { "ok" } else { "FAIL" }, detail);
    print!("{line}");
    out.push_str(&line);
}

#[inline(never)]
fn recurse(level: u32, target: u32) -> u64 {
    let mut buf = [0u8; 1000];
    buf[level as usize % 1000] = (level % 251) as u8;
    black_box(&mut buf);
    let below = if level < target { recurse(level + 1, target) } else { 0 };
    below + buf.iter().map(|&b| b as u64).sum::<u64>()
}

const BOXES: u32 = 2_000;

fn main() {
    let (mut p, mut t) = (0u32, 0u32);
    let mut out = String::new();

    let start = Instant::now();
    let n = black_box(512 * 1024);
    let big = vec![0xA5u8; n];
    let ok = big.len() == n && big.iter().all(|&b| b == 0xA5);
    drop(big);
    check(&mut p, &mut t, &mut out, "big vec", ok, format!("{n} bytes, {:?}", start.elapsed()));

    let mut v: Vec<u8> = Vec::new();
    let r = v.try_reserve(black_box(1 << 30));
    let text = format!("{r:?}");
    check(&mut p, &mut t, &mut out, "reserve", r.is_err() && text.contains("AllocError"), text);

    let start = Instant::now();
    let boxes: Vec<Box<[u32; 2]>> = (0..black_box(BOXES)).map(|i| Box::new([i, !i])).collect();
    let made = start.elapsed();
    let ok = boxes.iter().enumerate().all(|(i, b)| b[0] == i as u32 && b[1] == !(i as u32));
    let start = Instant::now();
    drop(boxes);
    check(&mut p, &mut t, &mut out, "boxes", ok, format!("{BOXES} made in {made:?}, freed in {:?}", start.elapsed()));

    let expected: u64 = (0..=200u32).map(|l| (l % 251) as u64).sum();
    match std::thread::Builder::new().stack_size(256 * 1024).spawn(|| recurse(0, black_box(200))) {
        Ok(h) => {
            let r = h.join();
            let ok = matches!(r, Ok(s) if s == expected);
            check(&mut p, &mut t, &mut out, "big thread", ok, "256 KB stack, 200 frames of 1 KB".into());
        }
        Err(e) => {
            let line = format!("big thread: {e:?}\n");
            print!("{line}");
            out.push_str(&line);
        }
    }
    write_result(&out);
    let summary = format!("std-libc mem: {}/{} ok", black_box(p), black_box(t));
    println!("{summary}");
    std::mem::forget(summary);
}

/// Writes the result file and flushes it (fsync flushes the volume; once more after closing).
fn write_result(text: &str) {
    for path in ["std-test:std-result.txt", "std-result.txt"] {
        if let Ok(mut f) = std::fs::File::create(path) {
            let _ = f.write_all(text.as_bytes());
            drop(f);
            if let Ok(f) = std::fs::File::open(path) {
                let _ = f.sync_all();
            }
            return;
        }
    }
}
