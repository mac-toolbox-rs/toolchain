#!/usr/bin/env python3
"""Writes Cargo.toml of cargo 0.101.0 for Mac OS 9 from the published one.

    LIBC=/path/to/libc CRATES=/path/to/patched-crates manifest.py

Run it in cargo's folder, with the published Cargo.toml copied to
Cargo.toml.published. CRATES holds the crates of this folder's patches,
patched, each named as its patch is.
"""
import os
import re

LIBC = os.environ["LIBC"]
CRATES = os.environ["CRATES"]
s=open('Cargo.toml.published').read()
s=re.sub(r'\[dev-dependencies\.[^\]]*\]\n(?:[^\[\n].*\n)*','',s)
def r(a,b):
    global s
    assert s.count(a)==1,(a,s.count(a)); s=s.replace(a,b)
r('version = "0.4.49"\nfeatures = ["http2"]\n','version = "0.4.49"\nfeatures = ["static-curl", "rustls", "http2"]\ndefault-features = false\n')
r('[dependencies.curl-sys]\nversion = "0.4.88"\n','[dependencies.curl-sys]\nversion = "0.4.88"\ndefault-features = false\n')
r('features = [\n    "https",\n    "ssh",\n]\n','features = ["vendored-libgit2", "cred"]\ndefault-features = false\n')
r('[dependencies.git2-curl]\nversion = "0.22.0"\n','[dependencies.git2-curl]\nversion = "0.22.0"\ndefault-features = false\n')
r('version = "4.6.0"\nfeatures = ["wrap_help"]\n','version = "4.6.0"\n')
if '[workspace]' not in s: s+='\n[workspace]\n'
s += '\n[patch.crates-io]\nlibc = { path = "%s" }\n' % LIBC
PATCHED = [
    ("jobserver", "jobserver-0.1.34"),
    ("parking_lot_core", "parking_lot_core-0.9.12"),
    ("tempfile", "tempfile-3.27.0"),
    ("getrandom", "getrandom-0.4.3"),
    ("memmap2", "memmap2-0.9.11"),
    ("gix-index", "gix-index-0.53.0"),
    ("byteorder", "byteorder-1.5.0"),
    ("filetime", "filetime-0.2.29"),
    ("socket2", "socket2-0.6.4"),
    ("git2-curl", "git2-curl-0.22.0"),
    ("libgit2-sys", "libgit2-sys-0.18.7+1.9.6"),
    ("curl-sys", "curl-sys-0.4.90+curl-8.21.0"),
    ("gix-prompt", "gix-prompt-0.15.1"),
    ("rustls-ffi", "rustls-ffi-0.15.8"),
    ("getrandom3", "getrandom-0.3.3"),
    ("getrandom2", "getrandom-0.2.17"),
]
for name, folder in PATCHED:
    package = re.sub(r"(?<=getrandom)[23]$", "", name)
    renamed = 'package = "%s", ' % package if package != name else ""
    s += '%s = { %spath = "%s/%s" }\n' % (name, renamed, CRATES, folder)
open("Cargo.toml", "w").write(s)
