"""The machines: q800 (68k code, System 7.5.3 from the hosted Run disk), os9-ppc and os9-68k
(Mac OS 9.2.1 on QEMU's mac99: PowerPC code, and 68k code in Mac OS 9's 68k emulator).

A machine prepares a base image once per session and a scratch copy per run, with the program in
System Folder:Startup Items (the system starts it after boot) and, for agent rows, the host agent
in the Extensions folder. Nothing outside the work folder is written.
"""
import shutil
import subprocess
from pathlib import Path

from . import disk

STARTUP = ":System Folder:Startup Items"
AGENT_PATH = ":System Folder:Extensions:Rust Host Agent"


class MachineError(Exception):
    pass


class Unavailable(Exception):
    """The machine cannot run here (no image): its rows are SKIPped."""


def qemu_binary(opts, name):
    return getattr(opts, name.replace("-", "_"), None) or name


class Machine:
    id = ""
    cpu = ""
    ram_mb = 128
    lowmem_logical = False          # read low memory with memsave (logical), not pmemsave
    boot_timeout = 90

    def __init__(self, opts):
        self.opts = opts

    def session(self, assets, work):
        """Builds what every run shares. Raises Unavailable when the machine cannot run here."""

    def prepare(self, run_dir, program_bin, name, agent, data_files=(), net=None):
        """Puts the program (and the agent) on scratch disks; returns the QEMU command (without
        the display, monitor and serial options)."""
        raise NotImplementedError

    def result(self, run_dir, name):
        """A result file's bytes after QEMU stopped, or None."""
        raise NotImplementedError


class Q800(Machine):
    id = "q800"
    cpu = "68k"
    ram_mb = 128
    boot_timeout = 90

    def session(self, assets, work):
        if assets is None:
            raise Unavailable("the hosted q800 assets were not fetched")
        self.rom = assets.rom
        self.base = Path(work) / "q800-base.img"
        if not self.base.exists():
            flat = getattr(self.opts, "q800_volume", None) or assets.disks.get("q800-run")
            if not flat:
                raise Unavailable("no q800 disk (the lock file names none)")
            disk.wrap_flat_volume(self.base, flat, assets.header)

    def prepare(self, run_dir, program_bin, name, agent, data_files=(), net=None):
        image = run_dir / "boot.img"
        disk.clone_file(self.base, image)
        hfs = disk.Hfs(image, run_dir / "hfs", 1)
        steps = [("del", f"{STARTUP}:{n}") for n in hfs.names(STARTUP)]
        steps += [("mkdir", STARTUP), ("put", program_bin, f"{STARTUP}:{name}")]
        if agent:
            steps.append(("put", agent, AGENT_PATH))
        for local, mac in data_files:
            steps.append(("raw", local, mac))
        hfs.batch(steps)
        self.image = image
        if net:
            nic = ["-netdev", net, "-net", "nic,model=dp83932,netdev=n0"]
        else:
            nic = ["-nic", "none"]
        return [qemu_binary(self.opts, "qemu-system-m68k"), "-M", "q800,audiodev=snd0", "-audiodev", "none,id=snd0",
                "-m", str(self.ram_mb), "-bios", str(self.rom), "-g", "1152x870x8",
                "-drive", f"file={image},format=raw,if=none,id=hd0", "-device", "scsi-hd,scsi-id=0,drive=hd0", *nic]

    def result(self, run_dir, name):
        hfs = disk.Hfs(run_dir / "boot.img", run_dir / "hfs", 1)
        name = name.split(":", 1)[1] if name.startswith("std-test:") else name
        for path in (f"{STARTUP}:{name}", f":{name}"):
            data = hfs.get(path)
            if data is not None:
                return data
        return None


