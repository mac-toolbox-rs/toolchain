//! std::thread over the C library's threads, in whatever mode the C library chose: preemptive
//! Multiprocessing Services tasks (MP, PowerPC with MPLibrary 2.0+), the Thread Manager's
//! cooperative threads (COOP) or none (NONE). Prints the mode first; every check states what it
//! expects in that mode. Built with the feature `coop`, the program asks for COOP at link time.
//! Marker: "std-mp core: <MODE> <passed>/<total> ok", built only when every check passed.
use std::collections::hash_map::RandomState;
use std::collections::{HashSet, VecDeque};
use std::hash::BuildHasher;
use std::hint::black_box;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering::*};
use std::sync::{mpsc, Arc, Barrier, Condvar, LazyLock, Mutex, OnceLock, RwLock};
use std::thread;
use std::time::{Duration, Instant};

#[cfg(feature = "coop")]
#[no_mangle]
pub static __mac_thread_config: [u32; 2] = [0x5448_5244, 1];

unsafe extern "C" {
    fn __mac_thread_mode() -> i32;
    fn __mac_in_main_task() -> i32;
    fn __mac_errno_location() -> *mut i32;
    fn close(fd: i32) -> i32;
    fn getentropy(buf: *mut u8, len: usize) -> i32;
}

#[cfg(target_arch = "powerpc")]
unsafe extern "C" {
    static __mac_mp_create_status: i32;
}

/// thread::spawn, saying MPCreateTask's result when it fails.
fn sp<F, T>(f: F) -> thread::JoinHandle<T>
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    match thread::Builder::new().spawn(f) {
        Ok(h) => h,
        Err(e) => {
            #[cfg(target_arch = "powerpc")]
            let st = unsafe { __mac_mp_create_status };
            #[cfg(not(target_arch = "powerpc"))]
            let st = 0;
            panic!("spawn failed: {e}; MPCreateTask status {st}")
        }
    }
}

struct Score {
    p: u32,
    t: u32,
}

impl Score {
    fn check(&mut self, name: &str, ok: bool, detail: String) {
        self.t += 1;
        if ok {
            self.p += 1;
        }
        println!("{:<11} {} {}", name, if ok { "ok" } else { "FAIL" }, detail);
    }
}

fn busy(n: u32) -> u32 {
    let mut x = 0u32;
    for i in 0..n {
        x = black_box(x.wrapping_add(i));
    }
    x
}

