//! The first console line written 40 frames (about 42 KB) deep in the default 64 KB main stack.
//! On 68k QuickDraw takes stack for the console window's first drawing in proportion to what is
//! free; it must adapt, and the C library must not report an overflow. Marker
//! "std-libc deepfirst: sum <n> ok".
use std::hint::black_box;

#[inline(never)]
fn recurse(level: u32, target: u32) -> u64 {
    let mut buf = [0u8; 1000];
    buf[level as usize % 1000] = (level % 251) as u8;
    black_box(&mut buf);
    let below = if level < target {
        recurse(level + 1, target)
    } else {
        println!("first println, {level} frames deep");
        let b = black_box(Box::new(7u64));
        *b - 7
    };
    below + buf.iter().map(|&b| b as u64).sum::<u64>()
}

fn main() {
    let s = recurse(0, black_box(40));
    let expected: u64 = (0..=40u64).sum();
    let m = format!("std-libc deepfirst: sum {} {}", s, if s == expected { "ok" } else { "WRONG" });
    println!("{m}");
    std::mem::forget(m);
}
