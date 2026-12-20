"""Unit tests of the runner's parts that need no emulator: `python3 -m unittest discover runner/tests`."""
import hashlib
import json
import struct
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from macrun import agent, assets, disk, manifest, nethost, program, report  # noqa: E402
from macrun.qemu import QemuError, text_keys  # noqa: E402
from macrun.run import Result, Spec, agent_verdict  # noqa: E402

ROOT = Path(__file__).resolve().parents[2]


class AgentFrames(unittest.TestCase):
    def test_round_trip_with_noise(self):
        frames = agent.encode("O", b"hello\n") + agent.encode("X", (3).to_bytes(4, "big"))
        d = agent.Decoder()
        got = d.feed(b"firmware noise\x01" + frames[:7]) + d.feed(frames[7:])
        self.assertEqual(got, [("O", b"hello\n"), ("X", b"\0\0\0\3")])

    def test_bad_sum_is_skipped(self):
        bad = bytearray(agent.encode("O", b"x"))
        bad[-1] ^= 0xFF
        self.assertEqual(agent.Decoder().feed(bytes(bad) + agent.encode("E", b"y")), [("E", b"y")])

    def test_empty_payload(self):
        self.assertEqual(agent.Decoder().feed(agent.encode("H")), [("H", b"")])

    def test_describe_start(self):
        payload = b"\0\2" + (0x1234).to_bytes(4, "big") + (0).to_bytes(4, "big") + b"hello"
        self.assertEqual(agent.describe_start(payload), ("ppc", 0x1234, 0, "hello"))


class MacBinary(unittest.TestCase):
    def load(self, blob):
        path = Path(tempfile.mkdtemp()) / "p.bin"
        path.write_bytes(blob)
        return program.load(path)

    def test_round_trip(self):
        p = self.load(program.make_macbinary("std_counter", b"APPL", b"????", b"Joy!peffpwpc", b"rsrc" * 100))
        self.assertEqual((p.name, p.ftype, p.creator, p.data[:4], len(p.rsrc)),
                         ("std_counter", b"APPL", b"????", b"Joy!", 400))
        self.assertEqual(p.cpu, "ppc")

    def test_68k_is_resource_only(self):
        p = self.load(program.make_macbinary("hello", b"APPL", b"????", b"", b"x" * 10))
        self.assertEqual(p.cpu, "68k")

    def test_crc(self):
        self.assertEqual(program.crc_xmodem(b"123456789"), 0x31C3)

    def test_rejects_garbage(self):
        self.assertIsNone(program.parse_macbinary(b"\1" * 200))
        with self.assertRaises(program.ProgramError):
            self.load(b"\1" * 200)