static DROPS: AtomicU32 = AtomicU32::new(0);
struct CountDrop(#[allow(dead_code)] u32);
impl Drop for CountDrop {
    fn drop(&mut self) {
        DROPS.fetch_add(1, SeqCst);
    }
}
thread_local! {
    static TL_ID: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    static TL_DROP: std::cell::RefCell<Option<CountDrop>> = const { std::cell::RefCell::new(None) };
}

fn main() {
    let mode = unsafe { __mac_thread_mode() };
    let mode_name = match mode {
        2 => "MP",
        1 => "COOP",
        _ => "NONE",
    };
    println!("thread mode: {mode_name} ({mode}), main task {}", unsafe { __mac_in_main_task() });
    let mp = mode == 2;
    let mut s = Score { p: 0, t: 0 };

    let par = thread::available_parallelism();
    s.check("parallel", matches!(par, Ok(n) if n.get() >= 1), format!("{par:?}"));

    if mode == 0 {
        let r = thread::Builder::new().spawn(|| 1);
        s.check("nothreads", r.is_err(), format!("{:?}", r.err().map(|e| e.kind())));
        finish(mode_name, s);
        return;
    }

    // Join results and the task-side identity.
    let hs: Vec<_> = (0..10u32)
        .map(|i| sp(move || (i * i, unsafe { __mac_in_main_task() })))
        .collect();
    let rs: Vec<_> = hs.into_iter().map(|h| h.join().unwrap()).collect();
    let sum: u32 = rs.iter().map(|r| r.0).sum();
    let on_main = rs.iter().filter(|r| r.1 != 0).count();
    s.check(
        "join",
        sum == 285 && on_main == if mp { 0 } else { 10 },
        format!("sum {sum}, {on_main}/10 said main task"),
    );

    // Preemption: a worker that never yields, and the main thread busy too, both progress.
    if mp {
        let stop = Arc::new(AtomicBool::new(false));
        let spins = Arc::new(AtomicU32::new(0));
        let other = Arc::new(AtomicU32::new(0));
        let (st, spn) = (stop.clone(), spins.clone());
        let spinner = sp(move || {
            while !st.load(Relaxed) {
                spn.fetch_add(1, Relaxed);
            }
        });
        let (st2, ot) = (stop.clone(), other.clone());
        let second = sp(move || {
            while !st2.load(Relaxed) {
                ot.fetch_add(1, Relaxed);
                busy(100);
            }
        });
        // main spins 400 ms without any call that waits
        let t0 = Instant::now();
        let mut main_loops = 0u32;
        let a0 = spins.load(Relaxed);
        while t0.elapsed() < Duration::from_millis(400) {
            main_loops += 1;
            busy(50);
        }
        let a1 = spins.load(Relaxed);
        let b1 = other.load(Relaxed);
        stop.store(true, Relaxed);
        let j = spinner.join().is_ok() && second.join().is_ok();
        s.check(
            "preempt",
            j && a1 > a0 && b1 > 0 && main_loops > 0,
            format!("main {main_loops} loops; spinner +{}, second {b1} during main's spin", a1 - a0),
        );
    } else {
        println!("preempt     skipped (cooperative: a worker that never yields would stop the program)");
    }

    // Unsynchronised read-modify-write: loses updates only when threads interleave inside it.
    // Measured on one processor (tests/mpsched): MP tasks of equal weight are switched among
    // themselves when the main thread runs, so main computes (no calls) until they are done.
    {
        let c = Arc::new(AtomicU32::new(0));
        let done = Arc::new(AtomicU32::new(0));
        // Each thread runs until the threads have seen 40 switches between them (a store by
        // another thread since its own last one), or 6 s. The quantum is long (tens of ms).
        let seen = Arc::new(AtomicU32::new(0));
        let t0 = Instant::now();
        let hs: Vec<_> = (0..4)
            .map(|_| {
                let (c, done, seen) = (c.clone(), done.clone(), seen.clone());
                sp(move || {
                    let mut mine = 0u32;
                    let mut last = u32::MAX;
                    while seen.load(Relaxed) < 40 && t0.elapsed() < Duration::from_secs(6) {
                        for _ in 0..1000 {
                            let v = c.load(Relaxed);
                            if last != u32::MAX && v != last {
                                seen.fetch_add(1, Relaxed);
                            }
                            busy(3);
                            c.store(v + 1, Relaxed);
                            last = v + 1;
                        }
                        mine += 1000;
                        if !mp {
                            thread::yield_now();
                        }
                    }
                    done.fetch_add(1, Release);
                    mine
                })
            })
            .collect();
        while done.load(Acquire) < 4 {
            if mp { busy(1000); } else { thread::yield_now(); }
        }
        let mines: Vec<u32> = hs.into_iter().map(|h| h.join().unwrap()).collect();
        let all: u32 = mines.iter().sum();
        let ms = t0.elapsed().as_millis();
        let got = c.load(SeqCst);
        let ok = if mp { got < all } else { got == all };
        s.check(
            "race",
            ok,
            format!("{got} of {all} ({} lost), {} switches, k per thread {:?}, {ms} ms", all - got, seen.load(Relaxed), mines.iter().map(|m| m / 1000).collect::<Vec<_>>()),
        );
    }

    // The same with fetch_add, a CAS loop and a Mutex (no yields anywhere): exact.
    {
        let a = Arc::new(AtomicU32::new(0));
        let b = Arc::new(AtomicU32::new(0));
        let m = Arc::new(Mutex::new(0u32));
        let n = 50_000u32;
        let hs: Vec<_> = (0..4)
            .map(|_| {
                let (a, b, m) = (a.clone(), b.clone(), m.clone());
                sp(move || {
                    for _ in 0..n {
                        a.fetch_add(1, Relaxed);
                        let mut cur = b.load(Relaxed);
                        loop {
                            match b.compare_exchange_weak(cur, cur + 1, AcqRel, Relaxed) {
                                Ok(_) => break,
                                Err(x) => cur = x,
                            }
                        }
                        let mut g = m.lock().unwrap();
                        let v = *g;
                        busy(5);
                        *g = v + 1;
                    }
                })
            })
            .collect();
        hs.into_iter().for_each(|h| h.join().unwrap());
        let (x, y, z) = (a.load(SeqCst), b.load(SeqCst), *m.lock().unwrap());
        s.check("counters", x == 4 * n && y == 4 * n && z == 4 * n, format!("add {x} cas {y} mutex {z}"));
    }

    // malloc/free from several threads at once; blocks freed by another thread; realloc;
    // 4096-byte alignment.
    {
        let (tx, rx) = mpsc::channel::<Vec<u8>>();
        let bad = Arc::new(AtomicU32::new(0));
        let freer = {
            let bad = bad.clone();
            sp(move || {
                let mut n = 0u32;
                for v in rx {
                    let tag = v[0];
                    if v.iter().any(|&b| b != tag) {
                        bad.fetch_add(1, SeqCst);
                    }
                    n += 1;
                }
                n
            })
        };
        let hs: Vec<_> = (0..6u32)
            .map(|t| {
                let tx = tx.clone();
                let bad = bad.clone();
                sp(move || {
                    let mut seed = 12345u32 + t * 7919;
                    let mut keep: Vec<Vec<u8>> = Vec::new();
                    for i in 0..1500u32 {
                        seed = seed.wrapping_mul(1103515245).wrapping_add(12345);
                        // the 68k partition (q800, 7.6.1) ran out with these sizes among 7 thread stacks
                        let (big, small) = if cfg!(target_arch = "m68k") { (16384, 512) } else { (65536, 2048) };
                        let size = 1 + (seed >> 8) as usize % if i % 100 == 0 { big } else { small };
                        let tag = (seed >> 3) as u8;
                        let mut v = vec![tag; size];
                        if i % 7 == 0 {
                            v.resize(size * 3, tag); // realloc
                        }
                        if v.iter().any(|&b| b != tag) {
                            bad.fetch_add(1, SeqCst);
                        }
                        match i % 3 {
                            0 => tx.send(v).unwrap(),
                            1 => keep.push(v),
                            _ => drop(v),
                        }
                        if !mp && i % 10 == 0 {
                            // cooperative threads: let the freer run, or the channel holds
                            // everything sent (several MB) when the producers finish
                            thread::yield_now();
                        }
                        if keep.len() > if cfg!(target_arch = "m68k") { 10 } else { 40 } {
                            let k = keep.swap_remove((seed as usize) % keep.len());
                            if k.iter().any(|&b| b != k[0]) {
                                bad.fetch_add(1, SeqCst);
                            }
                        }
                    }
                    let layout = std::alloc::Layout::from_size_align(1000, 4096).unwrap();
                    let p = unsafe { std::alloc::alloc(layout) };
                    let aligned = !p.is_null() && (p as usize) % 4096 == 0;
                    if !p.is_null() {
                        unsafe { std::alloc::dealloc(p, layout) };
                    }
                    aligned
                })
            })
            .collect();
        drop(tx);
        let aligned = hs.into_iter().map(|h| h.join().unwrap()).all(|a| a);
        let freed = freer.join().unwrap();
        let b = bad.load(SeqCst);
        s.check("malloc", b == 0 && freed == 6 * 500 && aligned, format!("{b} bad, {freed} freed by another thread, aligned {aligned}"));
    }

    // mpsc ping-pong and a rendezvous channel.
    {
        let (to_b, from_a) = mpsc::channel::<u32>();
        let (to_a, from_b) = mpsc::channel::<u32>();
        let n = 5000u32;
        let b = sp(move || {
            let mut c = 0;
            for v in from_a {
                c += 1;
                if to_a.send(v + 1).is_err() {
                    break;
                }
            }
            c
        });
        let t0 = Instant::now();
        let mut v = 0u32;
        for _ in 0..n {
            to_b.send(v).unwrap();
            v = from_b.recv().unwrap();
        }
        drop(to_b);
        let c = b.join().unwrap();
        let ms = t0.elapsed().as_millis();
        let (stx, srx) = mpsc::sync_channel::<u32>(0);
        let p = sp(move || (0..1000u32).for_each(|i| stx.send(i).unwrap()));
        let ssum: u32 = srx.iter().sum();
        let pj = p.join().is_ok();
        s.check("pingpong", v == n && c == n && ssum == 499500 && pj, format!("{v} round trips in {ms} ms, rendezvous sum {ssum}"));
    }

    // Condvar: a bounded queue, 3 producers and 3 consumers; a timed wait nobody signals.
    {
        struct Q {
            q: Mutex<(VecDeque<u32>, u32)>,
            not_empty: Condvar,
            not_full: Condvar,
        }
        let q = Arc::new(Q { q: Mutex::new((VecDeque::new(), 0)), not_empty: Condvar::new(), not_full: Condvar::new() });
        let per = 3000u32;
        let prods: Vec<_> = (0..3u32)
            .map(|p| {
                let q = q.clone();
                sp(move || {
                    for i in 0..per {
                        let mut g = q.q.lock().unwrap();
                        while g.0.len() >= 8 {
                            g = q.not_full.wait(g).unwrap();
                        }
                        g.0.push_back(p * per + i);
                        drop(g);
                        q.not_empty.notify_one();
                    }
                })
            })
            .collect();
        let cons: Vec<_> = (0..3)
            .map(|_| {
                let q = q.clone();
                sp(move || {
                    let mut sum = 0u64;
                    loop {
                        let mut g = q.q.lock().unwrap();
                        while g.0.is_empty() && g.1 < 3 * per {
                            g = q.not_empty.wait(g).unwrap();
                        }
                        if g.0.is_empty() {
                            return sum;
                        }
                        sum += g.0.pop_front().unwrap() as u64;
                        g.1 += 1;
                        let done = g.1 == 3 * per;
                        drop(g);
                        q.not_full.notify_one();
                        if done {
                            q.not_empty.notify_all();
                        }
                    }
                })
            })
            .collect();
        prods.into_iter().for_each(|h| h.join().unwrap());
        let total: u64 = cons.into_iter().map(|h| h.join().unwrap()).sum();
        let want = (0..3 * per as u64).sum::<u64>();
        let (lock, cv) = (Mutex::new(()), Condvar::new());
        let t0 = Instant::now();
        let (_g, r) = cv.wait_timeout(lock.lock().unwrap(), Duration::from_millis(100)).unwrap();
        let ms = t0.elapsed().as_millis();
        s.check(
            "condvar",
            // Timing-sensitive: the main thread's timed wait polls (it may not block the
            // cooperative Mac), and lets other programs run in EventAvail once a tick, so an
            // emulator starved by its host overshoots: 1198 ms was seen with 4 QEMUs at once.
            // The upper bound only catches a wait that never times out.
            total == want && r.timed_out() && (80..3000).contains(&ms),
            format!("sum {total} (want {want}), timeout after {ms} ms (want 80..3000, timing-sensitive)"),
        );
    }

    // Thread-locals: each thread sees its own; destructors run once per thread.
    {
        DROPS.store(0, SeqCst);
        TL_ID.with(|c| c.set(999));
        let hs: Vec<_> = (1..=8u32)
            .map(|i| {
                sp(move || {
                    TL_ID.with(|c| c.set(i));
                    TL_DROP.with(|d| *d.borrow_mut() = Some(CountDrop(i)));
                    let mut ok = true;
                    for _ in 0..200 {
                        busy(50);
                        thread::yield_now();
                        ok &= TL_ID.with(|c| c.get()) == i;
                    }
                    ok
                })
            })
            .collect();
        let ok = hs.into_iter().map(|h| h.join().unwrap()).all(|b| b);
        let drops = DROPS.load(SeqCst);
        let mine = TL_ID.with(|c| c.get());
        s.check("tls", ok && drops == 8 && mine == 999, format!("own values {ok}, {drops} destructors, main {mine}"));
    }

    // errno is per thread: one thread fails close(1000) (EBADF) again and again while another
    // keeps its own errno value.
    {
        let stop = Arc::new(AtomicBool::new(false));
        let st = stop.clone();
        let a = sp(move || {
            let mut bad = 0u32;
            let mut n = 0u32;
            while !st.load(Relaxed) || n < 50 {
                let r = unsafe { close(1000) };
                let e = std::io::Error::last_os_error().raw_os_error();
                if r != -1 || e != Some(9) {
                    bad += 1;
                }
                n += 1;
                if !mp {
                    thread::yield_now();
                }
            }
            (n, bad)
        });
        let b = sp(move || {
            let mut bad = 0u32;
            unsafe { *__mac_errno_location() = 1234 };
            for _ in 0..2000 {
                busy(30);
                if unsafe { *__mac_errno_location() } != 1234 {
                    bad += 1;
                }
            }
            bad
        });
        let bb = b.join().unwrap();
        stop.store(true, Relaxed);
        let (n, ab) = a.join().unwrap();
        let ok = ab == 0 && if mp { bb == 0 } else { true };
        s.check("errno", ok, format!("{n} close(1000) gave EBADF with {ab} wrong; the other thread's errno changed {bb} times"));
    }

    // Entropy: different on every call, from every thread; HashMap keys per thread differ.
    {
        let hs: Vec<_> = (0..6)
            .map(|_| {
                sp(|| {
                    let mut v = Vec::new();
                    for _ in 0..100 {
                        let mut b = [0u8; 16];
                        unsafe { getentropy(b.as_mut_ptr(), 16) };
                        v.push(b);
                    }
                    (v, RandomState::new().hash_one(42u32))
                })
            })
            .collect();
        let mut all = HashSet::new();
        let mut hashes = HashSet::new();
        let mut n = 0;
        for h in hs {
            let (v, hh) = h.join().unwrap();
            n += v.len();
            all.extend(v);
            hashes.insert(hh);
        }
        s.check("entropy", all.len() == n && hashes.len() == 6, format!("{} distinct of {n}, {} distinct hash keys of 6", all.len(), hashes.len()));
    }

    // OnceLock, LazyLock, RwLock, Barrier.
    {
        static INITS: AtomicU32 = AtomicU32::new(0);
        static ONCE: OnceLock<u32> = OnceLock::new();
        static LAZY: LazyLock<u32> = LazyLock::new(|| {
            INITS.fetch_add(1, SeqCst);
            busy(20000);
            7
        });
        let barrier = Arc::new(Barrier::new(8));
        let rw = Arc::new(RwLock::new((0u32, 0u32)));
        let torn = Arc::new(AtomicUsize::new(0));
        let hs: Vec<_> = (0..8u32)
            .map(|i| {
                let (barrier, rw, torn) = (barrier.clone(), rw.clone(), torn.clone());
                sp(move || {
                    barrier.wait();
                    let o = *ONCE.get_or_init(|| {
                        INITS.fetch_add(1, SeqCst);
                        busy(20000);
                        i + 100
                    });
                    let l = *LAZY;
                    for k in 0..300u32 {
                        if i == 0 {
                            let mut g = rw.write().unwrap();
                            g.0 = k;
                            busy(10);
                            g.1 = k;
                        } else {
                            let g = rw.read().unwrap();
                            if g.0 != g.1 {
                                torn.fetch_add(1, SeqCst);
                            }
                        }
                    }
                    (o, l)
                })
            })
            .collect();
        let rs: Vec<_> = hs.into_iter().map(|h| h.join().unwrap()).collect();
        let same = rs.iter().all(|r| r.0 == rs[0].0 && r.1 == 7);
        let inits = INITS.load(SeqCst);
        let t = torn.load(SeqCst);
        s.check("once", same && inits == 2 && t == 0, format!("one value {same}, {inits} initialisers ran (want 2), {t} torn reads"));
    }

    // sleep: 8 threads sleep 300 ms at once.
    {
        let t0 = Instant::now();
        let hs: Vec<_> = (0..8).map(|_| sp(|| thread::sleep(Duration::from_millis(300)))).collect();
        hs.into_iter().for_each(|h| h.join().unwrap());
        let ms = t0.elapsed().as_millis();
        s.check("sleep", (290..1500).contains(&ms), format!("8 x 300 ms took {ms} ms"));
    }

    finish(mode_name, s);
}

fn finish(mode_name: &str, s: Score) {
    if s.p == s.t {
        let summary = format!("std-mp core: {} {}/{} ok", black_box(mode_name), black_box(s.p), black_box(s.t));
        println!("{summary}");
        std::mem::forget(summary);
    } else {
        println!("FAILED: {}/{}", s.p, s.t);
    }
}
