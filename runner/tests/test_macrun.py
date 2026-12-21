"""Unit tests of the runner's parts that need no emulator: `python3 -m unittest discover runner/tests`."""
import hashlib
import json
import os
import struct
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from macrun import agent, assets, disk, manifest, nethost, program, report  # noqa: E402
from macrun.qemu import QemuError, text_keys  # noqa: E402
from macrun import build, run, suite  # noqa: E402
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

    def test_expected_failure_that_passed_and_flaky(self):
        xpass = Result("x", "q800", "PASS", allowed=True)
        flaky = Result("f", "q800", "PASS", flaky=True, earlier=["NOSTART"])
        self.assertEqual(report.label(xpass), "PASS (expected to fail)")
        self.assertEqual(report.label(flaky), "PASS (flaky)")
        self.assertEqual(report.counts([xpass, flaky, Result("a", "q800", "FAIL", allowed=True)]),
                         {"PASS (expected to fail)": 1, "PASS": 1, "FAIL (allowed)": 1})
        md = report.markdown([Result("p", "q800", "PASS"), xpass], "t")
        self.assertLess(md.index("| x |"), md.index("| p |"))      # listed before the plain passes


class Alerts(unittest.TestCase):
    """The Process Manager's alert, as found in guest RAM (texts seen on the q800 and Mac OS 9)."""

    def find(self, raw):
        text = run.printable_around(raw, raw.index(b"unexpectedly"), 160)
        found = run.ALERT_SHOWN.search(text)
        return found.group(0) if found else None

    def test_shown_alerts(self):
        q800 = b"\x009@UThe application \xd2unknown\xd3 has unexpectedly quit, because an error of type 3 occurred.\x00"
        self.assertEqual(self.find(q800), "The application \u201cunknown\u201d has unexpectedly quit, because an "
                                          "error of type 3 occurred.")
        os9 = b"\x01\xa8The application \xd2x\xd3 has unexpectedly quit, because an error of type 32,343 occurred."
        self.assertTrue(run.SMOKE_ALERT.search(self.find(os9)))

    def test_templates_are_not_alerts(self):
        for raw in (b"/The application \xd2^2\xd3 has unexpectedly quit, ^1.",
                    b'The application "Finder" has unexpectedly quit.',
                    b"OffoThe application \xd2^1\xd3 has unexpectedly quit, possibly because the server"):
            self.assertIsNone(self.find(raw), raw)


class Assets(unittest.TestCase):
    def serve(self, folder):
        import functools
        import http.server
        import threading
        handler = functools.partial(http.server.SimpleHTTPRequestHandler, directory=str(folder))
        handler.log_message = lambda *a: None
        server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), handler)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        self.addCleanup(server.server_close)
        self.addCleanup(server.shutdown)
        return f"http://127.0.0.1:{server.server_address[1]}/"

    def test_pinned_commit_first_then_the_site(self):
        pinned, site = Path(tempfile.mkdtemp()), Path(tempfile.mkdtemp())
        (pinned / "Disk").mkdir()
        (site / "Disk").mkdir()
        (pinned / "Disk/a.chunk").write_bytes(b"old")        # the site was rebuilt: a changed file
        (site / "Disk/a.chunk").write_bytes(b"new")
        (site / "Disk/b.chunk").write_bytes(b"only on the site")
        source = assets.Source(url=self.serve(site), cache=tempfile.mkdtemp(), pinned=[self.serve(pinned)])
        self.assertEqual(source.path("Disk/a.chunk").read_bytes(), b"old")
        self.assertEqual(source.path("Disk/b.chunk").read_bytes(), b"only on the site")
        with self.assertRaises(assets.AssetError):
            source.path("Disk/c.chunk")

    def test_for_lock(self):
        lock = {"site": assets.SITE, "repository": "mac-toolbox-rs/emulator", "commit": "abc"}
        self.assertEqual(assets.Source.for_lock(assets.SITE, "/tmp/c", lock).pinned,
                         ["https://raw.githubusercontent.com/mac-toolbox-rs/emulator/abc/"])
        self.assertEqual(assets.Source.for_lock("http://127.0.0.1:1/", "/tmp/c", lock).pinned, [])
        self.assertTrue(assets.load_lock().get("commit"))