class Manifests(unittest.TestCase):
    def write(self, text):
        folder = Path(tempfile.mkdtemp())
        path = folder / "m.toml"
        path.write_text(text)
        return path

    def test_expand_overrides_and_defaults(self):
        path = self.write('''
[defaults]
machines = ["q800", "os9-ppc"]
timeout = 60
[[program]]
name = "a"
build = { crate = "a" }
expect = ['^ok$']
[program.on.os9-ppc]
timeout = 90
allow_failure = true
[[program]]
name = "a"
variant = "console"
build = { same = "a" }
machines = ["q800"]
judge = "marker"
marker = "ok 42"
''')
        rows = manifest.expand(manifest.load(path))
        self.assertEqual([r.id for r in rows], ["a/q800", "a/os9-ppc", "a-console/q800"])
        self.assertEqual(rows[0].fields["timeout"], 60)
        self.assertEqual(rows[1].fields["timeout"], 90)
        self.assertTrue(rows[1].allow_failure and not rows[0].allow_failure)
        self.assertEqual(rows[1].cpu, "ppc")
        self.assertEqual(rows[2].build["same"], "a")

    def test_unknown_field_and_duplicate(self):
        with self.assertRaises(manifest.ManifestError):
            manifest.load(self.write('[[program]]\nname = "a"\nbuild = {}\nexpekt = []\n'))
        with self.assertRaises(manifest.ManifestError):
            manifest.load(self.write('[[program]]\nname = "a"\nbuild = {}\n[[program]]\nname = "a"\nbuild = {}\n'))
        with self.assertRaises(manifest.ManifestError):
            manifest.load(self.write('[[program]]\nname = "a"\nbuild = {}\nmachines = ["plus"]\n'))

    def test_select_and_shards(self):
        path = self.write('[defaults]\nmachines = ["q800"]\n' + "".join(
            f'[[program]]\nname = "p{i}"\nbuild = {{ crate = "x" }}\n' + ('udp = [7007]\ntags = ["net"]\n' if i == 0 else "")
            for i in range(7)))
        rows = manifest.expand(manifest.load(path))
        self.assertEqual(len(manifest.select(rows, exclude_tags=["net"])), 6)
        shards = [manifest.select(rows, shard=(i, 3)) for i in (1, 2, 3)]
        self.assertEqual(sorted(r.id for s in shards for r in s), sorted(r.id for r in rows))
        self.assertIn("p0/q800", [r.id for r in shards[0]])     # UDP rows stay in shard 1

    def test_repository_manifests_load(self):
        for path in (ROOT / "smoke/suite.toml",):
            rows = manifest.expand(manifest.load(path))
            self.assertTrue(rows)
            for r in rows:
                for pattern in r.fields.get("expect", []) + r.fields.get("result_expect", []):
                    __import__("re").compile(pattern)


class Specs(unittest.TestCase):
    def test_udp_rows_get_networking(self):
        from macrun.suite import spec_for
        row = manifest.Row("n/os9-ppc", "n", "os9-ppc", "ppc", {"udp": [7007], "judge": "quit"}, {})
        spec = spec_for(row, Path("x.bin"), Path("."))
        self.assertTrue(spec.net)
        self.assertEqual(spec.udp, [7007])
        self.assertEqual(spec.expect_status, 0)


class Judges(unittest.TestCase):
    def spec(self, **kw):
        return Spec(name="t", program=Path("x"), machine="q800", **kw)

    def test_status_and_regex(self):
        s = self.spec(expect=[r"^std-libc threads: (\d+)/\1 ok$"])
        self.assertEqual(agent_verdict(s, 0, "std-libc threads: 9/9 ok\n", "")[0], "PASS")
        self.assertEqual(agent_verdict(s, 0, "std-libc threads: 8/9 ok\n", "")[0], "FAIL")
        self.assertEqual(agent_verdict(s, 1, "std-libc threads: 9/9 ok\n", "")[0], "FAIL")

    def test_panic_rejected_by_default(self):
        s = self.spec()
        self.assertEqual(agent_verdict(s, 0, "", "thread 'main' panicked at x")[0], "FAIL")
        self.assertEqual(agent_verdict(self.spec(reject=[]), 0, "", "panicked at x")[0], "PASS")

    def test_nonzero_and_any(self):
        self.assertEqual(agent_verdict(self.spec(expect_status="nonzero", reject=[]), 1, "", "")[0], "PASS")
        self.assertEqual(agent_verdict(self.spec(expect_status="nonzero"), 0, "", "")[0], "FAIL")
        self.assertEqual(agent_verdict(self.spec(expect_status=None), 77, "", "")[0], "PASS")

    def test_stderr(self):
        s = self.spec(expect_status=134, expect_stderr=["std-libc panic 42"], reject=[])
        self.assertEqual(agent_verdict(s, 134, "", "panicked at main.rs\nstd-libc panic 42\n")[0], "PASS")


