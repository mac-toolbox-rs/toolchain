# rust-analyzer on Mac OS 9

`rust-analyzer` as a language server for an editor on Mac OS 9 (PowerPC), 2026-12-27. It ran in Mac OS 9.2.1 in QEMU, in the
IDE CodeWyrm. With the libraries' analysis from a file it is ready in about 2.5 seconds, on a Mac with 256 MB.

- `rust-analyzer.patch` is for `src/tools/rust-analyzer` of our fork of Rust, commit `a746d14ad501` (`patch -p1` there). It keeps
  at most four syntax trees of library files, reads the libraries one at a time, has smaller stacks and buffers, no 64-bit
  atomics, and two new crates of code: `crates/image` (its memory as a file) and `crates/hir/src/export.rs`. It is an
  experiment, not fit for the fork: some limits come from variables (`RA_...`), and proc macros are not expanded.
- The other patches are for the published crates that they are named after. The paths in `Cargo.toml` are examples:
  `../rcrates/` has the crates patched in `../rustc/` and `../cargo/`, `../vend/` those of this folder.
- Build it with `--cfg no_salsa_async_drops -C llvm-args=-enable-global-merge=false`, or the image does not fit the program.

It takes the project from a `rust-project.json`, and needs no cargo. It knows the standard library and the Toolbox crates,
not other crates that a program uses.