class Builds(unittest.TestCase):
    def test_workspace_env_and_crate_features(self):
        folder = Path(tempfile.mkdtemp())
        (folder / "m.toml").write_text(
            '[workspace]\nenv = { MAC_TOOLBOX_SMOKE = "1" }\n'
            '[[program]]\nname = "e"\nbuild = { package = "p", example = "e", env = { X = "2" } }\n'
            '[[program]]\nname = "c"\nbuild = { crate = "c", features = ["coop"] }\n')
        (folder / "c").mkdir()
        (folder / "c/Cargo.toml").write_text('[package]\nname = "c"\n')
        m = manifest.load(folder / "m.toml")
        tc = build.Toolchain("+x")
        jobs = {job[0]: job for job in build.plan(m, ["q800"])}
        cmd, _, env, _, _ = build.command_for(jobs["e"], m, tc, folder / "out", True)
        self.assertEqual((env["MAC_TOOLBOX_SMOKE"], env["X"]), ("1", "2"))
        cmd, _, env, _, _ = build.command_for(jobs["c"], m, tc, folder / "out", True)
        i = cmd.index("--features")
        self.assertEqual(cmd[i + 1], "coop")
        self.assertLess(i, cmd.index("--"))          # cargo's flags come before rustc's

    def test_variants_that_differ_in_env_alone_are_built_again(self):
        self.assertNotEqual(build.relink_flags(), build.relink_flags())

    def test_an_example_is_found_in_either_layout_of_the_target_folder(self):
        release = Path("/t/m68k-apple-macos/release")
        self.assertEqual(build.places(release / "examples/a-b.bin"),
                         [release / "examples/a-b.bin", release / "examples/a_b.bin",
                          release / "a-b.bin", release / "a_b.bin"])
        self.assertEqual(build.places(release / "hello.bin"), [release / "hello.bin"])


class FindBinary(unittest.TestCase):
    def setUp(self):
        self.release = Path(tempfile.mkdtemp()) / "release"
        (self.release / "examples").mkdir(parents=True)

    def write(self, name, when):
        path = self.release / name
        path.write_bytes(b"")
        os.utime(path, (when, when))
        return path

    def test_beside_the_program(self):
        hello = self.write("hello.bin", 1)
        self.assertEqual(program.find_binary(self.release / "hello"), hello)
        self.assertEqual(program.find_binary(self.release / "hello-0123456789abcdef"), hello)

    def test_an_example_in_either_layout_and_the_newest_of_both(self):
        new = self.write("handles.bin", 2)
        self.assertEqual(program.find_binary(self.release / "examples/handles"), new)
        self.write("examples/handles.bin", 1)
        self.assertEqual(program.find_binary(self.release / "examples/handles"), new)
        old = self.write("examples/handles.bin", 3)
        self.assertEqual(program.find_binary(self.release / "examples/handles"), old)

    def test_a_program_that_is_not_there(self):
        self.write("handles.bin", 1)
        gone = self.release / "handles2"
        self.assertEqual(program.find_binary(gone), gone)


class Suites(unittest.TestCase):
    def test_rows_skipped_for_a_host_port_make_exit_3(self):
        folder = Path(tempfile.mkdtemp())
        (folder / "m.toml").write_text('[[program]]\nname = "n"\nbuild = { crate = "n" }\nmachines = ["q800"]\n'
                                        'udp = [47652]\n')
        from macrun.cli import common

        def sessions(opts, wanted, work):
            return {m: object() for m in wanted}
        argv = [str(folder / "m.toml"), "--programs", str(folder), "--machines", "q800", "--out", str(folder / "o"),
                "--work", str(folder / "w")]
        self.assertEqual(suite.cmd_suite(argv, common, sessions, lambda a: folder / "w"), 3)
        self.assertEqual(suite.cmd_suite(argv + ["--allow-skip"], common, sessions, lambda a: folder / "w"), 0)
        self.assertEqual(json.loads((folder / "o/results.json").read_text())["results"][0]["verdict"], "SKIP")


if __name__ == "__main__":
    unittest.main()
