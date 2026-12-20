//! std::thread over the C library's cooperative pthreads (Thread Manager): spawn/join, Mutex,
//! Condvar, mpsc, thread-locals, yield_now, sleep in a thread, names and ids, a thread that
//! grows the heap.
//! Marker "std-libc threads: N/N ok". Without a Thread Manager (System 3.0 on the Plus),
//! Builder::spawn must return an Err: then the marker is "std-libc threads: no threads <kind>".
use std::cell::Cell;
use std::hint::black_box;
use std::sync::{mpsc, Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

fn check(p: &mut u32, t: &mut u32, name: &str, ok: bool, detail: String) {
    *t += 1;
    if ok {
        *p += 1;
    }
    println!("{:<8} {} {}", name, if ok { "ok" } else { "FAIL" }, detail);
}

thread_local!(static TL: Cell<u32> = const { Cell::new(1) });

fn main() {
    let (mut p, mut t) = (0u32, 0u32);

    let first = thread::Builder::new().name("worker".into()).spawn(|| {
        (black_box(6u32) * 7, thread::current().name().map(String::from))
    });
    let h = match first {
        Ok(h) => h,
        Err(e) => {
            println!("spawn: {e} ({:?}, os error {:?})", e.kind(), e.raw_os_error());
            let summary = format!("std-libc threads: no threads {:?}", black_box(e.kind()));
            println!("{summary}");
            std::mem::forget(summary);
            return;
        }
    };
    let r = h.join();
    check(&mut p, &mut t, "join", matches!(&r, Ok((42, Some(n))) if n == "worker"), format!("{r:?}"));

    // A thread must be able to grow the heap: 64 blocks of 4 KB and one of 256 KB. (Before the C
    // library called MaxApplZone, malloc in a thread gave NULL for all but small blocks.)
    let big = thread::spawn(|| {
        let blocks: Vec<Vec<u8>> = (0..64).map(|i| vec![i as u8; 4096]).collect();
        let one = vec![1u8; black_box(256 * 1024)];
        blocks.iter().map(|b| b.len()).sum::<usize>() + one.iter().map(|&b| b as usize).sum::<usize>()
    })
    .join();
    check(&mut p, &mut t, "heap", matches!(big, Ok(524288)), format!("{big:?}"));

    let counter = Arc::new(Mutex::new(0u32));
    let hs: Vec<_> = (0..3)
        .map(|_| {
            let c = Arc::clone(&counter);
            thread::spawn(move || {
                for _ in 0..300 {
                    *c.lock().unwrap() += 1;
                    thread::yield_now();
                }
            })
        })
        .collect();
    let joined = hs.into_iter().all(|h| h.join().is_ok());
    let n = *counter.lock().unwrap();
    check(&mut p, &mut t, "mutex", joined && n == 900, format!("count {n}"));

    let pair = Arc::new((Mutex::new(false), Condvar::new()));
    let pair2 = Arc::clone(&pair);
    let waker = thread::spawn(move || {
        thread::sleep(Duration::from_millis(100));
        *pair2.0.lock().unwrap() = true;
        pair2.1.notify_one();
    });
    let start = Instant::now();
    let mut ready = pair.0.lock().unwrap();
    while !*ready {
        ready = pair.1.wait(ready).unwrap();
    }
    drop(ready);
    let ms = start.elapsed().as_millis();
    check(&mut p, &mut t, "condvar", waker.join().is_ok() && ms >= 90, format!("{ms} ms"));

    let (lock, cv) = (Mutex::new(()), Condvar::new());
    let start = Instant::now();
    let (_g, res) = cv.wait_timeout(lock.lock().unwrap(), Duration::from_millis(200)).unwrap();
    let ms = start.elapsed().as_millis();
    check(&mut p, &mut t, "timeout", res.timed_out() && (150..2000).contains(&ms), format!("{ms} ms"));

    let (tx, rx) = mpsc::channel::<u32>();
    let prod = thread::spawn(move || {
        for i in 0..100 {
            tx.send(i).unwrap();
        }
    });
    let sum: u32 = rx.iter().sum();
    check(&mut p, &mut t, "channel", prod.join().is_ok() && sum == 4950, format!("sum {sum}"));

    let id_main = thread::current().id();
    let id_other = thread::spawn(|| thread::current().id()).join().unwrap();
    check(&mut p, &mut t, "ids", id_main != id_other, format!("{id_main:?} {id_other:?}"));

    TL.with(|c| c.set(5));
    let other = thread::spawn(|| {
        TL.with(|c| c.set(c.get() + 1));
        TL.with(|c| c.get())
    })
    .join()
    .unwrap();
    check(&mut p, &mut t, "tls", other == 2 && TL.with(|c| c.get()) == 5, format!("other {other}"));

    let r = thread::scope(|s| {
        let a = s.spawn(|| (1..=10u32).sum::<u32>());
        let b = s.spawn(|| (11..=20u32).sum::<u32>());
        a.join().unwrap() + b.join().unwrap()
    });
    check(&mut p, &mut t, "scope", r == 210, format!("{r}"));

    let summary = format!("std-libc threads: {}/{} ok", black_box(p), black_box(t));
    println!("{summary}");
    std::mem::forget(summary);
}
