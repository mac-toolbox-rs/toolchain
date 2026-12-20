"""One QEMU process: started in its own process group, driven through QMP on a unix socket."""
import contextlib
import json
import os
import re
import signal
import socket
import struct
import subprocess
import threading
import time
import zlib
from pathlib import Path


class QemuError(Exception):
    pass


# Every QEMU this process started and has not stopped: each runs in its own session (so that a
# Ctrl-C meant for mac-run does not reach it), so mac-run must end them itself when it is stopped.
_live = set()
_live_lock = threading.Lock()


def kill_all():
    """Ends every QEMU still running (a signal handler calls this before mac-run exits)."""
    with _live_lock:
        processes = list(_live)
    for process in processes:
        with contextlib.suppress(ProcessLookupError, PermissionError, OSError):
            os.killpg(process.pid, signal.SIGKILL)


def stop_on_signals():
    """SIGTERM, SIGINT and SIGHUP end the running QEMUs, then mac-run (status 128 + the signal)."""
    def handler(signum, frame):
        kill_all()
        os._exit(128 + signum)
    for sig in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
        with contextlib.suppress(ValueError, OSError):    # not the main thread: leave it
            signal.signal(sig, handler)


# QMP qcodes for the characters a test types.
CHAR_KEYS = {" ": ["spc"], "\n": ["ret"], "\r": ["ret"], "\t": ["tab"], ".": ["dot"], ",": ["comma"],
             "-": ["minus"], "=": ["equal"], "/": ["slash"], ";": ["semicolon"], "'": ["apostrophe"],
             ":": ["shift", "semicolon"], "!": ["shift", "1"], "?": ["shift", "slash"], "_": ["shift", "minus"]}


def text_keys(text):
    """Each character of `text` as a list of qcodes for one send-key."""
    out = []
    for ch in text:
        if ch in CHAR_KEYS:
            out.append(CHAR_KEYS[ch])
        elif ch.isdigit() or ("a" <= ch <= "z"):
            out.append([ch])
        elif "A" <= ch <= "Z":
            out.append(["shift", ch.lower()])
        else:
            raise QemuError(f"cannot type {ch!r}")
    return out


def tail(path, lines=12):
    try:
        return "".join(Path(path).read_text(errors="replace").splitlines(True)[-lines:]).strip() or "(no output)"
    except OSError:
        return "(no output)"


def ppm_to_png(blob):
    """A binary PPM (screendump without format=png) as PNG bytes."""
    header = re.match(rb"P6\s+(\d+)\s+(\d+)\s+255\s", blob)
    if not header:
        raise QemuError("the screen dump is not a binary PPM")
    width, height = int(header[1]), int(header[2])
    pixels = blob[header.end():]
    raw = b"".join(b"\0" + pixels[y * width * 3:(y + 1) * width * 3] for y in range(height))
    chunk = lambda kind, body: struct.pack(">I", len(body)) + kind + body + struct.pack(">I", zlib.crc32(kind + body))
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)) +
            chunk(b"IDAT", zlib.compress(raw)) + chunk(b"IEND", b""))