class Os9(Machine):
    """Mac OS 9.2.1 (mac99). Locally the boot disk is a copy of the library's install CD; the
    program writes to a second disk, a blank HFS volume std-test (with the ATA drivers of the
    library's Mac OS 9 disk). In CI, once a Mac OS 9 image is hosted, an installed disk (--os9
    image:PATH, or hosted) boots instead."""
    ram_mb = 256
    lowmem_logical = True
    boot_timeout = 120

    CD = "disks/system-software/mac-os-9.2.1_cd/macos_921_ppc.iso"
    DONOR = "disks/hard-disk-images/mac-os-9-dev-vm_qemu/disk.qcow2"

    def session(self, assets, work):
        o = self.opts
        mode = getattr(o, "os9", None) or "cd"
        library = Path(o.library) if getattr(o, "library", None) else None
        work = Path(work)
        if mode == "hosted":
            image = assets.disks.get("os9") if assets else None
            if not image:
                raise Unavailable("no Mac OS 9 image is hosted yet (SKIP; see runner/README.md, \"Mac OS 9 in CI\")")
            self.boot, self.boot_is_cd = Path(image), False
        elif mode.startswith("image:"):
            self.boot, self.boot_is_cd = Path(mode[6:]), False
        else:
            if not library or not (library / self.CD).is_file():
                raise Unavailable(f"no Mac OS 9.2.1 CD ({self.CD} under --library)")
            self.boot, self.boot_is_cd = library / self.CD, True
        if not self.boot.is_file():
            raise Unavailable(f"{self.boot} does not exist")
        self.volume = work / "os9-std-test.img"
        if not self.volume.exists():
            donor = None
            if self.boot_is_cd or mode == "hosted" or mode.startswith("image:"):
                source = library / self.DONOR if library else None
                if source and source.is_file():
                    donor = work / "os9-ata-drivers.raw"
                    subprocess.run(["qemu-img", "dd", "-O", "raw", "bs=512", "count=1024", f"if={source}",
                                    f"of={donor}"], check=True, capture_output=True)
                elif not self.boot_is_cd:
                    donor = self.boot            # an installed disk carries the ATA drivers itself
            disk.blank_volume(self.volume, 32, "std-test", donor)
        if not shutil.which(qemu_binary(o, "qemu-system-ppc")):
            raise Unavailable("qemu-system-ppc is not installed")

    def prepare(self, run_dir, program_bin, name, agent, data_files=(), net=None):
        image = run_dir / "boot.img"
        disk.clone_file(self.boot, image)
        volume = run_dir / "std-test.img"
        disk.clone_file(self.volume, volume)
        hfs = disk.Hfs(image, run_dir / "hfs", 1 if not self.boot_is_cd else 0)
        steps = [("mkdir", STARTUP)]
        if not self.boot_is_cd:
            steps = [("del", f"{STARTUP}:{n}") for n in hfs.names(STARTUP)] + steps
        steps.append(("put", program_bin, f"{STARTUP}:{name}"))
        if agent:
            steps.append(("put", agent, AGENT_PATH))
        hfs.batch(steps)
        if data_files:
            disk.Hfs(volume, run_dir / "hfs", 1).batch([("raw", local, mac) for local, mac in data_files])
        boot = (["-drive", f"file={image},format=raw,media=cdrom", "-boot", "d"] if self.boot_is_cd
                else ["-drive", f"file={image},format=raw,media=disk", "-boot", "c"])
        netdev = net or "user,id=n0,restrict=on"
        return [qemu_binary(self.opts, "qemu-system-ppc"), "-M", "mac99,via=pmu", "-m", str(self.ram_mb), *boot,
                "-drive", f"file={volume},format=raw,media=disk",
                "-netdev", netdev, "-device", "sungem,netdev=n0", "-prom-env", "auto-boot?=true"]

    def result(self, run_dir, name):
        volume = disk.Hfs(run_dir / "std-test.img", run_dir / "hfs", 1)
        base = name.split(":", 1)[1] if name.startswith("std-test:") else name
        data = volume.get(f":{base}")
        if data is None and not self.boot_is_cd:
            boot = disk.Hfs(run_dir / "boot.img", run_dir / "hfs", 1)
            for path in (f"{STARTUP}:{base}", f":{base}"):
                data = boot.get(path)
                if data is not None:
                    break
        return data


class Os9Ppc(Os9):
    id = "os9-ppc"
    cpu = "ppc"


class Os968k(Os9):
    id = "os9-68k"
    cpu = "68k"


MACHINES = {m.id: m for m in (Q800, Os9Ppc, Os968k)}
