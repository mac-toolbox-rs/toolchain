#!/usr/bin/env python3
"""Check a host agent file: check-agent.py AGENT.BIN

The agent (agent/) is a MacBinary file, "Rust Host Agent" of type INIT and creator RDbg, whose
resource fork holds the 68k code resource INIT 128 and the PowerPC code fragment PPCA 128 (a
PEF container). This reads the file on its own, with no Mac SDK, so that it can check an
installed toolchain too, and prints what it found."""
import hashlib
import struct
import sys


def crc16(data):
    """CRC-16/XMODEM, MacBinary II's header checksum."""
    crc = 0
    for b in data:
        crc ^= b << 8
        for _ in range(8):
            crc = ((crc << 1) ^ 0x1021) if crc & 0x8000 else crc << 1
            crc &= 0xFFFF
    return crc


def resources(fork):
    """{(type, id): data} of a resource fork."""
    data_off, map_off, _, _ = struct.unpack(">IIII", fork[:16])
    m = fork[map_off:]
    types_off = struct.unpack(">H", m[24:26])[0]
    tl = m[types_off:]
    found = {}
    for i in range(struct.unpack(">H", tl[:2])[0] + 1):
        rtype, count, refs = struct.unpack(">4sHH", tl[2 + 8 * i:10 + 8 * i])
        for j in range(count + 1):
            rid, _, attr_off = struct.unpack(">hHI", tl[refs + 12 * j:refs + 12 * j + 8])
            at = data_off + (attr_off & 0xFFFFFF)
            size = struct.unpack(">I", fork[at:at + 4])[0]
            found[(rtype, rid)] = fork[at + 4:at + 4 + size]
    return found


def main():
    if len(sys.argv) != 2:
        sys.exit(__doc__.split("\n")[0])
    path = sys.argv[1]

    def fail(why):
        sys.exit(f"{path}: {why}")

    try:
        data = open(path, "rb").read()
    except OSError as e:
        fail(e.strerror)

    if len(data) < 128 or data[0] != 0 or data[74] != 0 or not 1 <= data[1] <= 63:
        fail("not a MacBinary file")
    if struct.unpack(">H", data[124:126])[0] != crc16(data[:124]):
        fail("the MacBinary header's checksum is wrong")
    name = data[2:2 + data[1]].decode("mac_roman")
    ftype, creator = data[65:69], data[69:73]
    dlen, rlen = struct.unpack(">II", data[83:91])
    rsrc_at = 128 + ((dlen + 127) & ~127)
    if rlen == 0 or rsrc_at + rlen > len(data):
        fail(f"no resource fork, or a short file (data fork {dlen}, resource fork {rlen})")
    if (name, ftype, creator) != ("Rust Host Agent", b"INIT", b"RDbg"):
        fail(f"{name!r}, type {ftype!r}, creator {creator!r}: not the host agent")
    try:
        res = resources(data[rsrc_at:rsrc_at + rlen])
    except struct.error:
        fail("the resource fork cannot be read")
    m68k, ppc = res.get((b"INIT", 128)), res.get((b"PPCA", 128))
    if not m68k:
        fail("no resource INIT 128 (the 68k code)")
    if not ppc or not ppc.startswith(b"Joy!peffpwpc"):
        fail("no resource PPCA 128 holding a PowerPC PEF container")
    listed = ", ".join(f"{t.decode('mac_roman')} {i} ({len(d)})" for (t, i), d in sorted(res.items()))
    print(f"{path}: {len(data)} bytes, sha256 {hashlib.sha256(data).hexdigest()}")
    print(f"  {name!r}, type INIT, creator RDbg; resources {listed}")


if __name__ == "__main__":
    main()