class Qemu:
    def __init__(self, command, work, nice=None, env=None):
        self.work = Path(work)
        self.qmp_path = self.work / "qmp.sock"
        self.stderr_path = self.work / "qemu.stderr"
        if len(str(self.qmp_path)) > 100:
            raise QemuError(f"the work folder {self.work} is too deep for a unix socket path "
                            "(over 104 bytes): give --work a shorter folder")
        self.command = list(command) + ["-display", "none", "-qmp", f"unix:{self.qmp_path},server=on,wait=off"]
        if nice:
            self.command = ["nice", "-n", str(nice)] + self.command
        (self.work / "cmdline.txt").write_text(" ".join(self.command) + "\n")
        self.env = env
        self.process = None
        self.sock = None
        self.lock = threading.Lock()

    def start(self):
        try:
            with open(self.stderr_path, "wb") as stderr:
                self.process = subprocess.Popen(self.command, stdin=subprocess.DEVNULL, stdout=stderr,
                                                stderr=stderr, start_new_session=True, env=self.env)
        except FileNotFoundError:
            raise QemuError(f"{self.command[0]} is not installed")
        with _live_lock:
            _live.add(self.process)
        self.started = time.monotonic()
        end = time.monotonic() + 20
        while True:
            if self.process.poll() is not None:
                raise QemuError("QEMU exited at start-up: " + tail(self.stderr_path))
            sock = socket.socket(socket.AF_UNIX)
            try:
                sock.connect(str(self.qmp_path))
                break
            except OSError:
                sock.close()
                if time.monotonic() > end:
                    raise QemuError("QEMU's monitor did not come up")
                time.sleep(0.05)
        sock.settimeout(60)
        self.sock = sock
        self.reader = sock.makefile("r", encoding="utf-8")
        self.reader.readline()
        self.command_("qmp_capabilities")

    def alive(self):
        return self.process is not None and self.process.poll() is None

    def command_(self, name, **arguments):
        message = {"execute": name}
        if arguments:
            message["arguments"] = arguments
        with self.lock:
            try:
                self.sock.sendall((json.dumps(message) + "\n").encode())
                while True:
                    line = self.reader.readline()
                    if not line:
                        raise QemuError(f"QEMU closed its monitor during {name}")
                    reply = json.loads(line)
                    if "return" in reply:
                        return reply["return"]
                    if "error" in reply:
                        raise QemuError(f"QMP {name}: {reply['error'].get('desc')}")
            except (OSError, ValueError) as error:
                raise QemuError(f"QMP {name}: {error}")

    def send_keys(self, combo, hold_ms=150):
        """combo: 'meta_l+q', 'ret', ...: one key press with the keys held together."""
        keys = combo.split("+") if isinstance(combo, str) else combo
        self.command_("send-key", keys=[{"type": "qcode", "data": k} for k in keys], **{"hold-time": hold_ms})

    def type_text(self, text):
        for keys in text_keys(text):
            self.send_keys(keys, 80)
            time.sleep(0.12)

    def click(self):
        """A mouse button press and release where the pointer is (QMP input-send-event)."""
        for down in (True, False):
            self.command_("input-send-event", events=[{"type": "btn", "data": {"down": down, "button": "left"}}])
            time.sleep(0.15)

    def read_memory(self, address, size, logical=False):
        """Guest memory: physical (pmemsave) or as the CPU sees it (memsave)."""
        dump = self.work / f"mem-{threading.get_ident()}.bin"
        try:
            if logical:
                self.command_("memsave", val=address, size=size, filename=str(dump))
            else:
                self.command_("pmemsave", val=address, size=size, filename=str(dump))
            return dump.read_bytes()
        finally:
            dump.unlink(missing_ok=True)

    def ram_dump(self, size, path):
        self.command_("pmemsave", val=0, size=size, filename=str(path))
        return Path(path)

    def screenshot(self, path):
        path = Path(path)
        with contextlib.suppress(QemuError, OSError):
            self.command_("screendump", filename=str(path), format="png")
            if path.read_bytes()[:8] == b"\x89PNG\r\n\x1a\n":
                return path
        ppm = self.work / "screen.ppm"
        self.command_("screendump", filename=str(ppm))
        path.write_bytes(ppm_to_png(ppm.read_bytes()))
        ppm.unlink(missing_ok=True)
        return path

    def stop(self):
        process = self.process
        if process is None:
            return
        if process.poll() is None and self.sock:
            with contextlib.suppress(Exception):
                self.sock.settimeout(3)
                self.command_("quit")
            with contextlib.suppress(subprocess.TimeoutExpired):
                process.wait(timeout=5)
        for sig in (signal.SIGTERM, signal.SIGKILL):
            if process.poll() is not None:
                break
            with contextlib.suppress(ProcessLookupError, PermissionError):
                os.killpg(process.pid, sig)
            with contextlib.suppress(subprocess.TimeoutExpired):
                process.wait(timeout=5)
        if self.sock:
            with contextlib.suppress(OSError):
                self.sock.close()
        with _live_lock:
            _live.discard(process)
        self.process = None
