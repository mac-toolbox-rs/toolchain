"""Disk images: Apple partition maps, blank HFS volumes, and HFS files through hfsutils.

Everything works on scratch files the runner owns. Ported from the std work area's macdisk.py
(toolchain-macos9/test-programs/rust-std), without its floppy (MOOF/GCR/MFS) half.
"""
import contextlib
import os
import platform
import shutil
import struct
import subprocess
import tempfile
from pathlib import Path

BLOCK = 512
DRIVER_TYPES = ("Apple_Driver", "Apple_Driver43", "Apple_Driver43_CD", "Apple_Driver_ATA", "Apple_Driver_ATAPI")


class DiskError(Exception):
    pass


def clone_file(source, target):
    """Copy on write where the file system has it (APFS, btrfs, XFS); else a plain copy."""
    target = Path(target)
    target.unlink(missing_ok=True)
    flag = "-c" if platform.system() == "Darwin" else "--reflink=auto"
    done = subprocess.run(["cp", flag, str(source), str(target)], capture_output=True)
    if done.returncode != 0:
        shutil.copyfile(source, target)
    target.chmod(0o644)


def read_partition_map(path):
    """[(index, type, name, start, count, status)] of an image's Apple partition map."""
    entries = []
    with open(path, "rb") as handle:
        index = 1
        while True:
            handle.seek(BLOCK * index)
            block = handle.read(BLOCK)
            if block[:2] != b"PM":
                break
            total, start, count = struct.unpack(">III", block[4:16])
            name = block[16:48].split(b"\0")[0].decode("mac_roman", "replace")
            kind = block[48:80].split(b"\0")[0].decode("ascii", "replace")
            status = struct.unpack(">I", block[88:92])[0]
            entries.append((index, kind, name, start, count, status))
            if index >= total:
                break
            index += 1
    return entries


def hfs_partition_number(path):
    """hfsutils' partition number (counting Apple_HFS partitions from 1) of the first HFS
    partition, or 0 for an image without a partition map (a flat volume)."""
    hfs = [e for e in read_partition_map(path) if e[1] == "Apple_HFS"]
    return 1 if hfs else 0


def _entry(total, start, count, name, kind, status):
    block = bytearray(BLOCK)
    block[0:2] = b"PM"
    block[4:16] = struct.pack(">III", total, start, count)
    block[16:48] = name.encode("mac_roman").ljust(32, b"\0")
    block[48:80] = kind.encode("ascii").ljust(32, b"\0")
    block[80:92] = struct.pack(">III", 0, count, status)
    return block


def load_drivers(donor):
    """The driver descriptor block and the driver partitions [(entry, start, blocks)] of a disk (or a
    device image header) that Apple's software partitioned. They are written back at the same block
    numbers, which the descriptor block holds."""
    try:
        with open(donor, "rb") as handle:
            ddm = bytearray(handle.read(BLOCK))
            if ddm[:2] != b"ER":
                raise DiskError(f"{donor} has no driver descriptor map")
            drivers, index = [], 1
            while True:
                handle.seek(BLOCK * index)
                entry = bytearray(handle.read(BLOCK))
                if entry[:2] != b"PM":
                    break
                total, start, count = struct.unpack(">III", entry[4:16])
                kind = entry[48:80].split(b"\0")[0].decode("ascii", "replace")
                status = struct.unpack(">I", entry[88:92])[0]
                if kind in DRIVER_TYPES and status & 1:
                    handle.seek(BLOCK * start)
                    data = handle.read(BLOCK * count)
                    if len(data) != BLOCK * count:
                        raise DiskError(f"{donor} ends inside its {kind} partition")
                    drivers.append((entry, start, data))
                if index >= total:
                    break
                index += 1
    except OSError as error:
        raise DiskError(f"cannot read the driver donor {donor}: {error}")
    if not drivers:
        raise DiskError(f"{donor} has no driver partitions")
    return ddm, drivers


