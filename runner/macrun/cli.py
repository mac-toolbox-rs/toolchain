"""mac-run's commands. `mac-run --help` lists them; README.md beside the package explains them."""
import argparse
import subprocess
import os
import shutil
import sys
import tempfile
import time
from pathlib import Path

from . import assets as assetsmod
from . import disk
from . import machines as machinesmod
from . import program as programmod
from .run import Spec, execute

COMMANDS = ("run", "suite", "build", "assets", "machines")


def default_emulator_dir():
    projects = os.environ.get("CLASSIC_MAC_PROJECTS")
    if projects and (Path(projects) / "mac-toolbox-rs-emulator/assets").is_dir():
        return Path(projects) / "mac-toolbox-rs-emulator"
    return None


def default_library():
    if os.environ.get("CLASSIC_MAC_LIBRARY"):
        return Path(os.environ["CLASSIC_MAC_LIBRARY"])
    projects = os.environ.get("CLASSIC_MAC_PROJECTS")
    if projects and (Path(projects).parent / "disks").is_dir():
        return Path(projects).parent
    return None


def default_agent():
    if os.environ.get("MAC_AGENT"):
        return Path(os.environ["MAC_AGENT"])
    rustc = shutil.which("rustc")
    if rustc:
        import subprocess
        done = subprocess.run([rustc, "--print", "sysroot"], capture_output=True, text=True)
        path = Path(done.stdout.strip()) / "share/classic-mac/agent.bin"
        if done.returncode == 0 and path.is_file():
            return path
    return None


def common(parser):
    g = parser.add_argument_group("machines and assets")
    g.add_argument("--emulator-dir", type=Path, default=default_emulator_dir(),
                   help="a local checkout of the emulator site (offline; default "
                        "$CLASSIC_MAC_PROJECTS/mac-toolbox-rs-emulator when it exists)")
    g.add_argument("--site", default=assetsmod.SITE, help="the emulator site, when there is no --emulator-dir")
    g.add_argument("--header", type=Path, help="the Apple SCSI 4.3 device image header (default: found)")
    g.add_argument("--cache", type=Path, default=assetsmod.default_cache(), help="downloads and assembled disks")
    g.add_argument("--library", type=Path, default=default_library(),
                   help="the classic-mac library (roms/, disks/): the Mac OS 9.2.1 CD for os9 locally")
    g.add_argument("--os9", default=os.environ.get("MAC_RUN_OS9", "cd"),
                   help="os9 boot disk: cd (the library's 9.2.1 CD), hosted, or image:PATH")
    g.add_argument("--q800-volume", type=Path, help="boot this flat HFS volume on q800 instead of the hosted one")
    g.add_argument("--agent", type=Path, default=default_agent(),
                   help="the host agent (default: $MAC_AGENT, else the toolchain's share/classic-mac/agent.bin)")
    g.add_argument("--qemu-system-m68k", help="the QEMU for q800")
    g.add_argument("--qemu-system-ppc", help="the QEMU for os9")
    g.add_argument("--work", type=Path, help="scratch folder (short: unix socket paths stay under 104 bytes)")
    g.add_argument("--nice", type=int, default=int(os.environ.get("MAC_RUN_NICE", "0")) or None,
                   help="run QEMU under nice -n N")
    g.add_argument("--time-scale", type=float, default=float(os.environ.get("MAC_RUN_TIME_SCALE", "1")),
                   help="multiply every timeout (slow hosts: 2)")
    g.add_argument("--keep-disk", action="store_true", help="keep each run's disks")
    g.add_argument("--screenshots", action="store_true", help="keep a screenshot of passing runs too")
    g.add_argument("-v", "--verbose", action="store_true")


def say(text):
    print(f"mac-run: {text}", file=sys.stderr, flush=True)


def work_dir(opts):
    base = opts.work or Path(tempfile.gettempdir()) / "mr"
    base.mkdir(parents=True, exist_ok=True)
    return Path(tempfile.mkdtemp(prefix="s", dir=base))


def get_assets(opts, need=True):
    if opts.emulator_dir:
        source = assetsmod.Source(root=opts.emulator_dir)
    else:
        source = assetsmod.Source.for_lock(opts.site, opts.cache)
    try:
        found, _ = assetsmod.fetch(source, opts.cache, header=opts.header, log=say)
        return found
    except assetsmod.AssetError as error:
        if need:
            raise
        say(f"hosted assets unavailable: {error}")
        return None


def sessions(opts, wanted, work):
    """{machine id: Machine with its session, or the reason it cannot run}."""
    found = {}
    assets = None
    if any(m == "q800" for m in wanted) or opts.os9 == "hosted":
        assets = get_assets(opts)
    for mid in wanted:
        machine = machinesmod.MACHINES[mid](opts)
        try:
            machine.session(assets, work)
            found[mid] = machine
        except machinesmod.Unavailable as why:
            found[mid] = str(why)
        except (disk.DiskError, OSError, subprocess.CalledProcessError) as error:
            found[mid] = f"cannot prepare {mid}: {error}"
    return found


