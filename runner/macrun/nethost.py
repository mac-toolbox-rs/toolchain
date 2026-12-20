"""The host's side of the network rows: small servers the guest reaches at 10.0.2.2.

Two ways, by row:
- TCP only (most rows): QEMU's user networking moves its own host alias away (host=10.0.2.254) and
  forwards 10.0.2.2:PORT with `guestfwd=tcp:10.0.2.2:PORT-cmd:...`: QEMU starts this file once per
  connection with the connection on its standard input and output (and error: nothing may be
  written there). No port on the host is used, runs in parallel do not collide, and restrict=on
  keeps the guest off everything else (no DNS, no internet).
- With UDP (`udp = [PORT, ...]`): UDP cannot go through guestfwd, so slirp keeps 10.0.2.2 as the
  host's loopback, and the runner binds 127.0.0.1:PORT on the host, UDP and TCP, for the run.

    nethost.py serve SERVICE PORT RECORD      (QEMU runs this; one connection)

Services (the ports the examples have built in):
    greet-echo  47652  "hello from the host\\r\\n", then an echo (net-host.py of the std work area)
    echo        7007   an echo (net_check)
    http-echo   8080   an HTTP answer to a request line, else an echo (http_simple, tcp_client)
    repl        8081   a line REPL (tcp_chat)
UDP: an echo on 47652, 7007 and 9000.

Each connection appends one JSON line to RECORD: {"proto", "port", "bytes_in", "head"}.
"""
import json
import os
import socket
import sys
import threading
import time

TCP_SERVICES = {47652: "greet-echo", 7007: "echo", 8080: "http-echo", 8081: "repl"}
UDP_PORTS = (47652, 7007, 9000)
GREETING = b"hello from the host\r\n"
HTTP_BODY = b"<html><body><h1>Hello from the smoke test host</h1></body></html>\r\n"


def record(path, entry):
    with open(path, "a") as handle:
        handle.write(json.dumps(entry) + "\n")


def serve_stdio(service, port, path):
    serve_conn(0, 1, service, port, path)


def serve_conn(fd_in, fd_out, service, port, path):
    seen = bytearray()

    def send(data):
        while data:
            n = os.write(fd_out, data)
            data = data[n:]
    try:
        if service == "greet-echo":
            send(GREETING)
        elif service == "repl":
            send(b"Welcome to TCP REPL! Type 'help' for commands.\n")
        line = b""
        while True:
            data = os.read(fd_in, 65536)
            if not data:
                break
            seen += data
            if service == "http-echo" and seen[:4] in (b"GET ", b"HEAD", b"POST"):
                if b"\r\n\r\n" in seen or b"\n\n" in seen:
                    send(b"HTTP/1.0 200 OK\r\nContent-Type: text/html\r\nContent-Length: %d\r\n"
                         b"Connection: close\r\n\r\n" % len(HTTP_BODY) + HTTP_BODY)
                    break
                continue
            if service == "repl":
                line += data
                while b"\n" in line:
                    one, line = line.split(b"\n", 1)
                    one = one.strip(b"\r").decode("latin-1")
                    if one:
                        send(f"Echo: {one}\n".encode("latin-1"))
                continue
            send(data)
    except OSError:
        pass
    finally:
        record(path, {"proto": "tcp", "port": port, "bytes_in": len(seen),
                      "head": seen[:120].decode("latin-1"), "time": time.time()})


class UdpEcho:
    """An echo on 127.0.0.1:PORT for one run (the guest's 10.0.2.2:PORT)."""

    def __init__(self, port, path):
        self.port, self.path = port, path
        self.sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        self.sock.bind(("127.0.0.1", port))
        self.sock.settimeout(0.5)
        self.running = True
        self.thread = threading.Thread(target=self.loop, daemon=True)
        self.thread.start()

    def loop(self):
        while self.running:
            try:
                data, peer = self.sock.recvfrom(65536)
            except socket.timeout:
                continue
            except OSError:
                return
            try:
                self.sock.sendto(data, peer)
            except OSError:
                pass
            record(self.path, {"proto": "udp", "port": self.port, "bytes_in": len(data),
                               "head": data[:120].decode("latin-1"), "time": time.time()})

    def stop(self):
        self.running = False
        self.thread.join(2)
        self.sock.close()


class TcpServer:
    """A TCP service on 127.0.0.1:PORT for one run (rows with UDP, where 10.0.2.2 is the host)."""

    def __init__(self, port, path):
        self.port, self.path = port, path
        self.service = TCP_SERVICES.get(port, "echo")
        self.sock = socket.socket()
        self.sock.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        self.sock.bind(("127.0.0.1", port))
        self.sock.listen(8)
        self.sock.settimeout(0.5)
        self.running = True
        self.thread = threading.Thread(target=self.loop, daemon=True)
        self.thread.start()

    def loop(self):
        while self.running:
            try:
                conn, _ = self.sock.accept()
            except socket.timeout:
                continue
            except OSError:
                return
            threading.Thread(target=self.one, args=(conn,), daemon=True).start()

    def one(self, conn):
        with conn:
            conn.settimeout(None)
            serve_conn(conn.fileno(), conn.fileno(), self.service, self.port, self.path)

    def stop(self):
        self.running = False
        self.thread.join(2)
        self.sock.close()


def host_servers(ports, path):
    """UDP echo and the TCP service on each port, on the host's loopback. Raises OSError when a
    port is taken."""
    servers = []
    try:
        for port in ports:
            servers.append(UdpEcho(int(port), path))
            servers.append(TcpServer(int(port), path))
    except OSError:
        for server in servers:
            server.stop()
        raise
    return servers


def netdev_option(python, record_path, tcp_ports=None, restrict=True):
    """QEMU's -netdev user option with a guestfwd per TCP service (the TCP-only way)."""
    here = os.path.abspath(__file__)
    parts = ["user", "id=n0", "host=10.0.2.254"] + (["restrict=on"] if restrict else [])
    for port in tcp_ports or TCP_SERVICES:
        cmd = f"{python} -I {here} serve {TCP_SERVICES[port]} {port} {record_path}"
        if "," in cmd:
            raise ValueError("a path with a comma cannot go into a QEMU option")
        parts.append(f"guestfwd=tcp:10.0.2.2:{port}-cmd:{cmd}")
    return ",".join(parts)


def read_records(path):
    try:
        return [json.loads(line) for line in open(path) if line.strip()]
    except OSError:
        return []


def check_expect(records, expects):
    """expects: ["tcp:47652", "udp:9000", ...]: each needs a record with data. Returns problems."""
    problems = []
    for want in expects:
        proto, port = want.split(":")
        if not any(r["proto"] == proto and r["port"] == int(port) and r["bytes_in"] for r in records):
            problems.append(f"the host saw no {proto} data on port {port}")
    return problems


if __name__ == "__main__":
    if len(sys.argv) == 5 and sys.argv[1] == "serve":
        serve_stdio(sys.argv[2], int(sys.argv[3]), sys.argv[4])
    else:
        sys.exit(__doc__)
