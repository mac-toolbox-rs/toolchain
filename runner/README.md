# mac-run: smoke tests in QEMU

`mac-run` builds classic Mac OS programs, starts them in QEMU with no one at the keyboard, and
judges each run: the exit status and output that reach the host through the host agent
(`agent/`, shipped as `share/classic-mac/agent.bin`), or the program's return to the Finder, or a
text it leaves in RAM. It runs two manifests: `smoke/suite.toml` here (the standard library and
runtime programs in `smoke/programs/`) and `smoke/examples.toml` in mac-toolbox-rs (every
example). CI runs it through `.github/workflows/smoke-run.yml`; `scripts/smoke.sh` runs it locally.

It needs Python 3.11 or later (standard library only), QEMU (`qemu-system-m68k`, `qemu-system-ppc`,
and `qemu-img` for the local Mac OS 9 disk) and hfsutils (`hmount`, `hcopy`, `hformat`).
The tests are in `tests/`: `python3 -m unittest discover runner/tests`.

## Machines

| Machine | QEMU | System | Code | Where |
|---|---|---|---|---|
| `q800` | `qemu-system-m68k -M q800`, 128 MB | System 7.5.3 (with the 7.5 Update, Thread Manager, Open Transport 1.1), the hosted "System 7.5.3 (Run) HD", on the hosted Quadra 650 ROM | 68k | CI and locally |
| `os9-ppc` | `qemu-system-ppc -M mac99,via=pmu`, 256 MB | Mac OS 9.2.1 | PowerPC | locally (the library's install CD); CI once an image is hosted |
| `os9-68k` | the same | Mac OS 9.2.1 | 68k (the emulator in the ROM) | the same |

The q800's disk is assembled from the emulator site's Infinite Mac chunks, checked against
`assets.lock.json`, and wrapped in an Apple partition map with the Apple SCSI 4.3 driver of
Infinite Mac's "Device Image Header (Apple SCSI 4.3 Driver).hda" (public in mihaip/infinite-mac).
Each run boots a copy-on-write clone: the program goes into `System Folder:Startup Items`, the
agent into `System Folder:Extensions`. The Finder is up in about 8 s and a program runs at about
10 s; an agent run takes 10 to 15 s of wall time.

On Mac OS 9 the program starts from the CD's Startup Items (a copy of the CD image) and writes to
a second disk, the 32 MB HFS volume `std-test` (with the ATA drivers of the library's Mac OS 9
disk), which the runner reads back. A run takes 19 to 25 s.

Networking: rows with `net = true` get QEMU user networking where the guest reaches only the
runner's servers, at 10.0.2.2 (`guestfwd`: each connection starts `nethost.py serve` with the
connection on its standard input and output, so no host port is used and runs in parallel do not
collide): 47652 a greeting line and an echo, 7007 an echo, 8080 an HTTP echo, 8081 a line REPL.
Rows with `udp = [PORT]` bind that port on the host's loopback instead (UDP and TCP), for the run;
`--host-ports` says which ports a run may take (default 7007,9000; `scripts/smoke.sh` adds 47652).
A row that needs a port left out is skipped, and `mac-run suite` then exits 3 (`--allow-skip`
accepts it), so a run that left out the network rows is not taken for a pass.

Network rows are Mac OS 9 only. On the q800's Run disk Open Transport sends nothing: measured
2026-12-20 with a packet capture of the q800's netdev (QEMU's `filter-dump`) through a boot and runs
of http_simple, tcp_client and std_demo's std::net check, the capture held no frame at all (no DHCP,
no ARP), and std::net's connect failed with ENOBUFS ("No buffer space available", os error 105).
Most likely the Run disk's TCP/IP is not set up for the built-in Ethernet (the disk was made for
Infinite Mac's Basilisk II); fixing it means changing the hosted disk.

## Commands

```
mac-run assets fetch|lock         fetch the hosted ROM and disks (or check a local checkout of the site)
mac-run machines                  what each machine needs, and whether it is there
mac-run run PROGRAM.bin [...]     run one program and judge it
mac-run build MANIFEST --toolchain +NAME|DIR|live --out DIR
mac-run suite MANIFEST --programs DIR [--machines ...] [--shard I/N] [--jobs N] --out DIR
mac-run PROGRAM [ARGS...]         the cargo runner: run the program on a Mac, with its console here
```

