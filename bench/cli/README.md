# CLI command bench

The measurement that starts the "whole Erden CLI in Rust" speed work. It times the real entry points command by
command, and it breaks one `erden check --offline --json` into the phases that a Rust front binary would remove or keep.
The first such front, native-cli/, is measured in [The native front](#the-native-front) below, and `diff.mjs` checks
that it answers as the Node.js CLI does.

**Finding outside the speed question:** local `erden query` fails in the release single executable. This was seen with
`query --file` in the locally built linux-x64 tree and in the published 0.3.0 linux-x64 archive, and with
`query --questions` in the local tree. The other archives (musl, macOS, Windows) were not run. The cause does not
depend on the platform, so they very likely fail too. The local query worker is started as
`process.execPath --permission --allow-fs-read=… --eval …` (packages/ontology/src/release-query/engine.ts). In a single
executable, `process.execPath` is the CLI itself, which reads `--permission` as an unknown command, so the query ends
with `LOCAL_QUERY_ENGINE_UNAVAILABLE` (exit 3). `bin/erden --permission --eval 1` prints the CLI's usage error. The
`query`/`sea` rows below are recorded as crashes. Neither the archive smoke test (release/lib/smoke.mjs) nor
scripts/test-cli-archive.mjs runs a local query, which is how this shipped.

## Method

- **Targets.** `source` is `node apps/cli/dist/bin.js` (Node 26.15.1, the workspace build). `sea` is the release single
  executable `bin/erden`, built locally the way release builds it:
  `node release/build-cli-archive.mjs --tree <dir> --node-executable <nvm's node 26.15.1> --reasoner … --shacl …`
  (linux-x64 only, one build, so no reproducibility comparison and no tarball). The engines are the pinned binaries
  (digests match `reasoner/linux-x64-gnu/metadata.json` and `shacl/linux-x64-gnu/metadata.json`). The SEA comes from
  commit c4a5052 (PR #79's head), which has the same CLI code as the measuring commit. On this host the build needed
  `umask 022`: the archive smoke test refuses the demo manifest at mode 0664.
- **Fixture.** `bench/latency/fixtures/pass` is copied to a fresh temp directory for each command and target, with
  canonical modes (0644 files). The command runs with the project as its working directory and a clean environment:
  `PATH`, fresh `HOME`/`XDG_*`/`TMPDIR`, `DO_NOT_TRACK=1`, telemetry and update notices off.
- **Runs.** `node bench/cli/run.mjs --n 30 --sea <tree>/bin/erden --record`. Each series has 2 discarded warmups,
  then 30 timed runs, each in a fresh process. The timer is `bench/latency/time-cmd.c`: wall time from fork to wait4;
  CPU as user + system of the whole process tree; peak RSS as the greater of `ru_maxrss` and the run's cgroup
  `memory.peak`. Every run must exit with the expected code and print the expected output. `check-native-on` must leave
  the native gate's state and no legacy entailment cache, so a silent fallback fails the run.
- **Commands.** `status` is `erden store status`; the CLI has no top-level `status`. `path` is timed to its refusal:
  the fixture has no dependencies, so after `install --offline`, `path @example/latency-gate-pass` exits 3 with
  `PROJECT_PATH_LAYER_NOT_FOUND`, after it has read and authenticated the manifest, lock and install. `query` is
  `query --file question.rq`. `completions` is `completions bash`.
- **Native gate.** The `nativeGate` flag is on by default from Erden 0.4.0, so `check-native-off` sets
  `ERDEN_FUTURE_FLAGS=nativeGate=false`. `check-native-on` sets `ERDEN_FUTURE_FLAGS=nativeGate` and `ERDEN_NATIVE_GATE` to
  `native-gate/target/release/erden-gate` (`cargo +1.98.0 build --release`). The archive tree does not ship
  `erden-gate`. The `sea` flag-on row works only because of that variable; an installed single executable with the
  flag on falls back to the full check.
- **Hosts.** "rog" is an idle 8-core laptop (load about 1). The build tree and the SEA tree were copied there with
  rsync. "host" is the 32-core build machine, shared with other sessions' gates (load 8 to 12 during the run). Timed
  runs were not `nice`d, because that would inflate them under contention. Builds were `nice -n 19`. The build host
  gives each run a cgroup, so its CPU and RSS cover the whole process tree (RSS is the cgroup's `memory.peak`). rog has
  no delegated cgroup, so its RSS is the largest single process (`ru_maxrss`), and RSS does not compare across hosts.
  CPU does, because wait4 includes the children the CLI reaped.

## Per-command latency

Each cell is p50 wall / p95 wall / p50 CPU (ms) / p50 peak RSS (MiB), N = 30. The raw rows are in `results.tsv`.

| command                  | source, rog            | sea, rog              | source, host           | sea, host             |
| ------------------------ | ---------------------- | --------------------- | ---------------------- | --------------------- |
| `--version`              | 559 / 602 / 704 / 126  | 177 / 190 / 217 / 93  | 605 / 682 / 783 / 127  | 211 / 252 / 249 / 81  |
| `help`                   | 497 / 546 / 622 / 126  | 174 / 199 / 213 / 86  | 592 / 666 / 759 / 127  | 217 / 277 / 256 / 81  |
| `check --offline --json` | 822 / 928 / 1036 / 157 | 469 / 546 / 607 / 122 | 843 / 885 / 1149 / 157 | 467 / 529 / 629 / 118 |
| same, `nativeGate` on    | 700 / 818 / 863 / 143  | 325 / 348 / 426 / 107 | 717 / 795 / 885 / 143  | 353 / 388 / 460 / 102 |
| `query --file …`         | 695 / 805 / 862 / 157  | crash (see above)     | 777 / 859 / 996 / 159  | crash                 |
| `store status`           | 533 / 602 / 666 / 126  | 185 / 204 / 226 / 86  | 584 / 637 / 751 / 127  | 218 / 245 / 261 / 82  |
| `lint`                   | 572 / 634 / 715 / 127  | 203 / 223 / 247 / 88  | 661 / 853 / 838 / 127  | 267 / 322 / 313 / 83  |
| `path` (refusal)         | 580 / 687 / 713 / 130  | 264 / 296 / 323 / 93  | 674 / 966 / 857 / 130  | 311 / 330 / 419 / 88  |
| `doctor`                 | 670 / 792 / 800 / 140  | 318 / 347 / 398 / 102 | 705 / 822 / 883 / 140  | 318 / 345 / 416 / 96  |
| `completions bash`       | 519 / 586 / 647 / 126  | 179 / 206 / 217 / 86  | 589 / 796 / 757 / 126  | 216 / 240 / 253 / 81  |

Bare `node -e 0` on rog: p50 34.4 ms, p95 44.7 ms (N = 30). Even `--version` and `completions` cost the single
executable about 175 ms, five times a bare Node.js start. The bundle evaluates the whole CLI before it looks at its
arguments.

## Where `erden check --offline --json` goes

`node bench/cli/phases.mjs --n 10 --prof 5 --floor 30 --sea <tree>/bin/erden`, on rog. The CLI runs with
`NODE_OPTIONS=--require=bench/cli/phase-hooks.cjs`. That preload wraps a few built-ins to stamp a timeline: the
preload itself, the CLI body's first statement, reads of engine binaries, sha256 time, each child process from spawn
to close, the first stdout write, and the `exit` event. A single executable ignores `--import` but honors `--require`.
The stamps cut each run into consecutive segments. Each cell is the mean over 10 runs, so a column adds up to its
total. The last row is the timer's wall minus the exit stamp. Unhooked runs, interleaved, had means within 3% of the
hooked ones (source off 865.5 vs 848.5, source on 625.9 vs 622.4, sea off 461.7 vs 473.2, sea on 294.9 vs 297.6 ms).

| phase (ms, mean of 10)                                                                                       | source off | source on |   sea off |    sea on |
| ------------------------------------------------------------------------------------------------------------ | ---------: | --------: | --------: | --------: |
| 1. Process start to Node.js ready (bootstrap; `node -e 0` with the preload: 35.5)                            |       31.7 |      32.9 |      30.9 |      32.8 |
| 2. Module loading and evaluation (preload to bin.ts / sea.ts body)                                           |      503.4 |     455.9 |     139.4 |     131.5 |
| 3. CLI start to the first engine resolution (mostly `process.report.getReport()` for libc detection)         |       10.3 |      11.2 |       8.7 |      10.5 |
| 4. Reasoner resolution: read + sha256 of the 2 MiB binary, fixture checks                                    |        6.6 |       6.2 |       6.2 |       6.2 |
| 5. Reasoner known-answer self-test (a `spawnSync` of the reasoner)                                           |       16.5 |      15.9 |      16.0 |      16.0 |
| 6. Project-state inspection and source parsing (manifest, `erden.lock` YAML, dependency state, Turtle)       |       46.8 |      32.5 |      51.3 |      38.6 |
| 7. Reasoner resolved again (read + sha256), request built (normalize, partition)                             |       15.4 |       8.7 |      15.0 |       8.6 |
| 8. Reasoner process                                                                                          |       20.5 |         – |      19.8 |         – |
| 9. Inferences materialized and cached, then SHACL resolution starts                                          |       16.9 |         – |      15.6 |         – |
| 10. SHACL engine resolution: read + sha256 of the 11.2 MiB binary, request encoding                          |       34.8 |      31.4 |      34.9 |      31.3 |
| 11. Engine process: `erden-shacl` (off), `erden-gate` (on)                                                   |       69.1 |       6.4 |      66.9 |       6.0 |
| 12. Off: competency questions (Oxigraph module + WebAssembly 37 to 43, query) and the report. On: the report |       52.4 |       4.2 |      54.1 |       4.1 |
| 13. First stdout write to the `exit` event                                                                   |        6.2 |       0.7 |       0.2 |       0.4 |
| 14. `exit` event to wait4 (exec before Node's time origin, and teardown; `node -e 0`: 7.0)                   |       17.8 |      16.4 |      14.1 |      11.5 |
| **total**                                                                                                    |  **848.5** | **622.4** | **473.2** | **297.6** |

From the same runs:

- **Engine integrity work on every check.** 15.2 MiB is hashed on each run: the reasoner twice and `erden-shacl` once.
  `erden-shacl` is hashed even with the flag on, when `erden-gate` does the validation. On rog, sha256 takes 36 to
  38 ms (9 ms on the host, whose CPU hashes faster) and the reads 7 ms. Libc detection calls
  `process.report.getReport()` (reasoner/distribution/src/index.js:161, shacl/distribution/src/index.js:132) three
  times per check, uncached. In the profiled runs, the first call costs 8 to 15 ms and each later call about 3 ms.
  The known-answer self-test spawns the reasoner on every check (16 ms).
- **Inside module loading (source).** A profile of one run on the host attributes 444 of 606 ms to Node's ESM
  resolution, compilation and linking of the workspace's `dist/` files. Evaluation of `effect` takes 51 ms, `yaml`
  22 ms, `semver` 12 ms and `readable-stream` 12 ms. The single executable avoids most of this with one bundle and a V8
  code cache: 33 ms of compilation, against 209 to 230 ms from source. The source target also runs without
  `NODE_COMPILE_CACHE`, which the clean environment does not pass. It still evaluates the whole bundle eagerly
  (131 to 139 ms).
- **Inside phase 6 (source, host profile, 58 ms window).** `yaml` (the lock) 11 ms, the resolver 8.5 ms, project
  dependency state 7 ms, `effect` 5.5 ms, `n3` 5 ms, lock and manifest contracts 7 ms.

The columns for `getReport`, garbage collection, Oxigraph and compilation per segment are in the script's output. They
come from the 5 `--cpu-prof` runs (250 µs samples), which are 16 to 29% slower than unprofiled runs.

## What a Rust front binary removes

For the single executable with the native gate on (297.6 ms on rog), against the 6 ms the gate itself takes:

1. **Node.js itself: phases 1, 2, 13 and 14, about 176 ms (59%).** That is bootstrap (33), bundle evaluation (132)
   and teardown (12). A Rust executable starts in about 1 ms. For `--version`, `help`, `completions` and
   `store status`, this is nearly the whole 175 to 220 ms.
2. **Engine resolution and integrity checks on every run: phases 3, 4, 5, 7 and 10, about 73 ms (24%).** That
   is libc detection through a full process report, three reads and sha256 of 15 MiB of engine binaries, and a
   known-answer spawn. A front binary that links the engines (as `erden-gate` already links `erden_reasoner` and
   `erden_shacl`) has no engine files to find, hash or self-test at run time. Its own integrity is the installer's
   digest check. With the flag off, this phase also covers the two engine processes' JSON transport.
3. **JavaScript project-state inspection and glue: phases 6 and 12, about 43 ms (14%).** That is the manifest, the
   lock YAML, dependency state and the Turtle parse, done in JS before the gate starts.
   With the flag off, Oxigraph's WebAssembly load for the competency questions (about 40 ms) and the report
   round-trip are also removed.

## What stays

- The gate's own work. Timed directly on rog with the argv the CLI passes (`erden-gate check <root> --offline --json
--reasoner … --shacl …`, time-cmd, N = 30, a one-off not kept in this directory), a warm tier-1 stamp hit has p50
  1.49 ms, p95 1.74 ms, 1.41 ms CPU and 4.1 MiB RSS. The first run on fresh state took 193 ms. The 6 ms in phase 11
  includes Node's spawn and pipes. bench/latency/results.tsv has build-host figures for later gate commits on the
  autoresearch branch: tier-1 about 1.2 ms, a tier-3 literal edit about 21 ms, cold about 76 ms. A cold or edited
  project still pays for reasoning and validation, which are already Rust.
- The reads and stats of the project's files, writing the report to stdout, and exec of one binary.
- The contract surface the TypeScript CLI owns today: manifest and lock formats, error envelopes and recovery text,
  exit codes, telemetry and update notices. These have to be ported, not removed. The registry commands (`install`,
  `publish`, `login`, `query <id>@<version>`) are network-bound, so a faster front binary changes little for them.
- The floor for a Rust front binary running a warm `check` on this fixture is roughly the gate's own 1.5 ms, plus
  whatever the front end does before it (the CLI's contract checks of manifest and lock). Today's figure is 297.6 ms.
  After an edit, the gate's tier-3 time of about 21 ms dominates.

## Caveats

- This is one fixture, and a small one. The fixed costs dominate it, which is the point for a hook gate, but the
  shares change on large ontologies.
- The phase hooks wrap `child_process`, `fs.readFileSync`, `crypto` Hash and `process.stdout.write`. Their overhead is
  within run-to-run noise (see the unhooked means above). Phase 2's end is the first `performance.now()` (bin.ts) or
  `isSea()` call (sea.ts); a module that called one of these during evaluation would move that boundary. The timeline
  had the same event sequence in every run, which the script checks.
- The rog and host numbers differ per phase: rog hashes and runs `erden-shacl` slower, while the host is under load.
  Compare like with like (same host, same column).
- Not measured: cold starts (empty page cache), the musl, macOS and Windows archives, and a published single
  executable with the flag on. 0.3.0 has no native gate. The published 0.3.0 archive was used only to confirm the
  query crash.

## The native front

native-cli/ builds `erden`, a Rust front that answers `--version`, `help` and the native check (`check --json` with
the `nativeGate` flag on, `check-native --json`) itself and runs the Node.js CLI for everything else. It was measured on
rog, N = 30, in a release tree: the single executable's tree with the front as `bin/erden` and the single executable
moved to `lib/erden-node`. That is the layout the front treats as a release install. The `source` and `sea` columns are
from c1a0b2b; the front columns are from 6d589b2 (the recorded engine verification). The load is in `results.tsv`, 0.3
to 1.6.

| command                  | source, rog            | sea, rog              | front, rog            | front, telemetry on   |
| ------------------------ | ---------------------- | --------------------- | --------------------- | --------------------- |
| `--version`              | 508 / 518 / 630 / 126  | 170 / 181 / 207 / 85  | 1.2 / 1.3 / 1.1 / 3.3 | 1.4 / 1.7 / 1.3 / 3.7 |
| `help`                   | 507 / 514 / 629 / 127  | 172 / 181 / 209 / 85  | 1.4 / 1.5 / 1.3 / 3.1 | 1.5 / 1.9 / 1.4 / 3.7 |
| `check`, `nativeGate` on | 632 / 643 / 759 / 144  | 296 / 303 / 383 / 105 | 1.9 / 2.1 / 2.1 / 4.4 | 2.0 / 2.2 / 2.3 / 4.6 |
| `check`, flag off        | 797 / 810 / 1020 / 157 | 449 / 461 / 579 / 121 | 451 / 469 / 582 / 119 | not run               |

- **The engine digests were the check's time on rog, and now run once.** The front verifies both pinned engine
  binaries (the Node.js CLI hashes the reasoner twice on every check): 13.8 MB, `erden-shacl` alone 11.7 MB. rog's
  i7-7700HQ has no SHA extensions, so sha256 runs at about 230 MB/s, about 50 ms. The front hashes the two engines on
  two threads, beside the project inspection, with sha2's assembly backend (5 ms faster on rog than the portable one).
  It then records each binary's file identity (device, inode, size, mode, mtime and ctime to the nanosecond) and the
  pin it matched in the state directory (`engines/`), and a later run with the same identity and pin skips the hash
  (native-cli/src/engines.rs). The table's runs come after 2 warmups in the same state directory, so they are warm: no
  hash. A cold check, with the records removed before each run, has p50 54.0 ms, p95 55.0 ms and CPU 64.0 ms (rog,
  load 0.8, a one-off run not recorded in `results.tsv`), as before at c1a0b2b (53.5 ms, without records). On the
  build host, whose CPU has SHA extensions, the cold check had p50 29.4 ms at c1a0b2b (load 3.4, a one-off run).
- **Telemetry on** (a release install with telemetry enabled, its notice already shown, the endpoints on a closed port
  on this machine) adds about 0.1 to 0.4 ms: the state read, one queue append, and at most once a second a detached
  start of the single executable's background job, which runs beside the timed runs.
- **Flag off**, the front execs the single executable, at the same cost as the single executable alone.

`node bench/cli/diff.mjs` compares the front with the Node.js CLI on 89 cases: version and help spellings, native checks
(pass, fail, two failure codes, warm and cross-warm state, a subdirectory, an explicit directory or `--config`, the
flag on by default, a manifest that requires this release), the manifest's `futureFlags` (on, off, other flags only,
and each overridden by the environment; before CLI 0.4.0 both sides refuse such a manifest as `cli-too-old`, and the
cases expect the Node.js CLI), everything the front must leave to the Node.js CLI (flag off in the environment or the
manifest, or invalid, no cache directory, text mode, limit variables, `ERDEN_NATIVE_GATE` set, file modes,
residue, a stale or missing lock, a missing manifest, a symlinked path, manifests outside the front's allowlist, usage
errors), 16 session cases (first-run notice, `--json` runs before it that keep and send nothing, queued event and
background job, a check event naming the native path, each opt-out, debug, stored disable, a full queue, and the update notice and check on a terminal), and 4
cases of the front's engine verification records, each with the front's own copy of the engine packages after a first
run that recorded both engines: a warm run keeps both records (no hash), a touched binary and corrupt records are hashed
and recorded again, and a binary altered at the same size, its mtime set back, goes to the Node.js CLI. All 86 are
identical. The differences it leaves out on purpose are the two engine verification records: the erden-gate executable's
pin cache (`pins/` in the cache directory) and the front's records (`engines/` in the state directory, and the state
directory itself when it holds nothing else).

The cases live in `bench/cli/cases/<area>.mjs`, one file per command or area, found by name; their shared helpers are in
`bench/cli/helpers.mjs`, and `diff.mjs` is the harness. `--only <exact case name>` and `--area <file name without .mjs>`
are repeatable and select cases (both apply to the session cases too); `--list` prints the selected cases without
running them. A deliberate difference is allowed only when `bench/cli/divergences.md` lists its case (see that file).
native-cli/PORTING.md says how a port adds its cases.
