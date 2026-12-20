"""The program under test: a MacBinary file (what the toolchain's linkers write as NAME.bin)."""
import dataclasses
import re
from pathlib import Path


class ProgramError(Exception):
    pass


def crc_xmodem(data):
    """The CRC of a MacBinary II header (CRC-CCITT, polynomial 0x1021, start 0)."""
    crc = 0
    for byte in data:
        crc ^= byte << 8
        for _ in range(8):
            crc = ((crc << 1) ^ 0x1021) & 0xFFFF if crc & 0x8000 else (crc << 1) & 0xFFFF
    return crc


@dataclasses.dataclass
class Program:
    path: Path
    name: str          # the Mac file name (the MacBinary header's): what CurApName shows
    ftype: bytes
    creator: bytes
    data: bytes
    rsrc: bytes
    macbinary: bytes

    @property
    def cpu(self):
        """'ppc' when the data fork is a PEF container, else '68k' (CODE resources)."""
        return "ppc" if self.data[:8] == b"Joy!peff" else "68k"


def parse_macbinary(blob):
    """(name, type, creator, data, rsrc) of a valid MacBinary file, else None."""
    if len(blob) < 128 or blob[0] != 0 or blob[74] != 0 or blob[82] != 0 or not 1 <= blob[1] <= 63:
        return None
    if int.from_bytes(blob[124:126], "big") != crc_xmodem(blob[:124]):
        return None
    data_len = int.from_bytes(blob[83:87], "big")
    rsrc_len = int.from_bytes(blob[87:91], "big")
    data = blob[128:128 + data_len]
    rsrc_at = 128 + (data_len + 127) // 128 * 128
    rsrc = blob[rsrc_at:rsrc_at + rsrc_len]
    if len(data) != data_len or len(rsrc) != rsrc_len:
        return None
    return blob[2:2 + blob[1]].decode("mac_roman"), blob[65:69], blob[69:73], data, rsrc


def make_macbinary(name, ftype, creator, data, rsrc, flags=0):
    """MacBinary II, as `hcopy -m` reads it."""
    name_bytes = name.encode("mac_roman")[:31]
    header = bytearray(128)
    header[1] = len(name_bytes)
    header[2:2 + len(name_bytes)] = name_bytes
    header[65:69], header[69:73] = ftype, creator
    header[73], header[101] = flags >> 8, flags & 0xFF
    header[83:87] = len(data).to_bytes(4, "big")
    header[87:91] = len(rsrc).to_bytes(4, "big")
    header[122] = header[123] = 129
    header[124:126] = crc_xmodem(header[:124]).to_bytes(2, "big")
    pad = lambda blob: blob + bytes(-len(blob) % 128)
    return bytes(header) + pad(data) + pad(rsrc)


def find_binary(path):
    """cargo's runner passes target/<triple>/release/NAME (or NAME-<hash>); NAME.bin is beside it."""
    path = Path(path)
    if path.suffix == ".bin":
        return path
    for candidate in (Path(str(path) + ".bin"), path.with_name(re.sub(r"-[0-9a-f]{16}$", "", path.name) + ".bin")):
        if candidate.is_file():
            return candidate
    return path


def load(path):
    path = find_binary(path)
    try:
        blob = Path(path).read_bytes()
    except OSError as error:
        raise ProgramError(f"cannot read the program {path}: {error}")
    parsed = parse_macbinary(blob)
    if not parsed:
        raise ProgramError(f"{path} is not a MacBinary file (the linkers write NAME.bin beside NAME)")
    name, ftype, creator, data, rsrc = parsed
    return Program(Path(path), name, ftype, creator, data, rsrc, blob)
