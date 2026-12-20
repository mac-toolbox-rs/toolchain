//! The global allocator over the C library's malloc (one Memory Manager block each): alignments
//! 1 to 16 through Layout and through over-aligned types, a few thousand mixed-size allocations,
//! reallocations and frees with their contents checked, and the minimum alignment malloc gave.
//! Marker "std-libc alloc: N/N ok".
use std::alloc::{alloc, dealloc, realloc, Layout};
use std::hint::black_box;

fn check(p: &mut u32, t: &mut u32, name: &str, ok: bool, detail: String) {
    *t += 1;
    if ok {
        *p += 1;
    }
    println!("{:<8} {} {}", name, if ok { "ok" } else { "FAIL" }, detail);
}

#[repr(align(16))]
struct A16([u8; 24]);
#[repr(align(8))]
struct A8(u16);

fn main() {
    let (mut p, mut t) = (0u32, 0u32);

    // Layout alignments 1..=16 at several sizes, written and freed.
    let mut bad = 0;
    let mut minimum = usize::MAX;
    for align in [1usize, 2, 4, 8, 16] {
        for size in [1usize, 2, 3, 7, 8, 15, 16, 17, 100, 1000, 5000] {
            if size < align && align > 2 && size % align != 0 {
                // Layouts with size < align are legal; keep them.
            }
            let l = Layout::from_size_align(size, align).unwrap();
            let ptr = unsafe { alloc(l) };
            if ptr.is_null() || (ptr as usize) % align != 0 {
                bad += 1;
            } else {
                unsafe { ptr.write_bytes(0xa5, size) };
                if size >= 2 {
                    minimum = minimum.min(1 << (ptr as usize).trailing_zeros().min(16));
                }
                unsafe { dealloc(ptr, l) };
            }
        }
    }
    check(&mut p, &mut t, "layouts", bad == 0, format!("{bad} bad; smallest alignment seen {minimum}"));

    let boxes: Vec<Box<A16>> = (0..black_box(50)).map(|i| Box::new(A16([i as u8; 24]))).collect();
    let ok16 = boxes.iter().enumerate().all(|(i, b)| (&**b as *const A16 as usize) % 16 == 0 && b.0[23] == i as u8);
    let b8: Vec<Box<A8>> = (0..black_box(50)).map(|i| Box::new(A8(i))).collect();
    let ok8 = b8.iter().all(|b| (&**b as *const A8 as usize) % 8 == 0);
    check(&mut p, &mut t, "aligned", ok16 && ok8, format!("align16 {ok16} align8 {ok8}"));

    // Realloc keeps contents and alignment.
    let ok = unsafe {
        let l = Layout::from_size_align(16, 16).unwrap();
        let mut ptr = alloc(l);
        for i in 0..16 {
            *ptr.add(i) = i as u8;
        }
        let mut good = true;
        let mut size = 16;
        for new in [40usize, 300, 2000, 24] {
            ptr = realloc(ptr, Layout::from_size_align(size, 16).unwrap(), new);
            good &= !ptr.is_null() && (ptr as usize) % 16 == 0;
            good &= (0..16.min(new)).all(|i| *ptr.add(i) == i as u8);
            size = new;
        }
        dealloc(ptr, Layout::from_size_align(size, 16).unwrap());
        good
    };
    check(&mut p, &mut t, "realloc", ok, String::new());

    // Churn: 4000 mixed-size allocations in a pseudo-random order, each filled with a pattern
    // that is checked before it is freed.
    let mut seed = black_box(12345u32);
    let mut next = || {
        seed = seed.wrapping_mul(1103515245).wrapping_add(12345);
        seed >> 8
    };
    let mut live: Vec<Vec<u8>> = Vec::new();
    let mut corrupt = 0;
    let mut total = 0u64;
    for i in 0..4000u32 {
        let r = next();
        if !live.is_empty() && r % 3 == 0 {
            let v = live.swap_remove((r as usize / 3) % live.len());
            let tag = v.len() as u8;
            corrupt += v.iter().filter(|&&b| b != tag).count();
        } else {
            let n = (next() % 700) as usize + 1;
            total += n as u64;
            let mut v = vec![n as u8; n];
            if i % 7 == 0 {
                v.reserve(n * 2);
            }
            live.push(v);
        }
    }
    let left = live.len();
    for v in live.drain(..) {
        let tag = v.len() as u8;
        corrupt += v.iter().filter(|&&b| b != tag).count();
    }
    check(&mut p, &mut t, "churn", corrupt == 0, format!("{total} bytes, {left} live at the end, {corrupt} corrupt"));

    // A big block (more than 64 KB: the C library tries temporary memory for those).
    let big = vec![7u8; black_box(100_000)];
    check(&mut p, &mut t, "big", big.iter().all(|&b| b == 7), format!("{} bytes", big.len()));

    let summary = format!("std-libc alloc: {}/{} ok", black_box(p), black_box(t));
    println!("{summary}");
    std::mem::forget(summary);
}
