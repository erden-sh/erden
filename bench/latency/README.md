# Latency bench

Fixed yardstick for making the Erden CLI fast enough to run as a gate inside a hook on every agent turn (a Claude Code Stop hook, for example). This is the program for that work, in the sense of [autoresearch](https://github.com/karpathy/autoresearch): the harness, fixtures, and golden files stay fixed; experiments change the artifact and are scored by one run of this bench.

The warm-path target is **`gate_p50_ms` under 50**. The baseline on this machine is well above that. This commit does not try to get there. It only measures.

## What is scored

`erden check <project> --offline --json` is the gate. It is the existing fail-closed command a hook would run: exit 0 when the project passes, exit 1 on a semantic failure (SHACL violations or a competency question that misses its expectation), exit 2 on usage errors, exit 3 when the check cannot finish. `--offline` does not change the report; it is how a hook should invoke it so a missing network cannot change the run. `--json` makes the result one document on stdout. The human error envelope, when the check fails, goes to stderr.

No single command is only "SHACL plus a query". `erden check` is the one that does both and fails closed: it SHACL-validates the project and runs its competency questions (SPARQL, answered in Oxigraph). It also runs the reasoner, because that is what `erden check` does today. `erden query` answers SPARQL and does not validate shapes, so it is not the gate. The floor is `erden --version`, which still pays process start and the CLI's eager module load.

The pass fixture (`fixtures/pass`) is a small code graph: one module, an exported function that calls another function, two SHACL shapes (module path, function name), and one asserted competency question that expects one module. It exits 0. The fail fixture (`fixtures/fail`) is the same graph with `checkToken` missing `functionName`. The module shape still conforms, the function shape reports one violation, the question still expects one module, and the check exits 1. A fast wrong exit code is a failure of the bench.

Invoke the artifact directly. `den` is a shell shim, and the npm launcher starts another Node process. The baseline command is `bin/erden` from the single-executable tree.

## Metrics

| Field                    | Meaning                                                                                                                                                                                                                                                                                                  |
| ------------------------ | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `gate_p50_ms`            | Median warm wall time of the **pass** check. This is the primary metric, and the 50 ms target.                                                                                                                                                                                                           |
| `gate_p90_ms`            | Nearest-rank 90th percentile of those warm pass runs (N = 10).                                                                                                                                                                                                                                           |
| `gate_cold_ms`           | Median cold pass cost. With no setup hook: one fresh process, fresh `HOME` / `XDG_CACHE_HOME` / `TMPDIR`, OS page cache dropped when the machine allows it. With a setup hook: median of (daemon start + first client call).                                                                             |
| `gate_rss_mb`            | Median peak RSS of the warm pass runs, in mebibytes (bytes / 1048576). Each run takes the greater of `wait4` `ru_maxrss` and, when a cgroup is available, that cgroup's `memory.peak`. On Linux, `ru_maxrss` is the root process high-water mark.                                                        |
| `gate_cpu_ms`            | Median CPU time of those same runs, user + system, in milliseconds. Each run takes the greater of `wait4` user + system and the cgroup's `user_usec` + `system_usec`. On this kernel `wait4` already includes children the process reaped (the reasoner and erden-shacl), which a short probe confirmed. |
| `floor_p50_ms`           | Median warm `--version` of the artifact under test. Startup floor, separate from check time.                                                                                                                                                                                                             |
| `floor_unbundled_p50_ms` | Median warm `--version` of `node apps/cli/dist/bin.js` when that build exists (`na` otherwise). Node 26.15.1.                                                                                                                                                                                            |
| `artifact_mb`            | Size of the artifact file (or the sum of regular files under `ERDEN_BENCH_ARTIFACT` when that path is a directory), in mebibytes.                                                                                                                                                                        |
| `daemon_start_ms`        | Median setup-hook wall time across cold iterations. **0** means no setup hook was set. It is not added on top of `gate_cold_ms`; when a hook is set, `gate_cold_ms` already includes it.                                                                                                                 |
| `overhead_p50_ms`        | Median wall time the same timer reports for `/usr/bin/true`. The clock is `CLOCK_MONOTONIC` around the child only (a few dozen bytes of C, `fork` to `wait4`). Spawning the helper from Node is outside the number. This is the resolution floor of a process spawn on this machine.                     |
| `tamper_refused`         | `true` when a forged answer was refused and a one-byte-flipped reasoner did not pass `check`.                                                                                                                                                                                                            |
| `correct`                | `true` only when every timed run matched the golden graph and exit code, and both tamper checks refused. Check reports are compared after normalization (blank-node labels and array order). `--version` and stderr stay byte-for-byte. Exit 3 never enters the percentiles.                             |
| `gate_comment_p50_ms`    | Tier 2. A comment is appended to the ontology between calls. The bytes change and the normalized graph does not, so the dependency cone does not run.                                                                                                                                                    |
| `gate_edit_p50_ms`       | Tier 3, the decision metric for incremental work. The `functionName` literal is replaced between calls. Unchanged `gate_p50_ms` is tier 1 (metadata hit, no parse) and is not that decision.                                                                                                             |

Warm runs are fresh processes (or fresh client calls) after 2 discarded warmup calls, N = 10, sharing one scratch directory so the page cache and any on-disk cache stay warm. The pass check always runs the reasoner; it writes the entailment cache and does not read it. `erden query` is what reads that cache.

`gate_fail_p50_ms` and `gate_fail_cold_ms` are printed above the summary block. They are not the keep metric. The fail fixture must still match its golden.

## Command

From the repository root, Node 26:

```bash
ERDEN_BENCH_COMMAND=/absolute/path/to/bin/erden pnpm bench:latency
```

`ERDEN_BENCH_COMMAND` is the artifact's argv, split on spaces, with quotes if an argument has spaces. The harness appends `--version` or `check <fixture> --offline --json`. It does not start a shell, so it does not expand `$VARS` inside the command. Every run gets a clean environment: `PATH`, `HOME`, `XDG_CACHE_HOME`, `XDG_CONFIG_HOME`, `TMPDIR`, `DO_NOT_TRACK=1`, `ERDEN_NO_UPDATE_NOTIFIER=1`, and `ERDEN_BENCH_RUN_DIR` (plus `ERDEN_BENCH_HOME`, `ERDEN_BENCH_CACHE`, `ERDEN_BENCH_TMP`). Nothing else is passed through, so CI variables and credentials cannot change the run.

`ERDEN_BENCH_ARTIFACT` is optional. When unset, the size is the first command token that exists on disk.

Build the baseline single executable (engines must be the pinned binaries; they are not in git):

```bash
node release/build-cli-archive.mjs --tree <dir> \
  --node <node-v26.15.1-linux-x64.tar.xz> \
  --reasoner <erden-reasoner> --shacl <erden-shacl>
ERDEN_BENCH_COMMAND=<dir>/bin/erden pnpm bench:latency
```

`--node-executable` of the same Node 26.15.1 also works when you already have that binary unpacked. Do not point the bench at `den` or at `pnpm exec erden`.

### Daemon client

A later experiment can time a client that talks to a process that is already up. Set:

- `ERDEN_BENCH_SETUP` — argv of a command that starts the daemon and **returns** when it is ready to accept a call. Its wall time is `daemon_start_ms`.
- `ERDEN_BENCH_TEARDOWN` — argv that stops it. Run after the warm series and after each cold iteration.

The setup command sees `ERDEN_BENCH_RUN_DIR` and should put its socket there. The client command should read that variable itself. Cold path: drop OS caches, fresh scratch dir, setup, one pass (or fail) call, teardown. `gate_cold_ms` is the median of setup plus that first call. Warm path: one setup, then warmup and measured client calls with the daemon left running, then teardown. Warm `gate_p50_ms` does not include daemon start.

## Rules for experiment branches

Do not modify `bench/latency/` (this harness, `time-cmd.c`, `tamper.mjs`, the fixtures, or the golden files). Branch name: `autoresearch/dec10-<direction>`. Every attempt is a commit. Run the bench, then append one tab-separated row to `bench/latency/results.tsv` and commit that row on the branch so the log survives across agents.

Columns: `commit`, `gate_p50_ms`, `gate_cold_ms`, `gate_rss_mb`, `gate_cpu_ms`, `artifact_mb`, `daemon_start_ms`, `status`, `description`. `status` is `keep`, `discard`, or `crash`. `daemon_start_ms` is `0` when the attempt has no setup hook.

These rules are part of the program, not advice:

- Never compute the same result twice.
- An incremental result must equal a full recompute as a normalized graph. The harness compares check-report stdout to the golden after `normalize-report.mjs`: object keys are sorted, arrays are sorted, and `n3-N` blank labels are relabeled from their structure. `--version` stdout and every stderr stay byte-for-byte. The same inputs must still produce the same bytes. Axiom ids are the semantic axiom plus its source id, not the whole-file digest. Inference ids are the sha256 of the rule, the premise ids and the conclusion, not `inferred:N`.
- Forged or tampered engine answers are still refused. Before any timing, the harness feeds one answer whose tool version was changed and expects `UNTRUSTED_RESPONSE`, and it runs `check` against a reasoner binary with one flipped byte and expects a non-zero exit that is not a passing report. A run that accepts either is `correct: false`.
- Exit 3 is an operational failure (a missing reasoner is `CHECK_TOOLCHAIN_UNAVAILABLE`). It is not a timing. Those samples are dropped, and the bench fails. A real check needs the pinned reasoner and `erden-shacl` (minted binaries, or `pnpm run reasoner:build` / `pnpm run build:shacl` on a machine that can build them). `ERDEN_REASONER_BIN` is not consulted for a platform that already has a pin.
- Benchmark before and after, and keep the evidence in `results.tsv`.
- **Keep** only when `correct` is `true`, `gate_p50_ms` is strictly lower than the kept row, `gate_cold_ms` is not worse by more than 10%, and neither `gate_rss_mb` nor `gate_cpu_ms` is worse by more than 10%. Otherwise `git reset` the attempt (`discard`, or `crash` when the bench exits non-zero or the numbers are missing).
- The 50 ms figure is the goal, not the keep test. Simpler is better. At equal speed, prefer deleting code to adding it.

Run the harness on Node 26.15.1 and pnpm 12.21.0 (`packageManager` in the root `package.json`). `AGENTS.md` still says pnpm 10.15.0; that is stale. The harness refuses any other Node.

## Already done, so do not redo it

- **Engine 0.2.** Reasoning is split: the engine classifies the class hierarchy, facts about individuals come from Erden's own rules, and consistency is checked one individual at a time. That work is in this tree. SKOS and PROV-O were the workloads that justified it.
- **The duplicate self-check in the engine** is already gone.
- **E1, compute once per check.** Repeated work inside one check was removed. E1-S5, writing an opened answer's digests once with Node's `JSON.stringify` instead of copying and sorting, is on main: `reasoner/protocol/src/native.ts` and `ORDERED_DIGESTS` in `reasoner/protocol/src/compatibility.ts`. The public history does not have a commit titled E1-S5; the code landed with the open-tools import and is what `openReasonerResponseJson` uses. A later, separate step of the same rule merged as `51b6d67` (pull request #37): quad keys and the profile partition are built once per check, and the reports of the profiled projects stayed byte for byte the same.
- TypeScript 7 shortened builds. That is not a runtime win.

## Open directions

Not started here. A branch that takes one of these still may not edit this harness.

- **E3–E7, reuse reasoning across releases.** Store each release's reasoning results and seed dependents from them instead of reasoning again.
- **A Rust proof verifier.** A Rust or WASM version of the TypeScript verifier's hot path. It exists to check the engine independently, so it must share no derivation code with the engine.

## Timer

`bench/latency/time-cmd.c` is compiled with the system `cc` into the temp directory (it is not a dependency, and it is not committed as a binary). Wall time is nanoseconds of `CLOCK_MONOTONIC` from just before `fork` until `wait4` returns. The command's stdout and stderr are files, not pipes, so a large report cannot stall the child. Resource numbers are read after the clock stops.

`overhead_p50_ms` is that measurement of `true`, repeated 30 times. Single-digit-millisecond client calls are above that floor; the helper does not add its own startup to the sample.

Startup and check time are separate numbers. `floor_p50_ms` is `--version` on the artifact. `floor_unbundled_p50_ms` is `--version` on `node apps/cli/dist/bin.js`, the unbundled CLI, which pays module loading with no SEA code cache. `gate_p50_ms` is the warm pass check of the artifact and includes its startup. `gate_unbundled_p50_ms` is the same check through the unbundled CLI, when that build exists. Subtracting a floor from its check is the work after the process is up. Neither unbundled number is the keep metric.

## Baseline

Recorded on this VM with the single executable built from commit `01145842a85131df5713eacbfbad47a74fca0c46` (no CLI source changes in the harness commit). Machine: Linux 6.18.67+ x86_64, Intel Xeon (family 6 model 207, 4 vCPU, KVM), glibc 2.39.

The numbers below are filled in from the bench output on that machine. OS page cache drop via `sync` and `/proc/sys/vm/drop_caches` succeeded here, so `gate_cold_ms` is a cold page cache plus fresh temp directories, not only a fresh process.

Measured with:

```bash
ERDEN_BENCH_COMMAND=/tmp/erden-sea/bin/erden pnpm bench:latency
```

`/tmp/erden-sea/bin/erden` is the single executable from `node release/build-cli-archive.mjs --tree /tmp/erden-sea --node-executable /usr/local/bin/node --reasoner <pinned> --shacl <pinned>`. That Node was the official 26.13.1 linux-x64 binary (the digest `release/node-runtime.json` pinned then); these results predate the move to 26.15.1. The reasoner and erden-shacl are the minted linux-x64 glibc binaries and match the pins in `reasoner/distribution/src/artifacts.js` and `shacl/distribution/src/artifacts.js`. `os_cache_drop` was true. `account` was `cgroup+rusage`. No setup hook.

```
gate_p50_ms: 296.458
gate_p90_ms: 308.916
gate_cold_ms: 358.091
gate_rss_mb: 118.39
gate_cpu_ms: 365.744
floor_p50_ms: 140.805
floor_unbundled_p50_ms: 373.391
gate_unbundled_p50_ms: 551.768
artifact_mb: 115.07
daemon_start_ms: 0.000
overhead_p50_ms: 0.529
tamper_refused: true
correct: true
```

`artifact_mb` is the executable only: 120,654,592 bytes (115.07 MiB, 120.65 decimal MB). `lib/` beside it is another 19,582,155 bytes and is not included. Warm pass min was 288.177 ms. Fail warm p50 was 302.387 ms and fail cold p50 was 360.491 ms. `gate_cpu_ms` is above `gate_p50_ms` because the CPU time adds threads and reaped child processes that overlap the parent.

The unbundled CLI on this machine, `node apps/cli/dist/bin.js`, has a warm `--version` of 373 ms and a warm pass check of 552 ms. Another Linux box, on a different day, saw unbundled `--version` at 545–610 ms; that number is not this baseline. Both machines show that module loading, not the check body, is most of an unbundled start. The SEA's code cache makes `--version` faster (141 ms) than the unbundled CLI. Check work after startup is about 156 ms for the SEA (296 − 141) and about 178 ms unbundled (552 − 373).

A setup hook of `true` (not this baseline row) reported `daemon_start_ms` 17.017 on the cold path after the page-cache drop and 0.546 ms once the cache was warm, with `correct: true`. The tamper checks refused: forged tool version is `UNTRUSTED_RESPONSE`, and a one-byte flip of the sidecar reasoner exits 3 with `CHECK_TOOLCHAIN_UNAVAILABLE`.

The 50 ms target is about 5.9× under this warm p50.

## Where the time goes

Half of a warm SEA check is starting the process. `erden --version` is 140.8 ms. `true` through the same timer is 0.53 ms. An in-process run of the same pass fixture, after Node had already loaded the CLI's modules, took 150.1 ms and lines up with warm check (296.5 ms) minus `--version` (140.8 ms).

That in-process split is one sample from `node bench/latency/profile.mjs`, using the library phase timer (`makeRecordingCheckPhaseTimer`) on the source build with the same pinned engines. It is not the score:

| Phase       | ms   | What it is                                                                                                                                                                                           |
| ----------- | ---- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| load        | 47.3 | Read the project and resolve the toolchain. This includes the reasoner's known-answer self-test: `inspectNodeCurrentToolchain` calls `inspectBundledReasoner({ runSelfTest: true })` on every check. |
| parse       | 3.0  | Parse the Turtle.                                                                                                                                                                                    |
| snapshot    | 0.3  | Snapshot the graph for the reasoner.                                                                                                                                                                 |
| normalize   | 9.8  | Build the reasoner request. The JS resolver's SHA-256 of the reasoner binary is in this stretch.                                                                                                     |
| reasoner    | 8.6  | The real reasoning request: spawn, worker, answer.                                                                                                                                                   |
| verify      | 2.3  | Check the answer.                                                                                                                                                                                    |
| materialize | 1.2  | Apply the inferences.                                                                                                                                                                                |
| validate    | 73.3 | SHACL plus the competency question. Largest phase.                                                                                                                                                   |
| report      | 4.2  | Encode the JSON report.                                                                                                                                                                              |

One `strace -tt -f` of the SEA check (the trace slowed the run to 349 ms, so these spans are not the score) showed five engine execs: the reasoner supervisor and its private `--erden-private-untrusted-worker-v3` child, twice, then `erden-shacl` once. Under that trace the first reasoner pair lasted about 7 ms and 5 ms, the second pair about 17 ms and 7 ms, and erden-shacl about 18 ms. The reasoner binary was opened four times and erden-shacl twice (each process hashes its own executable; the JS side hashes the pinned bytes too). `oxigraph/node_bg.wasm` was opened once, after erden-shacl, for the competency question. `strace -c` put only 14 ms in `read`, so hashing the 2.0 MB reasoner and the 11.8 MB erden-shacl is not where the 296 ms goes. The trace's futex time is not quoted as a fraction of the real run: tracing inflates waits.

`erden-shacl --serve` and `ShaclSession` exist and are not used by `erden check`; the check uses `runShaclRequest`, one process per validation. The reasoner always forks a worker copy of itself.

The biggest wins, in the order these numbers suggest:

1. Stop paying Node and the eager CLI graph on every call. `--version` is already 141 ms, and the executable's RSS is 118 MB because the SEA is that Node binary. A resident process, or a small native client in front of one, removes this half. Warm `gate_p50_ms` would still be about 150 ms of check work, above 50 ms.
2. Cut the validate phase (73 ms). It starts erden-shacl from scratch, hashes an 11.8 MB binary, and compiles the Oxigraph wasm module to answer one SPARQL question. A long-lived shacl session and a wasm instance that stays compiled are the levers. The digest reads themselves are small next to process start and compile.
3. Stop launching the reasoner twice, and stop the supervisor/worker pair when the request is this small. The known-answer self-test plus the real request are two full process pairs; the reasoning phase itself is 8.6 ms. Worth doing, and not enough on its own.

`node bench/latency/profile.mjs` repeats the in-process phase split (library timer, not the SEA) and a strace sketch when `strace` and `ERDEN_BENCH_COMMAND` are available. It is not the score.
