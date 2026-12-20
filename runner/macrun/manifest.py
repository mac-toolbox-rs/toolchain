"""Smoke manifests: TOML, one [[program]] per program, expanded into one row per machine.

    [defaults]                      any program field; also lto_68k
    [[program]]
    name = "threads"
    build = { crate = "programs/threads" }            # or { package, example, features, env }, or { cmd, output }
    machines = ["q800", "os9-ppc", "os9-68k"]
    expect = ['^std-libc threads: (\\d+)/\\1 ok$']
    [program.on.q800]                                  # per-machine overrides of any field
    expect = [...]

README.md (runner/) lists every field.
"""
import dataclasses
import re
import tomllib
from pathlib import Path

CPU = {"q800": "68k", "os9-ppc": "ppc", "os9-68k": "68k"}
TARGET = {"68k": "m68k-apple-macos", "ppc": "powerpc-apple-macos9"}
RUN_FIELDS = ("judge", "expect", "expect_stderr", "reject", "expect_status", "stdin", "input", "result_file",
              "result_expect", "marker", "expect_panic", "agent", "net", "udp", "net_expect", "data_files", "boot_timeout",
              "start_timeout", "timeout", "settle")
FIELDS = set(RUN_FIELDS) | {"name", "variant", "build", "machines", "allow_failure", "flaky", "tags", "on",
                            "bin", "note", "panic", "lto_68k", "skip"}


class ManifestError(Exception):
    pass


@dataclasses.dataclass
class Row:
    id: str                 # "<program>[-variant]/<machine>"
    base: str               # "<program>[-variant]": the file is <base>-<cpu>.bin
    machine: str
    cpu: str
    fields: dict
    build: dict
    allow_failure: bool = False
    flaky: bool = False
    tags: tuple = ()
    skip: str = None        # a reason this row is not run (listed as SKIP)


def load(path):
    path = Path(path)
    try:
        data = tomllib.loads(path.read_text())
    except (OSError, tomllib.TOMLDecodeError) as error:
        raise ManifestError(f"{path}: {error}")
    defaults = data.get("defaults", {})
    programs = data.get("program", [])
    seen = set()
    for p in programs:
        unknown = set(p) - FIELDS
        if unknown:
            raise ManifestError(f"{path}: program {p.get('name')!r} has unknown fields {sorted(unknown)}")
        if "name" not in p or "build" not in p:
            raise ManifestError(f"{path}: every program needs a name and a build")
        key = p["name"] + ("-" + p["variant"] if p.get("variant") else "")
        if key in seen:
            raise ManifestError(f"{path}: {key} is listed twice")
        seen.add(key)
        for m in p.get("machines", defaults.get("machines", [])):
            if m not in CPU:
                raise ManifestError(f"{path}: {key}: unknown machine {m!r}")
    return {"path": path, "root": path.parent, "defaults": defaults, "programs": programs,
            "workspace": data.get("workspace", {})}


def expand(manifest):
    rows = []
    d = manifest["defaults"]
    for p in manifest["programs"]:
        base = p["name"] + ("-" + p["variant"] if p.get("variant") else "")
        for machine in p.get("machines", d.get("machines", ["q800"])):
            fields = {k: v for k, v in d.items() if k in RUN_FIELDS}
            fields.update({k: v for k, v in p.items() if k in RUN_FIELDS})
            override = p.get("on", {}).get(machine, {})
            fields.update({k: v for k, v in override.items() if k in RUN_FIELDS})
            build = dict(p["build"])
            build.setdefault("bin", p.get("bin"))
            build["panic"] = p.get("panic", d.get("panic", "abort"))
            build["lto_68k"] = p.get("lto_68k", d.get("lto_68k"))
            skip = override.get("skip", p.get("skip"))
            rows.append(Row(f"{base}/{machine}", base, machine, CPU[machine], fields, build,
                            bool(override.get("allow_failure", p.get("allow_failure", False))),
                            bool(override.get("flaky", p.get("flaky", False))),
                            tuple(p.get("tags", ())) + tuple(override.get("tags", ())), skip))
    return rows


def select(rows, machines=None, filt=None, tags=None, exclude_tags=None, shard=None):
    out = []
    for r in rows:
        if machines and r.machine not in machines:
            continue
        if filt and not re.search(filt, r.id):
            continue
        if tags and not set(tags) & set(r.tags):
            continue
        if exclude_tags and set(exclude_tags) & set(r.tags):
            continue
        out.append(r)
    if shard:
        index, count = shard
        # net rows (fixed UDP ports) go to the first shard
        net = [r for r in out if r.fields.get("udp")]
        rest = [r for r in out if not r.fields.get("udp")]
        out = (net if index == 1 else []) + [r for i, r in enumerate(rest) if i % count == index - 1]
    return out
