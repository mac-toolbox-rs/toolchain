"""The ROM and disks the machines boot: the ones the emulator site already hosts.

https://mac-toolbox-rs.github.io/emulator/ (github.com/mac-toolbox-rs/emulator) is a static build
of Infinite Mac. It publishes the Quadra 650 ROM (the same bytes as the Quadra 610/650/800 ROM,
which QEMU's q800 takes) and "System 7.5.3 (Run) HD", an installed System 7.5.3, as Infinite Mac
chunks: a manifest (assets/0/NAME.dsk-HASH.js, from the Vite build) lists one name per 256 KiB
chunk, blake2b(chunk, digest_size=16, salt=b"raw") in hex, "" for a chunk of zeros; the chunks are
Disk/HASH.chunk. The disk is a flat HFS volume; a Quadra boots it from SCSI once it is wrapped in
a partition map with a SCSI driver, which comes from Infinite Mac's own (public)
"Device Image Header (Apple SCSI 4.3 Driver).hda".

Sources, in the order tried: --emulator-dir (a local checkout of the site: offline); else the site's
repository at the commit the lock file names (raw.githubusercontent.com/mac-toolbox-rs/emulator/
COMMIT/...: those files never change, so a later build of the site, which only ever serves its
newest files, does not break the tests or their cached assets); else the site itself.
Everything fetched is checked against assets.lock.json: a changed hosted disk fails with a clear
message instead of being tested silently (`mac-run assets lock` rewrites the lock after review).
"""
import concurrent.futures
import hashlib
import json
import os
import re
import time
import urllib.parse
import urllib.request
from pathlib import Path

HERE = Path(__file__).resolve().parent
LOCK = HERE.parent / "assets.lock.json"
SITE = "https://mac-toolbox-rs.github.io/emulator/"
RAW = "https://raw.githubusercontent.com/{repository}/{commit}/"
HEADER_NAME = "Device Image Header (Apple SCSI 4.3 Driver).hda"


class AssetError(Exception):
    pass


def sha256_file(path):
    digest = hashlib.sha256()
    with open(path, "rb") as handle:
        for block in iter(lambda: handle.read(1 << 20), b""):
            digest.update(block)
    return digest.hexdigest()


def chunk_name(data):
    return hashlib.blake2b(data, digest_size=16, salt=b"raw").hexdigest()


