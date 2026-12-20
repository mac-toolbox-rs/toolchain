//! Many thread_local! statics: std takes one pthread key for each, and the C library had 64.
//! 200 statics: 100 const-initialised Cell<u32> and 100 lazily initialised String (which has a
//! destructor, so std registers it). Every one is set and read back in the main thread, then,
//! where there is a Thread Manager, in a spawned thread (whose values must start fresh).
//! Marker "std-libc tls: 200 main, 200 thread ok", or "std-libc tls: 200 main, no threads ok"
//! when Builder::spawn gives an Err (System 3.0 on the Plus).
//! One small function per pair of statics: a single function with all 200 made the M68k
//! backend abort ("Cannot relax the instruction, value does not fit").
use std::cell::{Cell, RefCell};
use std::hint::black_box;

/// Checks the initial values of a pair, sets them from `salt`, and gives how many of the two
/// read back right.
macro_rules! pair {
    ($($f:ident $c:ident $s:ident $i:literal;)*) => {$(
        thread_local!(static $c: Cell<u32> = const { Cell::new($i) });
        thread_local!(static $s: RefCell<String> = RefCell::new(format!("s{}", black_box($i))));
        #[inline(never)]
        fn $f(salt: u32) -> u32 {
            if $c.get() != $i || !$s.with_borrow(|s| *s == format!("s{}", $i)) {
                return 0;
            }
            $c.set($i + salt);
            $s.with_borrow_mut(|s| s.push('x'));
            ($c.get() == $i + salt) as u32 + $s.with_borrow(|s| *s == format!("s{}x", $i)) as u32
        }
    )*
    const PAIRS: &[fn(u32) -> u32] = &[$($f),*];
    };
}

pair! {
    p0 C0 S0 0;
    p1 C1 S1 1;
    p2 C2 S2 2;
    p3 C3 S3 3;
    p4 C4 S4 4;
    p5 C5 S5 5;
    p6 C6 S6 6;
    p7 C7 S7 7;
    p8 C8 S8 8;
    p9 C9 S9 9;
    p10 C10 S10 10;
    p11 C11 S11 11;
    p12 C12 S12 12;
    p13 C13 S13 13;
    p14 C14 S14 14;
    p15 C15 S15 15;
    p16 C16 S16 16;
    p17 C17 S17 17;
    p18 C18 S18 18;
    p19 C19 S19 19;
    p20 C20 S20 20;
    p21 C21 S21 21;
    p22 C22 S22 22;
    p23 C23 S23 23;
    p24 C24 S24 24;
    p25 C25 S25 25;
    p26 C26 S26 26;
    p27 C27 S27 27;
    p28 C28 S28 28;
    p29 C29 S29 29;
    p30 C30 S30 30;
    p31 C31 S31 31;
    p32 C32 S32 32;
    p33 C33 S33 33;
    p34 C34 S34 34;
    p35 C35 S35 35;
    p36 C36 S36 36;
    p37 C37 S37 37;
    p38 C38 S38 38;
    p39 C39 S39 39;
    p40 C40 S40 40;
    p41 C41 S41 41;
    p42 C42 S42 42;
    p43 C43 S43 43;
    p44 C44 S44 44;
    p45 C45 S45 45;
    p46 C46 S46 46;
    p47 C47 S47 47;
    p48 C48 S48 48;
    p49 C49 S49 49;
    p50 C50 S50 50;
    p51 C51 S51 51;
    p52 C52 S52 52;
    p53 C53 S53 53;
    p54 C54 S54 54;
    p55 C55 S55 55;
    p56 C56 S56 56;
    p57 C57 S57 57;
    p58 C58 S58 58;
    p59 C59 S59 59;
    p60 C60 S60 60;
    p61 C61 S61 61;
    p62 C62 S62 62;
    p63 C63 S63 63;
    p64 C64 S64 64;
    p65 C65 S65 65;
    p66 C66 S66 66;
    p67 C67 S67 67;
    p68 C68 S68 68;
    p69 C69 S69 69;
    p70 C70 S70 70;
    p71 C71 S71 71;
    p72 C72 S72 72;
    p73 C73 S73 73;
    p74 C74 S74 74;
    p75 C75 S75 75;
    p76 C76 S76 76;
    p77 C77 S77 77;
    p78 C78 S78 78;
    p79 C79 S79 79;
    p80 C80 S80 80;
    p81 C81 S81 81;
    p82 C82 S82 82;
    p83 C83 S83 83;
    p84 C84 S84 84;
    p85 C85 S85 85;
    p86 C86 S86 86;
    p87 C87 S87 87;
    p88 C88 S88 88;
    p89 C89 S89 89;
    p90 C90 S90 90;
    p91 C91 S91 91;
    p92 C92 S92 92;
    p93 C93 S93 93;
    p94 C94 S94 94;
    p95 C95 S95 95;
    p96 C96 S96 96;
    p97 C97 S97 97;
    p98 C98 S98 98;
    p99 C99 S99 99;
}

fn round(salt: u32) -> u32 {
    PAIRS.iter().map(|f| f(salt)).sum()
}

fn main() {
    let main_ok = round(black_box(1000));
    println!("main thread: {main_ok}/200");
    let summary = match std::thread::Builder::new().spawn(|| round(black_box(2000))) {
        Ok(h) => {
            let t = h.join().unwrap_or(0);
            println!("spawned thread: {t}/200");
            // The main thread's values must be untouched by the other thread.
            let again = C7.get() == 1007 && S7.with_borrow(|s| s == "s7x");
            println!("main thread values kept: {again}");
            if main_ok == 200 && t == 200 && again {
                format!("std-libc tls: {main_ok} main, {t} thread ok")
            } else {
                format!("std-libc tls: FAIL {main_ok} {t} {again}")
            }
        }
        Err(e) => {
            println!("spawn: {e}");
            if main_ok == 200 {
                format!("std-libc tls: {main_ok} main, no threads ok")
            } else {
                format!("std-libc tls: FAIL {main_ok}")
            }
        }
    };
    println!("{summary}");
    std::mem::forget(summary);
}
