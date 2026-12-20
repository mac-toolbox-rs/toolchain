"""One run: boot a machine with the program in Startup Items, drive it, and judge it.

Judges:
  agent   the host agent reports the program's start ('L'), output and exit status ('X'):
          PASS when the status is the expected one and the output regexes hold.
  quit    no agent (programs without std): low memory shows the program's name in CurApName
          (0x910), then the Finder's again with DSErrCode (0xAF0) 0. Optional result file.
  marker  a text the program builds at run time turns up in guest RAM (run-std-test.py's
          contract); optional result file. For rows where the agent must not be used (serial
          programs, the console window).

Verdicts: PASS, FAIL, TIMEOUT (started, no end in time), NOSTART (booted, the program never
started), INFRA (QEMU, disks, no boot), SKIP (the machine cannot run here).
"""
import dataclasses
import json
import mmap
import re
import shutil
import sys
import threading
import time
from pathlib import Path

from . import agent as agentmod
from . import disk, nethost, program as programmod
from .qemu import Qemu, QemuError

LOWMEM_BASE, LOWMEM_SIZE = 0x900, 0x200
CURAPNAME, DSERRCODE = 0x910 - LOWMEM_BASE, 0xAF0 - LOWMEM_BASE


@dataclasses.dataclass
class Spec:
    name: str                        # the row name, for logs
    program: Path
    machine: str
    judge: str = "agent"
    expect: list = dataclasses.field(default_factory=list)
    expect_stderr: list = dataclasses.field(default_factory=list)
    reject: list = None
    expect_status: object = 0        # int, or "nonzero", or None (any)
    stdin: bytes = b""
    input: list = dataclasses.field(default_factory=list)
    result_file: str = None
    result_expect: list = dataclasses.field(default_factory=list)
    marker: str = None
    agent: bool = None               # default: True for the agent judge
    net: bool = False
    net_expect: list = dataclasses.field(default_factory=list)
    udp: list = dataclasses.field(default_factory=list)
    data_files: list = dataclasses.field(default_factory=list)   # [(local path, Mac path)]
    boot_timeout: float = None
    start_timeout: float = 60
    timeout: float = 60
    settle: float = 2


@dataclasses.dataclass
class Result:
    name: str
    machine: str
    verdict: str
    detail: str = ""
    status: object = None
    stdout: str = ""
    stderr: str = ""
    result_text: str = None
    wall: float = 0.0
    boot: float = None               # seconds from QEMU's start to the program's start
    run: float = None                # seconds from the program's start to its end
    attempts: int = 1
    flaky: bool = False
    allowed: bool = False
    out: str = ""

    def to_json(self):
        return dataclasses.asdict(self)


def norm(data):
    return data.decode("utf-8", "replace").replace("\r\n", "\n").replace("\r", "\n")


def find_in_file(path, pattern):
    with open(path, "rb") as handle:
        if handle.seek(0, 2) == 0:
            return []
        with mmap.mmap(handle.fileno(), 0, access=mmap.ACCESS_READ) as view:
            hits, at = [], view.find(pattern)
            while at >= 0 and len(hits) < 10:
                hits.append(at)
                at = view.find(pattern, at + 1)
            return hits


class Log:
    def __init__(self, path, echo=False, prefix=""):
        self.path, self.echo, self.prefix = path, echo, prefix
        self.t0 = time.monotonic()
        self.lines = []

    def __call__(self, text):
        line = f"[{time.monotonic() - self.t0:6.1f}s] {text}"
        self.lines.append(line)
        try:
            with open(self.path, "a") as handle:
                handle.write(line + "\n")
        except OSError:
            pass                     # a late line from an input thread after the run's folder went
        if self.echo:
            print(f"{self.prefix}{line}", file=sys.stderr, flush=True)


class Inputs:
    """The input steps, each on its own thread from the program's start: {at, keys|text|click, every},
    and `after` = a regex the program's standard output must match first (then `at` counts from it)."""

    def __init__(self, qemu, steps, log, output=lambda: ""):
        self.qemu, self.steps, self.log, self.output = qemu, steps, log, output
        self.stop = threading.Event()

    def begin(self):
        for step in self.steps:
            threading.Thread(target=self.one, args=(step,), daemon=True).start()

    def one(self, step):
        if step.get("after"):
            pattern = re.compile(step["after"], re.M)
            while not pattern.search(self.output()):
                if self.stop.wait(0.25):
                    return
            self.log(f"input: output matched {step['after']!r}")
        if self.stop.wait(float(step.get("at", 0))):
            return
        while not self.stop.is_set():
            try:
                if "keys" in step:
                    for combo in str(step["keys"]).split(","):
                        self.qemu.send_keys(combo.strip())
                        time.sleep(0.3)
                    self.log(f"input: keys {step['keys']}")
                if "text" in step:
                    self.qemu.type_text(step["text"])
                    self.log(f"input: text {step['text']!r}")
                if step.get("click"):
                    self.qemu.click()
                    self.log("input: click")
            except QemuError as error:
                self.log(f"input failed: {error}")
                return
            every = step.get("every")
            if not every or self.stop.wait(float(every)):
                return


