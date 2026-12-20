//! The host agent's test: standard output, error and input on the host's terminal, and the
//! exit status (tools/mac-run.py). It greets, echoes each line it reads with its length, and
//! ends with status 3 at the end of the input or 4 at the line "quit".
use std::io::{self, BufRead, Write};

fn main() {
    println!("hostio: hello from {}", std::env::consts::ARCH);
    eprintln!("hostio: this line is on standard error");
    print!("hostio: no newline, then flush... ");
    io::stdout().flush().unwrap();
    println!("done");
    let mut lines = 0;
    for line in io::stdin().lock().lines() {
        let line = line.unwrap();
        lines += 1;
        println!("line {lines}: {line:?} ({} bytes)", line.len());
        if line == "quit" {
            std::process::exit(4);
        }
    }
    println!("hostio: end of input after {lines} lines");
    std::process::exit(3);
}