class Disks(unittest.TestCase):
    def test_manifest_js_and_json(self):
        js = "var e=`System 7.5.3 (Run) HD`,t=600000,n=`aa.bb.cc`.split(`.`),r=262144,i={name:e,totalSize:t,chunks:n,chunkSize:r};export{i as default};"
        self.assertEqual(assets.parse_manifest(js), ("System 7.5.3 (Run) HD", 600000, ["aa", "bb", "cc"], 262144))
        text = json.dumps({"name": "d", "totalSize": 10, "chunks": ["x"], "chunkSize": 262144})
        self.assertEqual(assets.parse_manifest(text), ("d", 10, ["x"], 262144))
        with self.assertRaises(assets.AssetError):
            assets.parse_manifest("var e=`d`,t=600000,n=`aa`.split(`.`),r=262144,i={name:e,totalSize:t,chunks:n,chunkSize:r}")

    def test_assemble_checks_chunks(self):
        site = Path(tempfile.mkdtemp())
        (site / "Disk").mkdir()
        size = 16
        parts = [b"A" * 16, b"B" * 16, b"C" * 5]
        names = []
        for data in parts:
            name = assets.chunk_name(data)
            (site / "Disk" / f"{name}.chunk").write_bytes(data)
            names.append(name)
        out = site / "d.dsk"
        assets.assemble(assets.Source(root=site), names, size, 37, out)
        self.assertEqual(out.read_bytes(), b"".join(parts))
        (site / "Disk" / f"{names[1]}.chunk").write_bytes(b"X" * 16)
        with self.assertRaises(assets.AssetError):
            assets.assemble(assets.Source(root=site), names, size, 37, site / "e.dsk")

    def test_partition_map(self):
        folder = Path(tempfile.mkdtemp())
        out = folder / "p.img"
        start = disk.write_partitioned(out, 100, None, lambda h: h.write(b"BD" + bytes(510)), status=0x4000037F)
        entries = disk.read_partition_map(out)
        self.assertEqual([e[1] for e in entries], ["Apple_partition_map", "Apple_HFS"])
        hfs = entries[-1]
        self.assertEqual((hfs[3], hfs[4], hfs[5]), (start, 100, 0x4000037F))
        raw = out.read_bytes()
        self.assertEqual(raw[:2], b"ER")
        self.assertEqual(struct.unpack(">I", raw[512 * 2 + 88:512 * 2 + 92])[0], 0x4000037F)
        self.assertEqual(raw[512 * start:512 * start + 2], b"BD")
        self.assertEqual(disk.hfs_partition_number(out), 1)


class Inputs(unittest.TestCase):
    def test_text_keys(self):
        self.assertEqual(text_keys("aB1\r"), [["a"], ["shift", "b"], ["1"], ["ret"]])
        with self.assertRaises(QemuError):
            text_keys("\u00e9")


class Net(unittest.TestCase):
    def test_netdev_forwards_each_tcp_service(self):
        option = nethost.netdev_option("python3", "/tmp/r.jsonl")
        for port in nethost.TCP_SERVICES:
            self.assertIn(f"guestfwd=tcp:10.0.2.2:{port}-cmd:", option)
        self.assertIn("restrict=on", option)
        self.assertIn("host=10.0.2.254", option)

    def test_expect(self):
        records = [{"proto": "tcp", "port": 47652, "bytes_in": 8}, {"proto": "udp", "port": 9000, "bytes_in": 0}]
        self.assertEqual(nethost.check_expect(records, ["tcp:47652"]), [])
        self.assertEqual(len(nethost.check_expect(records, ["udp:9000", "tcp:7007"])), 2)


class Reports(unittest.TestCase):
    def test_junit_and_markdown(self):
        results = [Result("a", "q800", "PASS", wall=10.0), Result("b", "q800", "FAIL", "exit status 1", wall=11.0),
                   Result("c", "q800", "FAIL", "late", wall=12.0, allowed=True)]
        folder = Path(tempfile.mkdtemp())
        report.write_junit(results, folder / "j.xml", "smoke")
        text = (folder / "j.xml").read_text()
        self.assertIn('tests="3"', text)
        self.assertIn("exit status 1", text)
        md = report.markdown(results, "smoke")
        self.assertIn("FAIL", md)
        self.assertIn("a", md)


if __name__ == "__main__":
    unittest.main()
