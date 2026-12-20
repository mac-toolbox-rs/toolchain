"""`mac-run suite`: run a manifest's rows on the machines, N at a time, with retries and reports."""
import argparse
import concurrent.futures
import itertools
import os
import shutil
import sys
import threading
import time
from pathlib import Path

from . import manifest as manifestmod
from . import report
from .run import Result, Spec, execute

RETRIES = {"INFRA": 2, "NOSTART": 1}


def spec_for(row, program, root):
    f = dict(row.fields)
    stdin = f.pop("stdin", "")
    data_files = [((root / local).resolve(), mac) for local, mac in f.pop("data_files", [])]
    status = f.pop("expect_status", 0)
    if status == "any":
        status = None
    udp = f.pop("udp", [])
    return Spec(name=row.base, program=program, machine=row.machine, stdin=stdin.encode("latin-1"),
                data_files=data_files, expect_status=status,
                udp=udp, net=bool(f.get("net") or udp),
                **{k: v for k, v in f.items() if k in Spec.__dataclass_fields__ and k not in ("net",)})


def program_base(row):
    """The program file's base name: a row with build = { same = "NAME" } runs NAME's build."""
    return row.build.get("same") or row.base


def find_program(dirs, row):
    for folder in dirs:
        path = Path(folder) / f"{program_base(row)}-{row.cpu}.bin"
        if path.is_file():
            return path
    return None


