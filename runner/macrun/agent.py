"""The host agent's protocol (agent/agent.c): frames on the Mac's modem port.

    01 'R' type length(2, big-endian) payload sum        sum = type + both length bytes + payload, mod 256

From the Mac: 'H' version code (the agent is installed), 'L' version cpu a(4) b(4) name (a
program started; the host answers 'l'), 'O'/'E' bytes (standard output/error), 'I' max(2) (the
program reads standard input; the host answers 'i' with at most max bytes, none = end of input),
'X' status(4, signed) (the program ended). 'G' is the debugger stub's, not used here.
"""
import queue
import socket
import threading


def encode(kind, payload=b""):
    head = bytes([ord(kind)]) + len(payload).to_bytes(2, "big")
    return b"\x01R" + head + payload + bytes([sum(head + payload) & 0xFF])


class Decoder:
    """Turns a byte stream into (kind, payload) frames. Bytes outside frames (the firmware's own
    output at start-up) and frames with a wrong sum are skipped."""

    def __init__(self):
        self.buf = b""

    def feed(self, data):
        self.buf += data
        frames = []
        while True:
            at = self.buf.find(b"\x01R")
            if at < 0:
                self.buf = self.buf[-1:] if self.buf.endswith(b"\x01") else b""
                return frames
            self.buf = self.buf[at:]
            if len(self.buf) < 5:
                return frames
            kind, length = self.buf[2], int.from_bytes(self.buf[3:5], "big")
            if len(self.buf) < 6 + length:
                return frames
            payload, total = self.buf[5:5 + length], self.buf[5 + length]
            if (kind + self.buf[3] + self.buf[4] + sum(payload)) & 0xFF != total:
                self.buf = self.buf[2:]
                continue
            self.buf = self.buf[6 + length:]
            frames.append((chr(kind), bytes(payload)))


def describe_start(payload):
    """The 'L' frame: (cpu, a, b, name)."""
    cpu = payload[1] if len(payload) > 1 else 0
    a = int.from_bytes(payload[2:6], "big") if len(payload) >= 6 else 0
    b = int.from_bytes(payload[6:10], "big") if len(payload) >= 10 else 0
    return {1: "68k", 2: "ppc"}.get(cpu, str(cpu)), a, b, payload[10:].decode("mac_roman", "replace")


class Link:
    """The agent's side of the serial socket: a reader thread puts frames on `events`; send()
    writes host frames. A closed socket puts ('EOF', b'')."""

    def __init__(self, sock):
        self.sock = sock
        self.events = queue.Queue()
        self.lock = threading.Lock()
        self.raw = bytearray()          # every byte received, for the log
        threading.Thread(target=self._read, daemon=True).start()

    def _read(self):
        decoder = Decoder()
        while True:
            try:
                data = self.sock.recv(65536)
            except OSError:
                data = b""
            if not data:
                self.events.put(("EOF", b""))
                return
            self.raw += data
            for frame in decoder.feed(data):
                self.events.put(frame)

    def send(self, kind, payload=b""):
        with self.lock:
            try:
                self.sock.sendall(encode(kind, payload))
            except OSError:
                pass

    def close(self):
        try:
            self.sock.close()
        except OSError:
            pass


def connect_unix(path, process, seconds=20):
    """Connects to QEMU's serial socket (server=on,wait=off), while QEMU starts."""
    import time
    end = time.monotonic() + seconds
    while True:
        sock = socket.socket(socket.AF_UNIX)
        try:
            sock.connect(str(path))
            return sock
        except OSError:
            sock.close()
            if process.poll() is not None or time.monotonic() > end:
                return None
            time.sleep(0.05)
