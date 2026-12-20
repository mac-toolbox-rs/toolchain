//! The first console line written from a spawned thread (std's default thread stack), then
//! allocations and a recursion of 24 frames there; main prints nothing before. Marker
//! "std-libc thrfirst: sum 300 ok" ("no threads ok" without a Thread Manager).
use std::hint::black_box;

#[inline(never)]
fn recurse(level: u32, target: u32) -> u64 {
    let mut buf = [0u8; 1000];
    buf[level as usize % 1000] = (level % 251) as u8;
    black_box(&mut buf);
    let b = black_box(Box::new(level));
    let below = if level < target { recurse(level + 1, target) } else { 0 };
    below + buf.iter().map(|&b| b as u64).sum::<u64>() + (*b as u64) * 0
}

fn main() {
    let h = std::thread::Builder::new().spawn(|| {
        println!("first println, from a thread");
        let v: Vec<String> = (0..50).map(|i| format!("s{i}")).collect();
        println!("second {}", v.len());
        recurse(0, black_box(24))
    });
    let expected: u64 = (0..=24u64).sum();
    let part = match h {
        Ok(h) => match h.join() {
            Ok(s) if s == expected => format!("sum {s} ok"),
            Ok(s) => format!("sum {s} WRONG"),
            Err(_) => "panicked".into(),
        },
        Err(_) => format!("no threads {}", black_box("ok")),
    };
    let m = format!("std-libc thrfirst: {part}");
    println!("{m}");
    std::mem::forget(m);
}
