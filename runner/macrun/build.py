"""`mac-run build`: build every program of a manifest, for each CPU its machines need, into OUT/<base>-<cpu>.bin.

Toolchains (--toolchain):
  +NAME      an installed rustup toolchain (`cargo +NAME`): std comes prebuilt with it
  DIR        a toolchain folder (the one-folder download, or `rustup toolchain link`'s target)
  live[:P]   the development trees under P (default $CLASSIC_MAC_PROJECTS): the stage 1 compiler of
             rust-lang-rust with -Zbuild-std, mac-toolbox-rs's linker wrappers, clang-retro's SDK
"""
import argparse
import concurrent.futures
import json
import os
import shutil
import subprocess
import sys
import time
import tomllib
from pathlib import Path

from . import manifest as manifestmod

STD_FLAGS = ["-Zbuild-std=std,panic_abort", "-Zbuild-std-features=compiler-builtins-mem"]


class Toolchain:
    def __init__(self, spec):
        self.spec = spec
        self.env = {}
        self.cargo = ["cargo"]
        self.live = False
        if spec.startswith("+"):
            self.cargo = ["cargo", spec]
        elif spec.startswith("live"):
            projects = Path(spec[5:] if spec.startswith("live:") else os.environ.get("CLASSIC_MAC_PROJECTS", ""))
            if not (projects / "rust-lang-rust").is_dir():
                raise SystemExit(f"--toolchain live: {projects} has no rust-lang-rust (give live:PROJECTS)")
            self.live, self.projects = True, projects
            tools = projects / "mac-toolbox-rs/tools"
            self.env = {
                "RUSTC": str(projects / "rust-lang-rust/build/host/stage1/bin/rustc"),
                "RUSTC_BOOTSTRAP": "1",
                "CARGO_TARGET_POWERPC_APPLE_MACOS9_LINKER": str(tools / "mac-link-ppc"),
                "CARGO_TARGET_M68K_APPLE_MACOS_LINKER": str(tools / "mac-link-68k"),
                "MAC_SDK": os.environ.get("MAC_SDK", str(projects / "clang-retro-mac-sdk")),
                "MAC_CLANG": os.environ.get("MAC_CLANG", str(projects / "clang-retro-llvm/build/bin/clang")),
            }
        else:
            folder = Path(spec).resolve()
            if not (folder / "bin/rustc").exists():
                raise SystemExit(f"--toolchain {spec}: no bin/rustc there")
            self.env = {"RUSTC": str(folder / "bin/rustc"),
                        "PATH": f"{folder / 'bin'}{os.pathsep}{os.environ.get('PATH', '')}"}
            if (folder / "bin/cargo").exists():
                self.cargo = [str(folder / "bin/cargo")]

    def sysroot(self):
        rustc = self.env.get("RUSTC") or "rustc"
        command = [rustc, "--print", "sysroot"] if not self.spec.startswith("+") else ["rustc", self.spec, "--print", "sysroot"]
        done = subprocess.run(command, capture_output=True, text=True)
        return Path(done.stdout.strip()) if done.returncode == 0 else None

    def agent(self):
        if self.live:
            path = self.projects / "rust-classic-mac-toolchain/agent/out/agent.bin"
        else:
            root = self.sysroot()
            path = root / "share/classic-mac/agent.bin" if root else None
        return path if path and path.is_file() else None


def package_name(crate_dir):
    data = tomllib.loads((crate_dir / "Cargo.toml").read_text())
    return data["package"]["name"]


def plan(manifest, machines=None, filt=None, exclude_tags=None):
    """[(base, cpu, build)] for the selected rows, one per program and CPU."""
    rows = manifestmod.select(manifestmod.expand(manifest), machines, filt, exclude_tags=exclude_tags)
    jobs = {}
    for r in rows:
        if r.skip or "same" in r.build:
            continue
        jobs.setdefault((r.base, r.cpu), r.build)
    return [(base, cpu, build) for (base, cpu), build in jobs.items()]


