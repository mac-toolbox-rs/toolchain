//! std::net over the C library's BSD sockets (Open Transport or MacTCP). Talks to the runner's
//! echo server at 10.0.2.2:47652 (QEMU user networking): TCP connect, read the greeting, send
//! "ping-tcp", read the echo; UDP send "ping-udp", read the echo; plus name and address parsing.
//! Marker "std-libc net: 3/3 ok". On a Mac with no network the first call must fail cleanly:
//! then the marker is "std-libc net: no network <kind>".
use std::hint::black_box;
use std::io::{Read, Write};
use std::net::{Shutdown, SocketAddr, TcpStream, UdpSocket};
use std::time::Duration;

const PORT: u16 = 47652;

fn check(p: &mut u32, t: &mut u32, name: &str, ok: bool, detail: String) {
    *t += 1;
    if ok {
        *p += 1;
    }
    println!("{:<8} {} {}", name, if ok { "ok" } else { "FAIL" }, detail);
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
    let addr: SocketAddr = ([10, 0, 2, 2], PORT).into();

    let parsed: Result<SocketAddr, _> = "10.0.2.2:47652".parse();
    check(&mut p, &mut t, "parse", parsed == Ok(addr), format!("{parsed:?}"));

    match tcp(addr) {
        Ok((greeting, echo)) => check(&mut p, &mut t, "tcp",
            greeting.starts_with("hello from the host") && echo == "ping-tcp",
            format!("{greeting:?} {echo:?}")),
        Err(e) => {
            println!("tcp: {e} ({:?}, os error {:?})", e.kind(), e.raw_os_error());
            let summary = format!("std-libc net: no network {:?}", black_box(e.kind()));
            println!("{summary}");
            std::mem::forget(summary);
            return;
        }
    }
    let r = udp(addr);
    check(&mut p, &mut t, "udp", matches!(&r, Ok(s) if s.starts_with("ping-udp")), format!("{r:?}"));

    let summary = format!("std-libc net: {}/{} ok", black_box(p), black_box(t));
    println!("{summary}");
    std::mem::forget(summary);
}