Common options: `--emulator-dir` (a local checkout of the emulator site, in place of the web; the
default when `$CLASSIC_MAC_PROJECTS/mac-toolbox-rs-emulator` exists; from the web the files come
from the site's repository at the commit `assets.lock.json` names,
`https://raw.githubusercontent.com/mac-toolbox-rs/emulator/COMMIT/`, which never changes, and then
from `--site https://mac-toolbox-rs.github.io/emulator/`, which serves only its newest build), `--library` (the classic-mac library, for
the Mac OS 9.2.1 CD), `--os9 cd|hosted|image:PATH`, `--agent`, `--cache` (default
`~/.cache/mac-run`), `--work` (keep its path short: QEMU's socket paths must stay under 104
bytes), `--nice`, `--time-scale` (multiplies every time limit, for slow machines),
`--screenshots`, `--keep-disk`.

`mac-run build` builds each program once per CPU its rows need, into `OUT/<name>[-variant]-<cpu>.bin`,
and copies the toolchain's `agent.bin` beside them. Toolchains: `+NAME` (an installed rustup
toolchain: std comes prebuilt), a toolchain folder, or `live[:PROJECTS]` (the development trees:
rust-lang-rust's stage 1 with `-Zbuild-std`, mac-toolbox-rs's linker wrappers, clang-retro's SDK).

`mac-run suite` writes `results.json`, `--junit`, `summary.md` (and appends it to `--markdown`,
such as `$GITHUB_STEP_SUMMARY`) and one folder per run under `runs/` (`log.txt`, `stdout.txt`,
`stderr.txt`, the QEMU command line, and a screenshot when the run did not pass). Its exit status
is 1 when a row failed (rows with `allow_failure` do not count), 2 when only the infrastructure
failed, 3 when every row that ran passed but rows were skipped for a host port (`--allow-skip`: 0).
SIGINT, SIGTERM and SIGHUP end the running QEMUs with mac-run. A failed build prints the last
lines of its log (`OUT/build-logs/`).

## Verdicts

| Verdict | Meaning | Retried |
|---|---|---|
| PASS | the judge's conditions held | |
| FAIL | the program ran and did not meet them (status, output, system error, result file) | once, if `flaky` |
| TIMEOUT | the program started and did not end in `timeout` seconds | |
| NOSTART | the system came up but the program did not start in `start_timeout` | once |
| INFRA | QEMU did not start or the system did not boot | twice |
| SKIP | the row cannot run here (no Mac OS 9 image, a host port not allowed, `skip`) | |

A row that passes on a retry after a FAIL or NOSTART is reported as flaky ("PASS (flaky)", `~`
in the console), whether or not it has `flaky`: a program that died at once and then ran is a lead.
A row with `allow_failure` that passes is reported as "PASS (expected to fail)" (`!`), so that an
`allow_failure` that is no longer needed is seen (and removed: until then the row's regressions
cannot fail the run).

## Judges

- `agent` (default for std programs): the agent's frames bring stdout, stderr and the exit status;
  stdin comes from `stdin`. PASS when the status is `expect_status` (a number, `nonzero` or `any`;
  default 0), every `expect` regex matches stdout (multi-line mode), every `expect_stderr` matches
  stderr, and no `reject` regex matches either (default `panicked at` when the expected status is 0).
  With a `marker`, that text must also turn up in RAM while the program runs (quiet's leaked one).
- `quit` (programs without std, which do not talk to the agent): watches `CurApName` and
  `DSErrCode` in low memory. PASS when the program's name appears after the Finder, the Finder
  comes back (the name unseen for 2 s, times `--time-scale`) with `DSErrCode` 0, every `input`
  step was sent while the program still ran (one that ends before its Command-Q did not run its
  event loop), and guest RAM holds no Process Manager alert "The application "X" has unexpectedly
  quit, because an error of type N occurred" (System 7.5.3 and Mac OS 9 PowerPC show it after a
  system error and leave `DSErrCode` 0; the alert's templates, always in RAM, do not count).
  FAIL on a system error, that alert, or a panic: mac-toolbox-rs programs built with
  `MAC_TOOLBOX_SMOKE` set (smoke/examples.toml's `[workspace] env`) store 32343 in `DSErrCode` in
  their panic handler (without it a panic looks like a clean quit); `expect_panic = true` rows
  must end that way. A program that dies as it starts is found by its alert within about 10 s.
- `marker`: a text the program builds at run time, searched for in the guest's RAM (for programs
  that must run without the agent, such as the console window). The runner refuses a marker
  that occurs in the program's file.

With a `result_file`, the runner reads that file back from the disk after the run (Startup Items
or the disk's root on the q800, the `std-test` volume on Mac OS 9) and checks `result_expect`.

## Manifests

TOML, one `[[program]]` per program, expanded into one row per machine (`name[-variant]/machine`).

| Field | Meaning |
|---|---|
| `name`, `variant` | the row's name; the built file is `<name>[-variant]-<cpu>.bin` |
| `build` | `{ crate = "path" [, bin] [, features] [, env] }` (a crate of its own), `{ package, example [, features] [, env] }` (an example of the manifest's workspace, `[workspace] root`), `{ cmd, output [, std] }` (a shell command; `{cargo} {target} {offline} {std_flags} {target_dir}` are filled in), or `{ same = "name" }` (another row's file) |
| `machines` | `q800`, `os9-ppc`, `os9-68k` |
| `judge` | `agent`, `quit` or `marker` |
| `expect`, `expect_stderr`, `reject`, `expect_status` | the agent judge's conditions |
| `stdin` | text the program reads |
| `input` | `[{ at = S, keys = "meta_l+q" \| text = "ping\r" \| click = true [, every = S] [, after = 'regex'] }]`: QMP key presses (qcodes joined by `+`, several presses by `,`), typed text or a mouse click, `at` seconds after the program starts or after its stdout matched `after` |
| `marker` | the marker judge's text (with the agent judge: a text that must also turn up in RAM) |
| `expect_panic` | quit judge: the program must end in its panic handler (DSErrCode 32343, a `MAC_TOOLBOX_SMOKE` build) |
| `result_file`, `result_expect` | a file read back after the run |
| `agent` | load the agent (default: with the agent judge only; programs that use the modem port need it off) |
| `net`, `udp`, `net_expect` | the host servers; `net_expect = ["tcp:47652"]`: the host must have seen data there |
| `data_files` | `[["local", "Mac:path"]]` copied onto the disk first |
| `timeout`, `start_timeout`, `boot_timeout`, `settle` | seconds |
| `panic`, `lto_68k` | build options: `panic = "unwind"` (needs `-Zbuild-std`, so only with the live trees), LTO for 68k builds |
| `allow_failure`, `flaky`, `tags`, `skip`, `note` | reporting; `--exclude-tags local-only,net` is what CI runs |
| `[program.on.<machine>]` | any of these fields for one machine only |

`[workspace]`: `root` (the cargo workspace of `{ package, example }` builds, relative to the
manifest) and `env` (variables for every build, such as `MAC_TOOLBOX_SMOKE`).

## Mac OS 9 in CI

No Mac OS 9 image is hosted yet, so CI runs the q800 only; the os9 rows run locally from the
library's Mac OS 9.2.1 CD. To run them in CI, host an image as Infinite Mac chunks beside the Run
disks, add it to `assets.lock.json` as `disks.os9` (`mac-run assets lock`), and set the repository
variable `SMOKE_OS9=hosted` (here and in mac-toolbox-rs). The image must be:

- an **installed** Mac OS 9.2.x (9.2.1 preferred, the local CD's version): a copy of the CD's
  System Folder refuses to run ("only functions on the original media");
- an Apple partition map with the `Apple_Driver_ATA` partitions of a Mac OS 9 disk, and one
  `Apple_HFS` partition with status 0x4000037F, formatted **HFS (Mac OS Standard), not HFS+**, so
  that hfsutils can add the program and read results back;
- a blessed System Folder with its `Mac OS ROM` file; it boots `qemu-system-ppc -M mac99,via=pmu`
  as `media=disk`, `-boot c`;
- Open Transport with TCP/IP on DHCP (the built-in Ethernet, sungem), the Multiprocessing library
  of the base install, nothing in Startup Items, File Sharing off, applications and extras removed
  and free space zeroed: a 150 to 200 MiB disk of about 60 to 90 MiB of chunks.

`--os9 image:PATH` tests such an image locally before it is published.
