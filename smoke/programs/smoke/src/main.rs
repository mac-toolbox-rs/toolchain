//! Smoke test of std over the classic Mac OS C library.
//! Runtime smoke test for std on classic Mac OS: heap types, formatting,
//! clocks, sleep, OS error mapping, stdout and stderr.
//!
//! Prints one line per check, then the summary "std smoke: <passed>/<total> ok".
//! The summary is built at run time and leaked so it stays in RAM; run with
//! --marker "std-libc smoke: 10/10 ok". A failed check prints "FAIL" in its line and
//! the summary then has a smaller first number, so the marker is not built.
use std::collections::{BTreeMap, HashMap};
use std::hint::black_box;
use std::io;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

fn check(passed: &mut u32, total: &mut u32, name: &str, ok: bool, detail: String) {
    *total += 1;
    if ok {
        *passed += 1;
    }
    println!("{:<10} {} {}", name, if ok { "ok" } else { "FAIL" }, detail);
}

fn main() {
    let (mut p, mut t) = (0u32, 0u32);

    // String and format!
    let mut s = String::new();
    for i in 0..black_box(20u32) {
        s.push_str(&format!("{i},"));
    }
    check(&mut p, &mut t, "string", s.len() == 50 && s.starts_with("0,1,2,"), format!("len {}", s.len()));

    // Vec: grow past a chunk, sort, sum
    let mut v: Vec<u32> = (0..black_box(5000u32)).rev().collect();
    v.sort_unstable();
    let sum: u64 = v.iter().map(|&x| x as u64).sum();
    check(&mut p, &mut t, "vec", v[0] == 0 && v[4999] == 4999 && sum == 12_497_500, format!("sum {sum}"));

    // HashMap (random keys)
    let mut h = HashMap::new();
    for i in 0..black_box(500u32) {
        h.insert(format!("k{i}"), i * 3);
    }
    let hv = h.get("k123").copied();
    check(&mut p, &mut t, "hashmap", h.len() == 500 && hv == Some(369), format!("len {} k123 {:?}", h.len(), hv));

    // BTreeMap order
    let mut b = BTreeMap::new();
    for w in ["pear", "apple", "fig", "kiwi"] {
        b.insert(w, w.len());
    }
    let keys: Vec<&str> = b.keys().copied().collect();
    check(&mut p, &mut t, "btreemap", keys == ["apple", "fig", "kiwi", "pear"], format!("{keys:?}"));

    // format! with width, hex, float
    let f = format!("{:>6}|{:#x}|{:.2}", black_box(42), black_box(255), black_box(1.5f64));
    check(&mut p, &mut t, "format", f == "    42|0xff|1.50", f.clone());

    // SystemTime: after 1980 (the Plus profile's clock is in 1986)
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    let secs = since.as_ref().map(|d| d.as_secs()).unwrap_or(0);
    check(&mut p, &mut t, "systime", secs > 315_532_800, format!("unix {secs}"));

    // Instant and a 1 s sleep
    let start = Instant::now();
    std::thread::sleep(Duration::from_secs(1));
    let ms = start.elapsed().as_millis();
    check(&mut p, &mut t, "sleep", (900..=2000).contains(&ms), format!("{ms} ms"));

    // Instant never goes back
    let mut last = Instant::now();
    let mut back = false;
    for _ in 0..1000 {
        let now = Instant::now();
        back |= now < last;
        last = now;
    }
    check(&mut p, &mut t, "instant", !back, String::new());

    // OS error mapping: errno ENOENT (the C library maps fnfErr to it)
    let e = io::Error::from_raw_os_error(black_box(2));
    let text = e.to_string();
    check(
        &mut p,
        &mut t,
        "oserror",
        e.kind() == io::ErrorKind::NotFound && e.raw_os_error() == Some(2) && text.contains("os error 2"),
        text,
    );

    // stderr
    eprintln!("stderr: this line went through eprintln");
    check(&mut p, &mut t, "stderr", true, String::new());

    let summary = format!("std-libc smoke: {}/{} ok", black_box(p), black_box(t));
    println!("{summary}");
    // Keep the summary in RAM after main returns (the runner reads RAM).
    std::mem::forget(summary);
}
