#!/usr/bin/env python3
"""Make the downloads from a toolchain that build-toolchain.sh built.

    package.py components --toolchain DIR --out DIST
    package.py clang --llvm DIR --sources FILE --host HOST --out DIST
    package.py manifest --dist DIST --base-url URL --date YYYY-MM-DD --out DIR

`components` writes, for the host the toolchain was built on:

    DIST/rustc-nightly-<host>.tar.xz           the components rustup installs, in the layout
    DIST/cargo-nightly-<host>.tar.xz           of Rust's own downloads (rust-installer
    DIST/rust-std-nightly-<host>.tar.xz        version 3)
    DIST/rust-std-nightly-<target>.tar.xz      one for each classic Mac OS target
    DIST/rust-classic-mac-nightly-<host>.tar.xz
                                               the whole toolchain as one folder, for
                                               `rustup toolchain link` (install.sh)
    DIST/<host>.json                           the version and each file's SHA-256

The rustc component holds the toolchain's share/ folder, so the host agent
(share/classic-mac/agent.bin, a Mac file that is the same for every host) comes with every
install, by rustup or as one folder, at $(rustc --print sysroot)/share/classic-mac/agent.bin.

`clang` writes, from the LLVM that build-llvm.sh installed:

    DIST/clang-classic-mac-nightly-<host>.tar.xz

one folder with clang, clang++, the linkers pef-ld and code-ld, ar, nm, ranlib, objcopy and strip, for
C and C++ programs (rustup has no part in it), and sources.env, which names the commits of the SDK
and of picolibc that go with it.

`manifest` reads the <host>.json files of one or more hosts that were gathered in one DIST
folder and writes what a rustup dist server holds:

    DIR/dist/channel-rust-nightly.toml (+ .sha256)
    DIR/dist/<date>/channel-rust-nightly.toml (+ .sha256)

with every download at URL/<file name>. The classic Mac OS targets' standard library is the
same for every host (it is taken from the first host that has it, in the order x86_64 Linux,
aarch64 Linux, macOS), so a release holds one copy. The hosts' agents must be the same file.
"""
import argparse
import hashlib
import io
import json
import os
import subprocess
import sys
import tarfile

CLASSIC = ["powerpc-apple-macos9", "m68k-apple-macos"]
# The host agent (agent/), in the rustc component with the rest of share/.
AGENT = "share/classic-mac/agent.bin"
HOST_ORDER = ["x86_64-unknown-linux-gnu", "aarch64-unknown-linux-gnu",
              "aarch64-apple-darwin", "x86_64-apple-darwin"]


