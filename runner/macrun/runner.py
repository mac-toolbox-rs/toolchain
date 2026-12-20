"""The `cargo run` form: `mac-run PROGRAM [ARGS...]`. The program's standard output and error
appear here as it writes them, what it reads comes from this terminal, and its exit status is
this command's. A port of the prototype toolchain-macos9/test-programs/rust-std/tools/mac-run.py
(without its debugger options). As cargo's runner (.cargo/config.toml):

    [target.m68k-apple-macos]
    runner = "/path/to/runner/mac-run"

The machine: q800 for 68k code, os9-ppc for PowerPC code (MAC_RUN_MACHINE overrides it). The
options of `mac-run run` (assets, library, agent) come from the environment here: CLASSIC_MAC_PROJECTS,
CLASSIC_MAC_LIBRARY, MAC_AGENT, MAC_RUN_OS9.
"""
import argparse
import os
import shutil
import sys
import time

from . import agent as agentmod
from . import program as programmod
from .qemu import Qemu, QemuError


def cargo_run(argv):
    from .cli import common, sessions, work_dir
    p = argparse.ArgumentParser(prog="mac-run", usage="mac-run PROGRAM [ARGS...]")
    p.add_argument("program")
    p.add_argument("args", nargs=argparse.REMAINDER)
    common(p)
    a = p.parse_args(argv)
    prog = programmod.load(a.program)
    machine_id = os.environ.get("MAC_RUN_MACHINE") or ("os9-ppc" if prog.cpu == "ppc" else "q800")
    if not a.agent or not a.agent.is_file():
        print("mac-run: no host agent (set MAC_AGENT or install the toolchain)", file=sys.stderr)
        return 2
    work = work_dir(a)
    try:
        machine = sessions(a, [machine_id], work)[machine_id]
        if isinstance(machine, str):
            print(f"mac-run: {machine_id} is not available: {machine}", file=sys.stderr)
            return 2
        run_dir = work / "run"
        run_dir.mkdir()
        binfile = run_dir / "program.bin"
        binfile.write_bytes(prog.macbinary)
        command = machine.prepare(run_dir, binfile, prog.name[:31], a.agent)
        modem = run_dir / "modem.sock"
        command += ["-serial", f"unix:{modem},server=on,wait=off"]
        qemu = Qemu(command, run_dir, nice=a.nice)
        qemu.start()
        try:
            sock = agentmod.connect_unix(modem, qemu.process)
            if sock is None:
                raise QemuError("no serial socket")
            link = agentmod.Link(sock)
            deadline = time.monotonic() + float(os.environ.get("MAC_RUN_START_TIMEOUT", "120")) * a.time_scale
            started = False
            while True:
                try:
                    kind, payload = link.events.get(timeout=max(0.1, deadline - time.monotonic()) if not started else None)
                except Exception:
                    print(f"mac-run: {prog.name} did not start", file=sys.stderr)
                    return 2
                if kind == "EOF":
                    print("mac-run: the emulator ended", file=sys.stderr)
                    return 2
                if kind == "L":
                    started = True
                    link.send("l")
                elif kind in "OE":
                    stream = sys.stdout if kind == "O" else sys.stderr
                    stream.buffer.write(payload)
                    stream.buffer.flush()
                elif kind == "I":
                    try:
                        data = os.read(0, int.from_bytes(payload[:2], "big") or 1)
                    except OSError:
                        data = b""
                    link.send("i", data)
                elif kind == "X":
                    return int.from_bytes(payload[:4], "big", signed=True) & 0xFF
        finally:
            qemu.stop()
    except QemuError as error:
        print(f"mac-run: {error}", file=sys.stderr)
        return 2
    finally:
        shutil.rmtree(work, ignore_errors=True)