def cmd_run(argv):
    p = argparse.ArgumentParser(prog="mac-run run", description="Run one program and judge it.")
    p.add_argument("program", type=Path)
    p.add_argument("--machine", choices=sorted(machinesmod.MACHINES))
    p.add_argument("--judge", choices=("agent", "quit", "marker"), default="agent")
    p.add_argument("--expect", action="append", default=[], help="a regex stdout must match (agent)")
    p.add_argument("--expect-stderr", action="append", default=[])
    p.add_argument("--reject", action="append")
    p.add_argument("--expect-status", default="0", help="N, nonzero or any (default 0)")
    p.add_argument("--stdin", default="", help="TEXT, or @FILE")
    p.add_argument("--input", action="append", default=[], help="at=S,keys=meta_l+q|text=..|click=1[,every=S]")
    p.add_argument("--marker")
    p.add_argument("--result-file")
    p.add_argument("--result-expect", action="append", default=[])
    p.add_argument("--no-agent", action="store_true")
    p.add_argument("--net", action="store_true", help="the host services (TCP through guestfwd)")
    p.add_argument("--udp", action="append", default=[], help="a UDP echo port to bind on the host")
    p.add_argument("--net-expect", action="append", default=[])
    p.add_argument("--timeout", type=float, default=60)
    p.add_argument("--start-timeout", type=float, default=60)
    p.add_argument("--boot-timeout", type=float)
    p.add_argument("--out", type=Path, help="where the run's logs go (default: a scratch folder)")
    common(p)
    a = p.parse_args(argv)
    prog = programmod.load(a.program)
    machine_id = a.machine or ("os9-ppc" if prog.cpu == "ppc" else "q800")
    stdin = Path(a.stdin[1:]).read_bytes() if a.stdin.startswith("@") else a.stdin.encode().decode("unicode_escape").encode("latin-1")
    status = None if a.expect_status == "any" else (a.expect_status if a.expect_status == "nonzero" else int(a.expect_status))
    spec = Spec(name=prog.name, program=prog.path, machine=machine_id, judge=a.judge, expect=a.expect,
                expect_stderr=a.expect_stderr, reject=a.reject, expect_status=status, stdin=stdin,
                input=[parse_input(s) for s in a.input], marker=a.marker, result_file=a.result_file,
                result_expect=a.result_expect, agent=False if a.no_agent else None, net=a.net or bool(a.udp),
                udp=[int(x) for x in a.udp], net_expect=a.net_expect, timeout=a.timeout,
                start_timeout=a.start_timeout, boot_timeout=a.boot_timeout)
    work = work_dir(a)
    machine = sessions(a, [machine_id], work)[machine_id]
    if isinstance(machine, str):
        print(f"SKIP {spec.name} on {machine_id}: {machine}")
        return 0
    out = a.out or work / "run"
    res = execute(spec, machine, a, out)
    print(f"{res.verdict} {res.name} on {res.machine}: {res.detail} (wall {res.wall} s; logs {out})")
    if res.stdout:
        print("--- stdout\n" + res.stdout.rstrip())
    if res.stderr:
        print("--- stderr\n" + res.stderr.rstrip())
    if not a.keep_disk:
        for f in work.glob("*.img"):
            f.unlink()
    return {"PASS": 0, "FAIL": 1, "TIMEOUT": 1, "NOSTART": 1}.get(res.verdict, 2)


def parse_input(text):
    step = {}
    for part in text.split(","):
        key, _, value = part.partition("=")
        step[key] = value if key in ("keys", "text", "after") else float(value)
    if "text" in step:
        step["text"] = step["text"].encode().decode("unicode_escape")
    return step


def cmd_assets(argv):
    p = argparse.ArgumentParser(prog="mac-run assets", description="Fetch and check the hosted ROM and disks.")
    p.add_argument("action", choices=("fetch", "lock"))
    common(p)
    a = p.parse_args(argv)
    source = (assetsmod.Source(root=a.emulator_dir) if a.emulator_dir
              else assetsmod.Source.for_lock(a.site, a.cache))
    found, facts = assetsmod.fetch(source, a.cache, header=a.header, check=a.action == "fetch", log=say)
    if a.action == "lock":
        assetsmod.write_lock(facts)
        say(f"wrote {assetsmod.LOCK}: review the change before committing it")
    else:
        say(f"ROM {found.rom}; header {found.header}; " + ", ".join(f"{k} {v}" for k, v in found.disks.items()))
    return 0


def cmd_machines(argv):
    p = argparse.ArgumentParser(prog="mac-run machines")
    common(p)
    a = p.parse_args(argv)
    work = work_dir(a)
    try:
        for mid, m in sessions(a, list(machinesmod.MACHINES), work).items():
            print(f"{mid:8} {'ready' if not isinstance(m, str) else 'unavailable: ' + m}")
    finally:
        shutil.rmtree(work, ignore_errors=True)
    return 0


def cmd_cargo_runner(argv):
    """The `cargo run` form: mac-run PROGRAM [ARGS...]: terminal stdio, the program's exit status."""
    from .runner import cargo_run
    return cargo_run(argv)


def main(argv=None):
    argv = list(sys.argv[1:] if argv is None else argv)
    if not argv or argv[0] in ("-h", "--help"):
        print("usage: mac-run {run|suite|build|assets|machines} ...  |  mac-run PROGRAM [ARGS...] (cargo runner)")
        return 0
    command, rest = argv[0], argv[1:]
    from .qemu import stop_on_signals
    stop_on_signals()
    try:
        if command == "run":
            return cmd_run(rest)
        if command == "suite":
            from .suite import cmd_suite
            return cmd_suite(rest, common, sessions, work_dir)
        if command == "build":
            from .build import cmd_build
            return cmd_build(rest)
        if command == "assets":
            return cmd_assets(rest)
        if command == "machines":
            return cmd_machines(rest)
        return cmd_cargo_runner(argv)
    except (assetsmod.AssetError, programmod.ProgramError) as error:
        say(f"error: {error}")
        return 2
    except KeyboardInterrupt:
        say("interrupted")
        return 130