def cmd_suite(argv, common, sessions, work_dir):
    p = argparse.ArgumentParser(prog="mac-run suite", description="Run a smoke manifest.")
    p.add_argument("manifest", type=Path)
    p.add_argument("--programs", type=Path, action="append", required=True,
                   help="a folder of built programs, <program>[-variant]-<cpu>.bin (repeatable; first match)")
    p.add_argument("--machines", default="q800,os9-ppc,os9-68k")
    p.add_argument("--filter", help="a regex on row ids (program[-variant]/machine)")
    p.add_argument("--tags", help="only rows with one of these tags (comma-separated)")
    p.add_argument("--exclude-tags", default="", help="leave out rows with these tags")
    p.add_argument("--shard", help="I/N: this job's share of the rows")
    p.add_argument("--jobs", type=int, default=2, help="emulators at a time (default 2)")
    p.add_argument("--host-ports", default="7007,9000",
                   help="UDP ports this run may bind on the host for net rows (comma-separated, or all). "
                        "TCP needs none (QEMU's guestfwd). 47652 belongs to whoever runs the std network tests")
    p.add_argument("--out", type=Path, required=True, help="the results folder")
    p.add_argument("--junit", type=Path)
    p.add_argument("--markdown", type=Path, help="append the summary here (e.g. $GITHUB_STEP_SUMMARY)")
    p.add_argument("--title", help="the summary's title")
    p.add_argument("--no-retry", action="store_true")
    p.add_argument("--allow-skip", action="store_true",
                   help="exit 0 even when rows were skipped because --host-ports leaves out a port they need")
    common(p)
    a = p.parse_args(argv)
    if not a.agent:                  # `mac-run build` puts the toolchain's agent beside the programs
        a.agent = next((d / "agent.bin" for d in a.programs if (d / "agent.bin").is_file()), None)
    manifest = manifestmod.load(a.manifest)
    shard = tuple(int(x) for x in a.shard.split("/")) if a.shard else None
    rows = manifestmod.select(manifestmod.expand(manifest), a.machines.split(","), a.filter,
                              [t for t in (a.tags or "").split(",") if t] or None,
                              [t for t in a.exclude_tags.split(",") if t], shard)
    out = a.out.resolve()
    (out / "runs").mkdir(parents=True, exist_ok=True)
    work = work_dir(a)
    allowed_ports = None if a.host_ports == "all" else {int(x) for x in a.host_ports.split(",") if x}
    print(f"mac-run suite: {len(rows)} rows of {a.manifest} on {a.machines}, {a.jobs} at a time; out {out}",
          file=sys.stderr, flush=True)
    started = time.monotonic()
    machines = sessions(a, sorted({r.machine for r in rows}), work)
    port_locks = {}
    port_skips = []
    counter = itertools.count(1)
    print_lock = threading.Lock()

    def one(row):
        machine = machines.get(row.machine)
        res = None
        if row.skip:
            res = Result(row.base, row.machine, "SKIP", row.skip)
        elif isinstance(machine, str):
            res = Result(row.base, row.machine, "SKIP", machine)
        else:
            ports = [int(x) for x in row.fields.get("udp", [])]
            if allowed_ports is not None and any(port not in allowed_ports for port in ports):
                res = Result(row.base, row.machine, "SKIP",
                             f"needs UDP port(s) {ports} on the host (--host-ports)")
            if res:
                with print_lock:
                    port_skips.append(row.id)
        program = None if res else find_program(a.programs, row)
        if res is None and program is None:
            res = Result(row.base, row.machine, "FAIL", f"no {program_base(row)}-{row.cpu}.bin in --programs (did it build?)")
        if res is None:
            spec = spec_for(row, program, manifest["root"])
            locks = [port_locks.setdefault(port, threading.Lock()) for port in sorted(spec.udp)]
            attempt = 0
            earlier = []
            while True:
                attempt += 1
                run_dir = work / f"r{next(counter)}"
                for lock in locks:
                    lock.acquire()
                try:
                    res = execute(spec, machine, a, run_dir)
                finally:
                    for lock in locks:
                        lock.release()
                keep = out / "runs" / f"{row.base}@{row.machine}" / (f"try{attempt}" if attempt > 1 else "")
                shutil.rmtree(keep, ignore_errors=True)
                shutil.copytree(run_dir, keep, ignore=shutil.ignore_patterns("*.img", "*.sock", "ram.bin"))
                shutil.rmtree(run_dir, ignore_errors=True)
                res.out = str(keep)
                res.attempts = attempt
                res.earlier = list(earlier)
                earlier.append(res.verdict)
                retries = 0 if a.no_retry else RETRIES.get(res.verdict, 1 if (row.flaky and res.verdict != "PASS") else 0)
                if attempt > retries:
                    break
                with print_lock:
                    print(f"  retry {row.id}: {res.verdict} {res.detail}", file=sys.stderr, flush=True)
            # A pass after a failure that was not the infrastructure's (a NOSTART, or a flaky
            # row's FAIL) is reported as flaky: a program that died at once and then ran is a lead.
            if res.verdict == "PASS" and any(v != "INFRA" for v in res.earlier):
                res.flaky = True
        res.allowed = row.allow_failure
        with print_lock:
            if res.allowed and res.verdict in report.FAILING:
                tag, note = "*", "  (allowed to fail)"
            elif res.allowed and res.verdict == "PASS":
                tag, note = "!", "  (passed, but the row has allow_failure: is it still needed?)"
            elif res.flaky:
                tag, note = "~", f"  (passed on a retry, after {', '.join(res.earlier)})"
            else:
                tag, note = "", ""
            print(f"{res.verdict + tag:8} {row.id:40} {res.wall:6.1f}s  {res.detail[:110]}{note}", flush=True)
        return res

    with concurrent.futures.ThreadPoolExecutor(max(1, a.jobs)) as pool:
        results = list(pool.map(one, rows))
    wall = time.monotonic() - started
    shutil.rmtree(work, ignore_errors=True)
    title = a.title or f"Smoke: {a.manifest.name} on {a.machines}" + (f" (shard {a.shard})" if a.shard else "")
    report.write_json(results, out / "results.json", {"manifest": str(a.manifest), "machines": a.machines,
                                                      "shard": a.shard, "wall": round(wall, 1)})
    report.write_junit(results, a.junit or out / "junit.xml", title)
    text = report.markdown(results, title, wall)
    (out / "summary.md").write_text(text)
    if a.markdown and a.markdown.resolve() != (out / "summary.md"):
        with open(a.markdown, "a") as handle:
            handle.write(text)
    c = report.counts(results)
    print(f"mac-run suite: {', '.join(f'{k} {v}' for k, v in sorted(c.items()))}; wall {wall:.0f} s; {out}",
          file=sys.stderr)
    bad = [r for r in results if r.verdict in report.FAILING and not r.allowed]
    if any(r.verdict != "INFRA" for r in bad):
        return 1
    if bad:
        return 2
    if port_skips and not a.allow_skip:
        print(f"mac-run suite: {len(port_skips)} rows did not run, because --host-ports leaves out a port they "
              f"need ({', '.join(port_skips)}): exit 3 (--allow-skip accepts that)", file=sys.stderr)
        return 3
    return 0
