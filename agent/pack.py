#!/usr/bin/env python3
"""Make the fat extension: pack.py 68K.bin PPC.pef OUT.bin MAC_SDK

Adds the PowerPC code fragment to the 68k file as the resource PPCA 128."""
import sys
sys.dont_write_bytecode = True
m68k, pef, out, sdk = sys.argv[1:5]
sys.path.insert(0, sdk + "/tools/link")
import macres
name, ftype, creator, data, rsrc = macres.read_macbinary(open(m68k, "rb").read())
resources = [r for r in macres.read_resource_fork(rsrc) if r[0] != b"PPCA"]
resources.append((b"PPCA", 128, open(pef, "rb").read()))
open(out, "wb").write(macres.macbinary(name, ftype, creator, data, macres.resource_fork(resources)))