def parse_manifest(text):
    """(name, totalSize, chunks, chunkSize) of an Infinite Mac disk manifest: the JSON that
    scripts/import-disks.py writes, or the module the Vite build makes of it:
        var e=`NAME`,t=SIZE,n=`h1.h2...`.split(`.`),r=CHUNKSIZE,...;a={name:e,totalSize:t,chunks:n,chunkSize:r,...}"""
    if text.lstrip().startswith("{"):
        m = json.loads(text)
        return m["name"], m["totalSize"], m["chunks"], m["chunkSize"]
    values = dict(re.findall(r"(\w+)=(`[^`]*`(?:\.split\(`\.`\))?|\d+)", text))
    fields = dict(re.findall(r"(name|totalSize|chunks|chunkSize):(\w+)", text))

    def get(field):
        try:
            raw = values[fields[field]]
        except KeyError:
            raise AssetError(f"the manifest has no {field}")
        if raw.endswith(".split(`.`)"):
            return raw[1:raw.index("`", 1)].split(".")
        return raw.strip("`") if raw.startswith("`") else int(raw)
    name, total, chunks, size = get("name"), get("totalSize"), get("chunks"), get("chunkSize")
    if len(chunks) != -(-total // size):
        raise AssetError(f"manifest of {name}: {len(chunks)} chunks do not make {total} bytes of {size}")
    return name, total, chunks, size


class Source:
    """Where the site's files come from: a local checkout (`root`) or the web (`url`, cached), where
    the `pinned` addresses (the site's repository at a commit) are tried before the site."""

    def __init__(self, root=None, url=None, cache=None, pinned=()):
        self.root = Path(root) if root else None
        self.url = url
        self.pinned = [p for p in pinned if p]
        self.cache = Path(cache) if cache else None

    def describe(self):
        return str(self.root) if self.root else " or ".join(self.pinned + [self.url])

    @classmethod
    def for_lock(cls, url, cache, lock=None):
        """The web source for a lock file: its pinned commit first (when the lock names one, and
        `url` is the site the lock was made from), then `url`."""
        lock = lock if lock is not None else load_lock()
        pinned = []
        if lock.get("commit") and lock.get("repository") and url.rstrip("/") == lock.get("site", SITE).rstrip("/"):
            pinned.append(RAW.format(repository=lock["repository"], commit=lock["commit"]))
        return cls(url=url, cache=cache, pinned=pinned)

    def path(self, rel):
        """A local file for a site path (downloaded into the cache when the source is the web)."""
        if self.root:
            path = self.root / rel
            if not path.is_file():
                raise AssetError(f"{path} does not exist")
            return path
        target = self.cache / "site" / rel
        if target.is_file():
            return target
        target.parent.mkdir(parents=True, exist_ok=True)
        problems = []
        for base in self.pinned + [self.url]:
            try:
                download(urllib.parse.urljoin(base, urllib.parse.quote(rel)), target)
                return target
            except AssetError as error:
                problems.append(str(error))
        raise AssetError("; ".join(problems))

    def text(self, rel):
        return self.path(rel).read_text(encoding="utf-8")

    def exists(self, rel):
        try:
            self.path(rel)
            return True
        except AssetError:
            return False

    def find_hashed(self, prefix, suffix):
        """The Vite name (assets/0/PREFIX-HASH.SUFFIX) of a file whose recorded name is gone: the
        site's entry module (embed.html -> assets/0/main-*.js) names it."""
        if self.root:
            hits = sorted((self.root / "assets/0").glob(f"{glob_escape(prefix)}-*{suffix}"))
            if hits:
                return "assets/0/" + hits[0].name
        else:
            page = self.text("embed.html")
            for module in re.findall(r"assets/0/[^\"']+\.js", page):
                found = re.search(re.escape(prefix) + r"-[A-Za-z0-9_-]+" + re.escape(suffix), self.text(module))
                if found:
                    return "assets/0/" + found.group(0)
        raise AssetError(f"{self.describe()} has no {prefix}-*{suffix}")


def glob_escape(text):
    return re.sub(r"([*?\[])", r"[\1]", text)


def part_file(target):
    """Where `target` is written before it gets its name: each process has its own, so that two
    runs that fill the same cache do not write into one file."""
    return Path(f"{target}.{os.getpid()}.part")


def download(url, target, tries=3):
    tmp = part_file(target)
    for attempt in range(tries):
        try:
            with urllib.request.urlopen(url, timeout=60) as response, open(tmp, "wb") as out:
                while block := response.read(1 << 20):
                    out.write(block)
            tmp.replace(target)
            return
        except OSError as error:
            if getattr(error, "code", None) == 404 or attempt == tries - 1:
                tmp.unlink(missing_ok=True)
                raise AssetError(f"cannot fetch {url}: {error}")
            time.sleep(2 * (attempt + 1))


def load_lock(path=LOCK):
    try:
        return json.loads(Path(path).read_text())
    except (OSError, ValueError) as error:
        raise AssetError(f"cannot read the lock file {path}: {error}")


class Assets:
    """The verified files: rom, header, and the assembled flat volumes by disk id."""

    def __init__(self, rom, header, disks):
        self.rom, self.header, self.disks = rom, header, disks


def resolve(source, entry_path, prefix, suffix):
    if source.exists(entry_path):
        return entry_path
    return source.find_hashed(prefix, suffix)


def fetch(source, cache, lock=None, header=None, check=True, log=print):
    """Gets, verifies and assembles everything the lock file names. Returns Assets and the facts
    found (for `assets lock`)."""
    lock = lock if lock is not None else load_lock()
    cache = Path(cache)
    cache.mkdir(parents=True, exist_ok=True)
    facts = {"site": lock.get("site", SITE), "repository": lock.get("repository"),
             "commit": checkout_commit(source.root) or lock.get("commit"), "rom": {}, "header": {}, "disks": {}}
    problems = []

    rom_entry = lock["rom"]
    rom_rel = resolve(source, rom_entry["path"], rom_entry["prefix"], ".rom")
    rom = source.path(rom_rel)
    facts["rom"] = dict(rom_entry, path=rom_rel, size=rom.stat().st_size, sha256=sha256_file(rom))
    if check and facts["rom"]["sha256"] != rom_entry["sha256"]:
        problems.append(f"the hosted ROM {rom_rel} changed (sha256 {facts['rom']['sha256']})")

    header_path = find_header(source, lock["header"], cache, header)
    facts["header"] = dict(lock["header"], sha256=sha256_file(header_path))
    if check and facts["header"]["sha256"] != lock["header"]["sha256"]:
        problems.append(f"the SCSI driver header {header_path} is not the locked one")

    disks = {}
    for disk_id, entry in lock["disks"].items():
        rel = resolve(source, entry["manifest"], entry["name"] + ".dsk", ".js")
        name, total, chunks, size = parse_manifest(source.text(rel))
        out = cache / f"{disk_id}.dsk"
        listing = hashlib.sha256(".".join(chunks).encode()).hexdigest()
        stamp = cache / f"{disk_id}.dsk.chunks"
        if not (out.is_file() and stamp.is_file() and stamp.read_text() == listing and out.stat().st_size == total):
            started = time.monotonic()
            assemble(source, chunks, size, total, out)
            stamp.write_text(listing)
            log(f"assembled {name}: {total >> 20} MiB from {sum(1 for c in chunks if c)} chunks "
                f"({len(chunks)} in all) in {time.monotonic() - started:.1f} s")
        facts["disks"][disk_id] = dict(entry, manifest=rel, name=name, totalSize=total, chunkSize=size,
                                       chunks=sum(1 for c in chunks if c), sha256=sha256_file(out))
        if check and facts["disks"][disk_id]["sha256"] != entry.get("sha256"):
            problems.append(f"hosted disk {name} changed (sha256 {facts['disks'][disk_id]['sha256']}): "
                            "review it, then run `mac-run assets lock`")
        disks[disk_id] = out
    if problems:
        raise AssetError("; ".join(problems))
    return Assets(rom, header_path, disks), facts


def assemble(source, chunks, size, total, out):
    """Writes the volume from its chunks, each checked against its name (8 fetched at a time)."""
    tmp = part_file(out)
    names = sorted(set(c for c in chunks if c))

    def get(name):
        data = source.path(f"Disk/{name}.chunk").read_bytes()
        if chunk_name(data) != name:
            raise AssetError(f"chunk {name} does not match its name")
        return name, data
    with concurrent.futures.ThreadPoolExecutor(8) as pool:
        blobs = dict(pool.map(get, names))
    with open(tmp, "wb") as handle:
        for i, name in enumerate(chunks):
            want = min(size, total - i * size)
            if name:
                data = blobs[name]
                if len(data) != want:
                    raise AssetError(f"chunk {i} ({name}) is {len(data)} bytes, expected {want}")
                handle.seek(i * size)
                handle.write(data)
        handle.truncate(total)
    tmp.replace(out)


def find_header(source, entry, cache, given=None):
    """The SCSI driver header: --header, the site's copy (smoke/), a sibling infinite-mac checkout,
    or Infinite Mac's git at the locked commit (public)."""
    want = entry["sha256"]
    candidates = []
    if given:
        candidates.append(Path(given))
    if source.root:
        candidates.append(source.root / entry["site_path"])
        candidates.append(source.root.parent / "infinite-mac" / "src/Data" / HEADER_NAME)
    for path in candidates:
        if path.is_file() and sha256_file(path) == want:
            return path
    cached = Path(cache) / "apple-scsi-4.3.hda"
    if cached.is_file() and sha256_file(cached) == want:
        return cached
    if source.url:
        sites = [urllib.parse.urljoin(base, urllib.parse.quote(entry["site_path"]))
                 for base in source.pinned + [source.url]]
        for url in sites + [entry["url"]]:
            try:
                download(url, cached)
            except AssetError:
                continue
            if sha256_file(cached) == want:
                return cached
    if given:
        return Path(given)
    raise AssetError("no SCSI driver header with the locked sha256 (give --header, or --emulator-dir "
                     "beside an infinite-mac checkout, or fetch from the site)")


def checkout_commit(root):
    """The commit of a local checkout of the site, when it is clean (for `assets lock`)."""
    if not root:
        return None
    import subprocess
    try:
        head = subprocess.run(["git", "-C", str(root), "rev-parse", "HEAD"], capture_output=True, text=True)
        dirty = subprocess.run(["git", "-C", str(root), "status", "--porcelain"], capture_output=True, text=True)
    except OSError:
        return None
    if head.returncode or dirty.returncode or dirty.stdout.strip():
        return None
    return head.stdout.strip()


def write_lock(facts, path=LOCK):
    Path(path).write_text(json.dumps(facts, indent=2) + "\n")


def default_cache():
    base = os.environ.get("XDG_CACHE_HOME") or os.path.join(os.path.expanduser("~"), ".cache")
    return Path(base) / "mac-run"