def sha256(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for block in iter(lambda: f.read(1 << 20), b""):
            h.update(block)
    return h.hexdigest()


def files_under(root, *parts):
    """Paths relative to root of every file under root/parts, sorted."""
    top = os.path.join(root, *parts)
    if os.path.isfile(top):
        return [os.path.join(*parts)]
    found = []
    for folder, dirs, names in os.walk(top):
        dirs.sort()
        for name in sorted(names):
            found.append(os.path.relpath(os.path.join(folder, name), root))
    return found


def add_bytes(tar, name, data, mode=0o644):
    info = tarfile.TarInfo(name)
    info.size = len(data)
    info.mode = mode
    tar.addfile(info, io.BytesIO(data))


def add_dirs(tar, name, seen):
    """Entries for the folders above `name` (rustup warns when a file's folder has none)."""
    parts = name.split("/")[:-1]
    for i in range(1, len(parts) + 1):
        folder = "/".join(parts[:i])
        if folder not in seen:
            seen.add(folder)
            info = tarfile.TarInfo(folder)
            info.type = tarfile.DIRTYPE
            info.mode = 0o755
            tar.addfile(info)


def add_file(tar, path, name):
    info = tar.gettarinfo(path, name)
    info.uid = info.gid = 0
    info.uname = info.gname = ""
    info.mode = 0o755 if info.mode & 0o100 else 0o644
    info.mtime = 0
    with open(path, "rb") as f:
        tar.addfile(info, f)


def write_component(dist, toolchain, package, target, component, files):
    """A rust-installer tarball with one component."""
    top = f"{package}-nightly-{target}"
    path = os.path.join(dist, top + ".tar.xz")
    with tarfile.open(path, "w:xz") as tar:
        seen = set()
        add_dirs(tar, f"{top}/x", seen)
        add_bytes(tar, f"{top}/rust-installer-version", b"3\n")
        add_bytes(tar, f"{top}/components", (component + "\n").encode())
        add_dirs(tar, f"{top}/{component}/x", seen)
        add_bytes(tar, f"{top}/{component}/manifest.in",
                  "".join(f"file:{f}\n" for f in files).encode())
        for f in files:
            add_dirs(tar, f"{top}/{component}/{f}", seen)
            add_file(tar, os.path.join(toolchain, f), f"{top}/{component}/{f}")
    return os.path.basename(path)


def components(args):
    tc = os.path.abspath(args.toolchain)
    os.makedirs(args.out, exist_ok=True)
    verbose = subprocess.run([os.path.join(tc, "bin", "rustc"), "-vV"], check=True,
                             capture_output=True, text=True).stdout
    fields = dict(line.split(": ", 1) for line in verbose.splitlines()[1:])
    host = fields["host"]
    version = verbose.splitlines()[0].removeprefix("rustc ")
    cargo_version = subprocess.run([os.path.join(tc, "bin", "cargo"), "-V"], check=True,
                                   capture_output=True, text=True).stdout.strip()
    cargo_version = cargo_version.removeprefix("cargo ")
    if not os.path.isfile(os.path.join(tc, AGENT)):
        sys.exit(f"{tc} has no {AGENT}: build-toolchain.sh puts it there (scripts/build-agent.sh)")

    lib = [f for f in os.listdir(os.path.join(tc, "lib")) if f != "rustlib"]
    rustc_files = ["bin/rustc", "bin/rustdoc"]
    rustc_files += sorted(os.path.join("lib", f) for f in lib)
    rustc_files += files_under(tc, "libexec")
    rustc_files += files_under(tc, "lib", "rustlib", host, "bin")
    rustc_files += files_under(tc, "share")
    made = {}

    def record(key, name):
        made[key] = {"file": name, "sha256": sha256(os.path.join(args.out, name))}
        print(f"{name}: {os.path.getsize(os.path.join(args.out, name)) >> 20} MiB", file=sys.stderr)

    record("rustc", write_component(args.out, tc, "rustc", host, "rustc", rustc_files))
    record("cargo", write_component(args.out, tc, "cargo", host, "cargo", ["bin/cargo"]))
    for target in [host] + CLASSIC:
        record(f"rust-std/{target}", write_component(
            args.out, tc, "rust-std", target, f"rust-std-{target}",
            files_under(tc, "lib", "rustlib", target, "lib")))

    # The whole toolchain as one folder.
    top = f"rust-classic-mac-nightly-{host}"
    path = os.path.join(args.out, top + ".tar.xz")
    with tarfile.open(path, "w:xz") as tar:
        seen = set()
        for f in files_under(tc):
            add_dirs(tar, f"{top}/{f}", seen)
            add_file(tar, os.path.join(tc, f), f"{top}/{f}")
    record("toolchain", os.path.basename(path))

    with open(os.path.join(args.out, host + ".json"), "w") as f:
        json.dump({"host": host, "version": version, "cargo_version": cargo_version,
                   "commit": fields.get("commit-hash", ""), "files": made,
                   "agent_sha256": sha256(os.path.join(tc, AGENT))}, f, indent=2)
        f.write("\n")


def clang(args):
    """What is needed to compile and link C and C++: the programs, and clang's own headers."""
    root = os.path.abspath(args.llvm)
    names = ["clang", "clang++", "lld", "pef-ld", "code-ld", "llvm-ar", "llvm-nm", "llvm-ranlib", "llvm-objcopy", "llvm-strip"]
    programs = set()
    for name in names:
        path = os.path.join("bin", name)
        while True:                 # a program of several names is a link to one file
            if not os.path.lexists(os.path.join(root, path)):
                sys.exit(f"{root} has no {path}")
            programs.add(path)
            if not os.path.islink(os.path.join(root, path)):
                break
            link = os.readlink(os.path.join(root, path))
            if os.path.isabs(link):
                sys.exit(f"{path} in {root} is a link out of it: {link}")
            path = os.path.normpath(os.path.join("bin", link))
    headers = files_under(root, "lib", "clang")
    if not any(f.endswith("/include/stddef.h") for f in headers):
        sys.exit(f"{root} has no headers of clang's")
    top = f"clang-classic-mac-nightly-{args.host}"
    os.makedirs(args.out, exist_ok=True)
    path = os.path.join(args.out, top + ".tar.xz")
    with tarfile.open(path, "w:xz") as tar:
        seen = set()
        for f in sorted(programs) + headers:
            add_dirs(tar, f"{top}/{f}", seen)
            if os.path.islink(os.path.join(root, f)):
                info = tarfile.TarInfo(f"{top}/{f}")
                info.type = tarfile.SYMTYPE
                info.linkname = os.readlink(os.path.join(root, f))
                tar.addfile(info)
            else:
                add_file(tar, os.path.join(root, f), f"{top}/{f}")
        add_file(tar, args.sources, f"{top}/sources.env")
    print(f"{os.path.basename(path)}: {os.path.getsize(path) >> 20} MiB", file=sys.stderr)


def manifest(args):
    hosts = {}
    for name in sorted(os.listdir(args.dist)):
        if name.endswith(".json"):
            info = json.load(open(os.path.join(args.dist, name)))
            hosts[info["host"]] = info
    if not hosts:
        sys.exit(f"no <host>.json in {args.dist}")
    order = [h for h in HOST_ORDER if h in hosts] + sorted(set(hosts) - set(HOST_ORDER))
    versions = {hosts[h]["version"] for h in order}
    if len(versions) != 1:
        sys.exit(f"the hosts' compilers differ: {sorted(versions)}")
    version = versions.pop()
    # The agent is a Mac file: every host's build of it is the same.
    agents = {hosts[h].get("agent_sha256") for h in order}
    if len(agents) != 1 or None in agents:
        sys.exit(f"the hosts' agents ({AGENT}) differ: " +
                 ", ".join(f"{h} {hosts[h].get('agent_sha256')}" for h in order))
    base = args.base_url.rstrip("/")

    def entry(out, table, item):
        if not os.path.isfile(os.path.join(args.dist, item["file"])):
            sys.exit(f"{item['file']} is not in {args.dist}")
        out.append(f"[{table}]")
        out.append("available = true")
        out.append(f'xz_url = "{base}/{item["file"]}"')
        out.append(f'xz_hash = "{item["sha256"]}"')
        if args.gz_fields:
            # rustup versions that insist on the gzip fields: the same file under both names
            out.append(f'url = "{base}/{item["file"]}"')
            out.append(f'hash = "{item["sha256"]}"')

    std = {h: hosts[h]["files"][f"rust-std/{h}"] for h in order}
    for target in CLASSIC:
        std[target] = hosts[order[0]]["files"][f"rust-std/{target}"]

    out = ['manifest-version = "2"', f'date = "{args.date}"', ""]
    out += ["[pkg.rust]", f'version = "{version}"', ""]
    for h in order:
        entry(out, f"pkg.rust.target.{h}", hosts[h]["files"]["toolchain"])
        for pkg in ("rustc", "cargo", "rust-std"):
            out += ["", f"[[pkg.rust.target.{h}.components]]", f'pkg = "{pkg}"', f'target = "{h}"']
        for target in std:
            if target != h:
                out += ["", f"[[pkg.rust.target.{h}.extensions]]", 'pkg = "rust-std"',
                        f'target = "{target}"']
        out.append("")
    for pkg in ("rustc", "cargo"):
        pkg_version = version if pkg == "rustc" else hosts[order[0]]["cargo_version"]
        out += [f"[pkg.{pkg}]", f'version = "{pkg_version}"', ""]
        for h in order:
            entry(out, f"pkg.{pkg}.target.{h}", hosts[h]["files"][pkg])
            out.append("")
    out += ["[pkg.rust-std]", f'version = "{version}"', ""]
    for target, item in std.items():
        entry(out, f"pkg.rust-std.target.{target}", item)
        out.append("")
    out += ["[profiles]"]
    for profile in ("minimal", "default", "complete"):
        out.append(f'{profile} = ["rustc", "cargo", "rust-std"]')
    out += ["", "[renames]", ""]
    text = "\n".join(out)

    for folder in ("dist", os.path.join("dist", args.date)):
        d = os.path.join(args.out, folder)
        os.makedirs(d, exist_ok=True)
        name = "channel-rust-nightly.toml"
        with open(os.path.join(d, name), "w") as f:
            f.write(text)
        with open(os.path.join(d, name + ".sha256"), "w") as f:
            f.write(f"{hashlib.sha256(text.encode()).hexdigest()}  {name}\n")
    # What a release holds: every host's files, the classic targets' std once.
    keep = set()
    for h in order:
        keep |= {hosts[h]["files"][k]["file"] for k in ("rustc", "cargo", "toolchain")}
    keep |= {item["file"] for item in std.values()}
    clangs = [f"clang-classic-mac-nightly-{h}.tar.xz" for h in order]
    for name in clangs:
        if not os.path.isfile(os.path.join(args.dist, name)):
            sys.exit(f"{name} is not in {args.dist}")
    wanted = {i["file"]: i["sha256"] for h in order for i in hosts[h]["files"].values()
              if i["file"] in keep and (h == order[0] or i["file"] not in
                                        {j["file"] for j in hosts[order[0]]["files"].values()})}
    for name, digest in sorted(wanted.items()):
        if sha256(os.path.join(args.dist, name)) != digest:
            sys.exit(f"{name} in {args.dist} is not the file its host's .json describes")
    with open(os.path.join(args.out, "release-files.txt"), "w") as f:
        f.write("".join(name + "\n" for name in sorted(keep) + clangs))
    print(f"{version}, {args.date}: {', '.join(order)}", file=sys.stderr)


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    sub = parser.add_subparsers(dest="command", required=True)
    p = sub.add_parser("components")
    p.add_argument("--toolchain", required=True)
    p.add_argument("--out", required=True)
    p.set_defaults(run=components)
    p = sub.add_parser("clang")
    p.add_argument("--llvm", required=True)
    p.add_argument("--sources", required=True)
    p.add_argument("--host", required=True)
    p.add_argument("--out", required=True)
    p.set_defaults(run=clang)
    p = sub.add_parser("manifest")
    p.add_argument("--dist", required=True)
    p.add_argument("--base-url", required=True)
    p.add_argument("--date", required=True)
    p.add_argument("--out", required=True)
    p.add_argument("--gz-fields", action="store_true")
    p.set_defaults(run=manifest)
    args = parser.parse_args()
    args.run(args)


if __name__ == "__main__":
    main()