def check_marker_contract(program, marker):
    for label, blob in (("data fork", program.data), ("resource fork", program.rsrc)):
        if marker in blob:
            raise ValueError(f"the marker occurs in the program's {label}: the search would pass without "
                             "the program running (the program must build it at run time)")
    if marker in program.name.encode("mac_roman", "replace"):
        raise ValueError("the marker is part of the program's name")


def execute(spec, machine, opts, run_dir):
    """Runs one row once. `machine` has had its session(). Returns a Result."""
    run_dir = Path(run_dir)
    shutil.rmtree(run_dir, ignore_errors=True)
    run_dir.mkdir(parents=True)
    log = Log(run_dir / "log.txt", getattr(opts, "verbose", False), f"{spec.name}: ")
    started_wall = time.monotonic()
    res = Result(spec.name, spec.machine, "INFRA", out=str(run_dir))
    scale = float(getattr(opts, "time_scale", 1) or 1)
    boot_timeout = (spec.boot_timeout or machine.boot_timeout) * scale
    start_timeout, timeout = spec.start_timeout * scale, spec.timeout * scale
    use_agent = spec.agent if spec.agent is not None else spec.judge == "agent"
    qemu = link = inputs = None
    udp = []
    try:
        program = programmod.load(spec.program)
        if program.cpu != machine.cpu:
            raise ValueError(f"{program.path.name} is {program.cpu} code; {machine.id} runs {machine.cpu}")
        marker = spec.marker.encode("mac_roman") if spec.marker else None
        if marker:
            check_marker_contract(program, marker)
        mac_name = program.name[:31]
        binfile = run_dir / "program.bin"
        binfile.write_bytes(program.macbinary)
        agent_bin = None
        if use_agent:
            agent_bin = Path(opts.agent) if getattr(opts, "agent", None) else None
            if not agent_bin or not agent_bin.is_file():
                raise ValueError(f"the host agent {agent_bin} does not exist (--agent)")
        netdev = None
        record = run_dir / "net.jsonl"
        if spec.net and spec.udp:
            netdev = "user,id=n0"
            try:
                udp = nethost.host_servers(spec.udp, record)
            except OSError as error:
                raise QemuError(f"a host port of {spec.udp} is taken ({error}): another run uses it")
        elif spec.net:
            netdev = nethost.netdev_option(sys.executable, record)
        log(f"{program.name!r} ({program.cpu}, data {len(program.data)} B, rsrc {len(program.rsrc)} B) on "
            f"{machine.id}, judge {spec.judge}{', agent' if use_agent else ''}")
        command = machine.prepare(run_dir, binfile, mac_name, agent_bin, spec.data_files, netdev)
        modem = run_dir / "modem.sock"
        command += ["-serial", f"unix:{modem},server=on,wait=off"] if use_agent else ["-serial", "null"]
        qemu = Qemu(command, run_dir, nice=getattr(opts, "nice", None))
        qemu.start()
        log(f"QEMU pid {qemu.process.pid}")
        if use_agent:
            sock = agentmod.connect_unix(modem, qemu.process)
            if sock is None:
                raise QemuError("no serial socket: " + qemu.stderr_path.read_text(errors="replace")[-400:])
            link = agentmod.Link(sock)
        inputs = Inputs(qemu, spec.input, log)
        verdict, detail = judge_loop(spec, machine, qemu, link, inputs, log, res, marker, mac_name,
                                     boot_timeout, start_timeout, timeout, run_dir)
        if verdict in ("PASS",) and spec.judge == "marker" and spec.settle:
            time.sleep(spec.settle)
        keep_shot = verdict != "PASS" or getattr(opts, "screenshots", False)
        if keep_shot and qemu.alive():
            try:
                qemu.screenshot(run_dir / "screen.png")
            except (QemuError, OSError) as error:
                log(f"no screenshot: {error}")
        inputs.stop.set()
        qemu.stop()
        if link:
            (run_dir / "serial.bin").write_bytes(bytes(link.raw))
        if verdict == "NOSTART" and spec.judge == "quit" and spec.result_file:
            # A program that ends within one poll of low memory is never seen by name; its result
            # file says that it ran (and the Finder is back, or the run would not have got here).
            if machine.result(run_dir, spec.result_file) is not None:
                verdict, detail = "PASS", "not seen by name (too quick), but its result file was written"
                log(detail)
        if spec.result_file and verdict in ("PASS", "FAIL"):
            data = machine.result(run_dir, spec.result_file)
            if data is None:
                if verdict == "PASS":
                    verdict, detail = "FAIL", f"no result file {spec.result_file!r}"
            else:
                res.result_text = norm(data)
                (run_dir / "result.txt").write_text(res.result_text)
                log(f"result file {spec.result_file!r}: {len(data)} bytes")
                for pattern in spec.result_expect:
                    if verdict == "PASS" and not re.search(pattern, res.result_text, re.M):
                        verdict, detail = "FAIL", f"the result file does not match {pattern!r}"
        if spec.net_expect and verdict == "PASS":
            problems = nethost.check_expect(nethost.read_records(record), spec.net_expect)
            if problems:
                verdict, detail = "FAIL", "; ".join(problems)
        res.verdict, res.detail = verdict, detail
    except (ValueError, programmod.ProgramError) as error:
        res.verdict, res.detail = "INFRA", f"bad row: {error}"
    except (QemuError, disk.DiskError, OSError) as error:
        res.verdict, res.detail = "INFRA", str(error)
    finally:
        if inputs:
            inputs.stop.set()
        if qemu:
            qemu.stop()
        if link:
            link.close()
        for server in udp:
            server.stop()
        for leftover in ("boot.img", "std-test.img", "program.bin"):
            if not getattr(opts, "keep_disk", False):
                (run_dir / leftover).unlink(missing_ok=True)
        shutil.rmtree(run_dir / "hfs", ignore_errors=True)
    res.wall = round(time.monotonic() - started_wall, 1)
    (run_dir / "stdout.txt").write_text(res.stdout)
    (run_dir / "stderr.txt").write_text(res.stderr)
    log(f"{res.verdict} {res.detail}")
    (run_dir / "result.json").write_text(json.dumps(res.to_json(), indent=1))
    return res


