#!/usr/bin/env python3
"""Make the fat extension: pack.py 68K.bin PPC.pef OUT.bin MAC_SDK

Adds the PowerPC code fragment to the 68k file as the resource PPCA 128. Stops when a mangled
Rust name is in either half (PowerPC traceback tables name functions): it holds the crate's hash,
which changes with the rustc version, and agent.bin would then depend on the compiler's commit.
Such a function gets a fixed name (as in src/serial.rs)."""
import re
import sys
sys.dont_write_bytecode = True
m68k, pef, out, sdk = sys.argv[1:5]
sys.path.insert(0, sdk + "/tools/link")
import macres
name, ftype, creator, data, rsrc = macres.read_macbinary(open(m68k, "rb").read())
resources = [r for r in macres.read_resource_fork(rsrc) if r[0] != b"PPCA"]
resources.append((b"PPCA", 128, open(pef, "rb").read()))
for r in resources:
    mangled = re.search(rb"_R[A-Z][0-9A-Za-z_]{6,}|_ZN[0-9]+[A-Za-z_]", r[2])
    if mangled:
        sys.exit("pack.py: a mangled name in %s %d: %s" % (r[0].decode(), r[1], mangled.group().decode()))
open(out, "wb").write(macres.macbinary(name, ftype, creator, data, macres.resource_fork(resources)))