def write_partitioned(out, volume_blocks, drivers, write_volume, label="Macintosh HD", status=0xB7):
    """Descriptor block, partition map, drivers (or none), then the HFS partition, which
    write_volume(handle) writes. Returns the HFS partition's first block."""
    if drivers:
        ddm, parts = bytearray(drivers[0]), drivers[1]
        start = max(at + len(data) // BLOCK for _, at, data in parts)
    else:
        parts, start = [], 64
        ddm = bytearray(BLOCK)
        ddm[0:2] = b"ER"
    total = start + volume_blocks
    ddm[2:8] = struct.pack(">HI", BLOCK, total)
    count = 2 + len(parts)
    entries = [_entry(count, 1, 63, "Apple", "Apple_partition_map", 0x37)]
    for entry, _, _ in parts:
        entry = bytearray(entry)
        entry[4:8] = struct.pack(">I", count)
        entries.append(entry)
    entries.append(_entry(count, start, volume_blocks, label, "Apple_HFS", status))
    with open(out, "wb") as handle:
        handle.write(ddm)
        for entry in entries:
            handle.write(entry)
        for _, at, data in parts:
            handle.seek(BLOCK * at)
            handle.write(data)
        handle.seek(BLOCK * start)
        write_volume(handle)
    return start


def wrap_flat_volume(out, flat, header):
    """A flat HFS volume (an Infinite Mac .dsk) in a partition map with the SCSI driver of a device
    image header (Infinite Mac's "Device Image Header (Apple SCSI 4.3 Driver).hda"), which a Quadra
    ROM boots from a SCSI disk."""
    size = os.path.getsize(flat)
    with open(flat, "rb") as handle:
        handle.seek(1024)
        if handle.read(2) != b"BD" or size % BLOCK:
            raise DiskError(f"{flat} is not a flat HFS volume")

    def volume(target):
        with open(flat, "rb") as source:
            shutil.copyfileobj(source, target, 1 << 22)
    return write_partitioned(out, size // BLOCK, load_drivers(header), volume)


def blank_volume(out, megabytes, name, driver_donor=None):
    """A partitioned disk with one empty HFS volume (hformat formats it), with the drivers of a
    donor (a Mac OS 9 disk's ATA drivers, which Mac OS 9 needs to mount it)."""
    drivers = load_drivers(driver_donor) if driver_donor else None
    start = max(at + len(data) // BLOCK for _, at, data in drivers[1]) if drivers else 64
    blocks = megabytes * 2048 - start
    # 0x4000037F is the status Mac OS 9 gives its own HFS partitions; with 0xB7 its ATA driver
    # did not mount the volume (run-std-test.py, measured).
    write_partitioned(out, blocks, drivers, lambda h: h.truncate((start + blocks) * BLOCK), name, 0x4000037F)
    if shutil.which("hformat") is None:
        raise DiskError("hformat (hfsutils) is not installed")
    home = tempfile.mkdtemp(prefix="hformat.", dir=os.path.dirname(os.path.abspath(out)))
    try:
        result = subprocess.run(["hformat", "-f", "-l", name, str(out), "1"], capture_output=True, text=True,
                                env=dict(os.environ, HOME=home))
    finally:
        shutil.rmtree(home, ignore_errors=True)
    if result.returncode != 0:
        raise DiskError(f"hformat failed: {(result.stderr or result.stdout).strip()}")


class Hfs:
    """One HFS volume of an image, used through hfsutils. Every call mounts, works and unmounts
    with its own $HOME (hfsutils keeps its current volume in $HOME/.hcwd)."""

    TOOLS = ("hmount", "humount", "hcopy", "hls", "hmkdir", "hdel")

    def __init__(self, image, home, partition=None):
        self.image = str(image)
        self.partition = hfs_partition_number(image) if partition is None else partition
        self.env = dict(os.environ, HOME=str(home))
        Path(home).mkdir(parents=True, exist_ok=True)
        for tool in self.TOOLS:
            if shutil.which(tool) is None:
                raise DiskError(f"{tool} (hfsutils) is not installed")

    def _run(self, command, check=True):
        result = subprocess.run(command, capture_output=True, env=self.env)
        if check and result.returncode != 0:
            text = (result.stderr or result.stdout).decode("mac_roman", "replace").strip()
            raise DiskError(f"{' '.join(command[:2])} failed: {text}")
        return result

    @contextlib.contextmanager
    def mounted(self):
        command = ["hmount", self.image] + ([str(self.partition)] if self.partition else [])
        mount = self._run(command, check=False)
        if mount.returncode != 0:
            raise DiskError("hmount: " + (mount.stderr or mount.stdout).decode("mac_roman", "replace").strip())
        try:
            yield
        finally:
            self._run(["humount"], check=False)

    def mkdir(self, path):
        with self.mounted():
            self._run(["hmkdir", path], check=False)

    def put(self, macbinary, path):
        """Copies a MacBinary file in as `path` (':'-separated, volume-relative), both forks."""
        with self.mounted():
            self._run(["hcopy", "-m", str(macbinary), path])

    def put_raw(self, file, path):
        with self.mounted():
            self._run(["hcopy", "-r", str(file), path])

    def delete(self, path):
        with self.mounted():
            return self._run(["hdel", path], check=False).returncode == 0

    def names(self, folder):
        """The names in a folder (one per line from `hls -1a`), or [] when it does not exist."""
        with self.mounted():
            done = self._run(["hls", "-1a", folder], check=False)
        if done.returncode != 0:
            return []
        return [n for n in done.stdout.decode("mac_roman", "replace").splitlines() if n]

    def get(self, path):
        """A file's data fork, or None when it is not there."""
        scratch = tempfile.mkdtemp(prefix="get.", dir=self.env["HOME"])
        try:
            target = Path(scratch) / "data"
            with contextlib.suppress(DiskError):
                with self.mounted():
                    done = self._run(["hcopy", "-r", path, str(target)], check=False)
                    if done.returncode == 0 and target.exists():
                        return target.read_bytes()
            return None
        finally:
            shutil.rmtree(scratch, ignore_errors=True)

    def batch(self, steps):
        """Several operations in one mount: [('del', path) | ('mkdir', path) | ('put', macbinary, path)]."""
        with self.mounted():
            for step in steps:
                if step[0] == "del":
                    self._run(["hdel", step[1]], check=False)
                elif step[0] == "mkdir":
                    self._run(["hmkdir", step[1]], check=False)
                elif step[0] == "put":
                    self._run(["hcopy", "-m", str(step[1]), step[2]])
                elif step[0] == "raw":
                    self._run(["hcopy", "-r", str(step[1]), step[2]])