def judge_loop(spec, machine, qemu, link, inputs, log, res, marker, mac_name,
               boot_timeout, start_timeout, timeout, run_dir):
    t0 = qemu.started
    out, err = bytearray(), bytearray()
    inputs.output = lambda: norm(bytes(out))
    stdin = bytearray(spec.stdin)
    ready = started = None           # monotonic times: the agent/Finder is up; the program started
    seen_name = finder_seen = False
    last_name = 0.0                  # when the program's name was last current
    last_lowmem = None
    next_lowmem = next_ram = 0.0
    poll_ram = 2.0 if machine.ram_mb <= 128 else 4.0
    need_lowmem = spec.judge in ("quit", "marker") or not link

    def start_program(now):
        nonlocal started
        started = now
        res.boot = round(now - t0, 1)
        log(f"program started ({res.boot} s after QEMU)")
        inputs.begin()

    def finish(verdict, detail):
        res.stdout, res.stderr = norm(bytes(out)), norm(bytes(err))
        if started:
            res.run = round(time.monotonic() - started, 1)
        return verdict, detail

    while True:
        now = time.monotonic()
        if not qemu.alive():
            return finish("INFRA", "QEMU exited: " + qemu.stderr_path.read_text(errors="replace")[-300:])
        # Deadlines.
        if started is None:
            if ready is None and now - t0 > boot_timeout:
                what = "the host agent never said hello" if link else "the Finder never came up"
                return finish("INFRA", f"no boot in {boot_timeout:.0f} s ({what})")
            if ready is not None and now - ready > start_timeout:
                return finish("NOSTART", f"the program did not start within {start_timeout:.0f} s of "
                              + ("the agent's hello" if link else "the Finder"))
        elif now - started > timeout:
            return finish("TIMEOUT", f"started, but no end within {timeout:.0f} s")
        # The agent's frames.
        if link:
            try:
                kind, payload = link.events.get(timeout=0.2)
            except Exception:
                kind = None
            if kind == "EOF":
                return finish("INFRA", "the serial line closed (QEMU ended)")
            if kind == "H":
                ready = ready or time.monotonic()
                log(f"agent hello ({ready - t0:.1f} s), code {agentmod.describe_start(b'x' + payload[1:2])[0]}")
            elif kind == "L":
                cpu, a, b, name = agentmod.describe_start(payload)
                link.send("l")
                ready = ready or time.monotonic()
                if started is None:
                    start_program(time.monotonic())
                log(f"'L': {name!r} cpu {cpu} {a:#x} {b:#x}")
            elif kind == "O":
                out.extend(payload)
            elif kind == "E":
                err.extend(payload)
            elif kind == "I":
                want = int.from_bytes(payload[:2], "big") or 1
                chunk, stdin[:] = bytes(stdin[:want]), stdin[want:]
                link.send("i", chunk)
            elif kind == "X":
                status = int.from_bytes(payload[:4], "big", signed=True)
                res.status = status
                log(f"exit status {status}")
                if started is None:
                    start_program(time.monotonic())
                return finish(*agent_verdict(spec, status, norm(bytes(out)), norm(bytes(err))))
        else:
            time.sleep(0.1)
        now = time.monotonic()
        # Low memory: CurApName and DSErrCode.
        if need_lowmem and now >= next_lowmem:
            next_lowmem = now + (0.1 if spec.judge == "quit" else 0.5)   # a quick program lasts < 0.5 s
            try:
                low = qemu.read_memory(LOWMEM_BASE, LOWMEM_SIZE, machine.lowmem_logical)
            except QemuError as error:
                # memsave fails while the firmware runs without the MMU's mapping (os9 at boot).
                if not qemu.alive():
                    return finish("INFRA", str(error))
                low = bytes(LOWMEM_SIZE)
            n = low[CURAPNAME]
            app = low[CURAPNAME + 1:CURAPNAME + 1 + min(n, 31)].decode("mac_roman", "replace")
            errcode = int.from_bytes(low[DSERRCODE:DSERRCODE + 2], "big", signed=True)
            clean = app.isprintable() and all(32 <= ord(c) < 127 for c in app)
            if clean and (app, errcode) != last_lowmem:
                last_lowmem = (app, errcode)
                if finder_seen or app == "Finder":
                    log(f"CurApName {app!r} DSErrCode {errcode}")
            if app == "Finder" and not finder_seen:
                finder_seen = True
                if not link:
                    ready = ready or now
            if finder_seen and app == mac_name:
                last_name = now
                if not seen_name:
                    seen_name = True
                    if started is None and not link:
                        start_program(now)
            # The program has ended when the Finder is the current application and the program's
            # name has not been seen for 2 s: CurApName follows every process switch (the Finder
            # gets time whenever the program waits for an event), and on Mac OS 9 a read can land
            # in another context and give garbage.
            if seen_name and spec.judge == "quit" and app == "Finder" and now - last_name >= 2.0:
                if errcode != 0:
                    return finish("FAIL", f"back in the Finder with DSErrCode {errcode} (a system error)")
                return finish("PASS", "the program ended and the Finder came back")
            if seen_name and app == mac_name and errcode not in (0,) and started and spec.judge != "agent":
                # A system error while the program runs: the bomb box waits for a click.
                if now - started > 1:
                    return finish("FAIL", f"system error: DSErrCode {errcode}")
        # RAM marker.
        if spec.judge == "marker" and marker and now >= next_ram and (started or now - t0 > 8):
            next_ram = now + poll_ram
            dump = run_dir / "ram.bin"
            try:
                qemu.ram_dump(machine.ram_mb << 20, dump)
                hits = find_in_file(dump, marker)
            except QemuError as error:
                return finish("INFRA", str(error))
            finally:
                dump.unlink(missing_ok=True)
            if hits:
                if started is None:
                    start_program(now)
                return finish("PASS", f"marker in RAM at {', '.join(hex(h) for h in hits[:3])}")


def agent_verdict(spec, status, stdout, stderr):
    want = spec.expect_status
    if want == "nonzero":
        if status == 0:
            return "FAIL", "exit status 0, expected nonzero"
    elif want is not None and status != int(want):
        return "FAIL", f"exit status {status}, expected {want}"
    for pattern in spec.expect:
        if not re.search(pattern, stdout, re.M):
            return "FAIL", f"stdout does not match {pattern!r}"
    for pattern in spec.expect_stderr:
        if not re.search(pattern, stderr, re.M):
            return "FAIL", f"stderr does not match {pattern!r}"
    reject = spec.reject if spec.reject is not None else (["panicked at"] if want == 0 else [])
    for pattern in reject:
        if re.search(pattern, stdout + stderr, re.M):
            return "FAIL", f"output matches the rejected {pattern!r}"
    return "PASS", f"exit status {status}"
