# The toolchain on Mac OS 9 itself

rustc, `pef-ld` and cargo run on Mac OS 9 (PowerPC): on 2026-12-23, `cargo run` there downloaded crates from crates.io,
compiled a `mac-toolbox-rs` program with its proc macros, linked it and opened its window. This folder has the changes to
crates that are not ours; the changes to LLVM, the SDK, Rust and libc are in the forks. Nothing here is part of a release,
and no script here builds it yet.

Each patch is named after the published crate that it is for:

```sh
cd socket2-0.6.4 && patch -p1 < .../self-host/cargo/socket2-0.6.4.patch
```

- `rustc/`: the crates that rustc links. `rust-experiment.patch` has the shortcuts in rustc that are not fit for the fork:
  a fixed sysroot (`/Macintosh HD/std-test/sysroot`), `rustc_driver` as an rlib, arguments from a file, and the console
  functions `host_begin` and `host_end`, which are not here.
  `jobserver` (here and in `cargo/`) needs the C library's `pthread_kill`, from https://github.com/mac-toolbox-rs/mac-sdk/pull/10.
- `cargo/`: cargo 0.101.0 with libgit2, SQLite, and curl over rustls and HTTP/2. `manifest.py` writes its `Cargo.toml`,
  with the patched crates. `cargo-0.101.0.patch` is a test program: it takes its command from
  `/Macintosh HD/std-test/commands.txt`. It has no SSH.
- `just/`: just 1.46.0, with a test program (`src/bin_mac.rs`). Listing, evaluating and dry runs match the host; recipes
  have not been tried since programs can start other programs.
- `rust-analyzer/`: rust-analyzer as a language server for an editor on the Mac; it has a README of its own.
- `pefld.cpp`: `pef-ld` as a program on the Mac. It makes the application of the linker's MacBinary file. It links with
  lld's PEF library and the SDK's C library.

cargo's TLS uses `rustls-rustcrypto`, an alpha that nobody has audited, and Mozilla's root certificates as they were when
cargo was built. The Mac's clock must be right.

The patches to a crate are under that crate's own licence.