def relink_flags():
    """Flags of the final crate that make cargo compile and link it every time.

    Programs that share a target folder may differ only in link-time variables (MAC_STACK, ...),
    which cargo does not see. A cfg that nothing reads, with a new value for each build, makes the
    program out of date and leaves its dependencies alone, wherever cargo keeps its fingerprints
    (the target folder's layout changed in cargo 1.101)."""
    return ["--", "--cfg", f'mac_run_build="{time.time_ns()}"']


def command_for(job, manifest, tc, out, offline):
    base, cpu, b = job
    target = manifestmod.TARGET[cpu]
    root = manifest["root"]
    workspace = (root / manifest["workspace"].get("root", ".")).resolve()
    env = dict(tc.env)
    env.update({k: str(v) for k, v in (manifest["workspace"].get("env") or {}).items()})
    env.update({k: str(v) for k, v in (b.get("env") or {}).items()})
    uses_std = b.get("std", True if "crate" in b else "std" in (b.get("features") or []))
    unwind = b.get("panic") == "unwind"
    flags = ["--offline"] if offline else []
    if cpu == "68k" and b.get("lto_68k") not in (None, False, "", "off"):
        env["CARGO_PROFILE_RELEASE_LTO"] = b["lto_68k"]
    std_flags = []
    if tc.live and uses_std:
        std_flags = ["-Zbuild-std=std,panic_" + ("unwind" if unwind else "abort"),
                     "-Zbuild-std-features=compiler-builtins-mem" + (",panic-unwind" if unwind else "")]
    if unwind:
        env["RUSTFLAGS"] = (env.get("RUSTFLAGS", "") + " -C panic=unwind").strip()
        env["CARGO_PROFILE_RELEASE_PANIC"] = "unwind"
    if "cmd" in b:
        text = b["cmd"].format(target=target, toolchain=tc.spec, cpu=cpu, cargo=" ".join(tc.cargo),
                               offline=" ".join(flags), std_flags=" ".join(std_flags))
        cwd = workspace
        target_dir = out / "target" / cpu
        env["CARGO_TARGET_DIR"] = str(target_dir)
        produced = workspace / b["output"].format(target=target, cpu=cpu, target_dir=target_dir)
        return ["sh", "-c", text], cwd, env, produced, None
    if "crate" in b:
        crate = (root / b["crate"]).resolve()
        name = b.get("bin") or package_name(crate)
        # one target folder per CPU and panic strategy, shared by the crates (std is built once with
        # -Zbuild-std)
        target_dir = out / "target" / f"crates-{cpu}{'-unwind' if unwind else ''}"
        env["CARGO_TARGET_DIR"] = str(target_dir)
        produced = target_dir / target / "release" / f"{name}.bin"
        cmd = tc.cargo + ["rustc", "--release", "--target", target, "--bin", name] + flags + std_flags
        if b.get("features"):
            cmd += ["--features", ",".join(b["features"])]
        return cmd + relink_flags(), crate, env, produced, target_dir / target / "release" / name
    pkg, example = b["package"], b["example"]
    target_dir = Path(os.environ.get("CARGO_TARGET_DIR") or out / "target" / f"ws-{cpu}")
    env["CARGO_TARGET_DIR"] = str(target_dir)
    cmd = tc.cargo + ["rustc", "--release", "--target", target, "-p", pkg, "--example", example] + flags + std_flags
    if b.get("features"):
        cmd += ["--features", ",".join(b["features"])]
    produced = target_dir / target / "release" / "examples" / f"{example}.bin"
    return cmd + relink_flags(), workspace, env, produced, target_dir / target / "release" / "examples" / example


def places(produced):
    """Where the linker may have written the program `produced`: it names the file after the crate
    name ('-' -> '_'), and with the target folder of cargo 1.101 it cannot tell an example from a
    program, so an example's file is in release/, not in release/examples/."""
    folders = [produced.parent]
    if produced.parent.name == "examples":
        folders.append(produced.parent.parent)
    names = dict.fromkeys([produced.name, produced.name.replace("-", "_")])
    return [folder / name for folder in folders for name in names]


def run_build(job, manifest, tc, out, logs, offline):
    base, cpu, b = job
    cmd, cwd, env, produced, linked = command_for(job, manifest, tc, out, offline)
    log = logs / f"{base}-{cpu}.log"
    if "cmd" not in b:                  # (a command's output is left to it: cargo may find it fresh)
        for path in places(produced):
            path.unlink(missing_ok=True)
    started = time.monotonic()
    with open(log, "w") as handle:
        handle.write(f"cd {cwd}\n" + " ".join(f"{k}={v}" for k, v in env.items()) + "\n" + " ".join(cmd) + "\n\n")
        handle.flush()
        done = subprocess.run(cmd, cwd=cwd, env=dict(os.environ, **env), stdout=handle, stderr=subprocess.STDOUT)
    seconds = round(time.monotonic() - started, 1)
    target = out / f"{base}-{cpu}.bin"
    produced = next((path for path in places(produced) if path.is_file()), produced)
    if done.returncode == 0 and produced.is_file():
        shutil.copyfile(produced, target)
        return {"base": base, "cpu": cpu, "ok": True, "seconds": seconds, "log": str(log)}
    target.unlink(missing_ok=True)
    return {"base": base, "cpu": cpu, "ok": False, "seconds": seconds, "log": str(log),
            "error": f"exit {done.returncode}" if done.returncode else f"no {produced}"}


def cmd_build(argv):
    p = argparse.ArgumentParser(prog="mac-run build", description="Build a manifest's programs.")
    p.add_argument("manifest", type=Path)
    p.add_argument("--toolchain", required=True, help="+NAME, a toolchain folder, or live[:PROJECTS]")
    p.add_argument("--out", type=Path, required=True)
    p.add_argument("--machines", help="comma-separated: build only the CPUs these machines need")
    p.add_argument("--filter", help="a regex on row ids (program[-variant]/machine)")
    p.add_argument("--exclude-tags", default="", help="comma-separated tags to leave out (e.g. local-only)")
    p.add_argument("--jobs", type=int, default=2, help="builds at a time (each by program; one cargo per CPU)")
    p.add_argument("--online", action="store_true", help="let cargo use the network (default --offline)")
    a = p.parse_args(argv)
    manifest = manifestmod.load(a.manifest)
    tc = Toolchain(a.toolchain)
    out = a.out.resolve()
    logs = out / "build-logs"
    logs.mkdir(parents=True, exist_ok=True)
    jobs = plan(manifest, a.machines.split(",") if a.machines else None, a.filter,
                [t for t in a.exclude_tags.split(",") if t])
    print(f"mac-run build: {len(jobs)} builds with {a.toolchain} into {out}", file=sys.stderr, flush=True)
    # Builds that share a cargo target folder (the workspace examples of one CPU) run one after another.
    lanes = {}
    for job in jobs:
        _, _, _, _, linked = command_for(job, manifest, tc, out, False)
        key = str(Path(linked).parent.parent) if linked else f"{job[0]}-{job[1]}"
        lanes.setdefault(key, []).append(job)
    results = []

    def lane(items):
        done = []
        for job in items:
            r = run_build(job, manifest, tc, out, logs, not a.online)
            text = (f"{'built ' if r['ok'] else 'FAILED'} {r['base']}-{r['cpu']} ({r['seconds']} s)"
                    + ("" if r["ok"] else f": {r['error']}, {r['log']}"))
            if not r["ok"]:              # the compiler's last words, so that CI's log shows them
                lines = Path(r["log"]).read_text(errors="replace").splitlines()
                text += "\n" + "\n".join("    " + line for line in lines[-25:])
            print(text, file=sys.stderr, flush=True)
            done.append(r)
        return done
    with concurrent.futures.ThreadPoolExecutor(a.jobs) as pool:
        for part in pool.map(lane, lanes.values()):
            results += part
    agent = tc.agent()
    if agent:
        shutil.copyfile(agent, out / "agent.bin")
    (out / "build.json").write_text(json.dumps({"toolchain": a.toolchain, "builds": results,
                                                "agent": str(agent) if agent else None}, indent=1))
    failed = [r for r in results if not r["ok"]]
    print(f"mac-run build: {len(results) - len(failed)} of {len(results)} built"
          + (f"; agent.bin from {agent}" if agent else "; no agent.bin found"), file=sys.stderr)
    return 1 if failed else 0
