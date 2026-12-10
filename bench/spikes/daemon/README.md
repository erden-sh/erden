# Spike: check daemon and native client

Not for merge. A Claude Code hook can run `erden check` at the end of every turn. The SEA pays about 140 ms before any check work. This spike keeps that work in one process and gives the hook a small client.

## What runs

`bench/spikes/daemon/client` is a Rust binary, `erden-check`, with no dependencies beyond the standard library. It prints `0.2.2` for `--version` and does not start a process for that. `check` connects to a Unix socket, sends the argv, and writes the daemon's stdout, stderr, and exit code through unchanged.

`checkd.mjs` is the resident process. It loads one bundled copy of the CLI (`stage/bin/checkd.cjs`, built by `build-bundle.mjs` with the release bundler) and answers one check at a time by calling the same `runCli` path the SEA uses. A repeated check whose project bytes and engine identity are unchanged returns the stored stdout, stderr, and exit code. Exit 3 is not stored.

Build the bundle once, from the repository root, after `apps/cli` has been built and the pinned engine binaries are installed:

```bash
node bench/spikes/daemon/build-bundle.mjs
cargo build --release --manifest-path bench/spikes/daemon/client/Cargo.toml
```

Score it with the fixed harness:

```bash
ERDEN_BENCH_COMMAND="$PWD/bench/spikes/daemon/client/target/release/erden-check" \
ERDEN_BENCH_SETUP="$PWD/bench/spikes/daemon/client/target/release/erden-check --daemon-start" \
ERDEN_BENCH_TEARDOWN="$PWD/bench/spikes/daemon/client/target/release/erden-check --daemon-stop" \
pnpm bench:latency
```

## Protocol

Version 1, little-endian, one request per connection. Magic `ERD1`.

Request: magic, version, cwd, argv, then `ERDEN_*` environment entries that are not `ERDEN_BENCH_*` or `ERDEN_CHECKD*`. Response: magic, version, exit code, stdout, stderr. A version the client does not speak makes the client stop that daemon and start one of its own version. If the daemon cannot be started or the frame is truncated, the client exits 3 and does not print a passing report.

## Lifecycle

The socket is `$ERDEN_BENCH_RUN_DIR/checkd.sock` under the harness, else `$XDG_RUNTIME_DIR/erden/checkd.sock`, else `~/.erden/run/checkd.sock`. The directory is `0700` and the socket is `0600`. The client starts the daemon if the socket is missing, and the daemon exits after 10 minutes idle (`ERDEN_CHECKD_IDLE_MS`, `0` disables it). One daemon serves every repository; the cache key includes the project root.

## Invalidation and integrity

The cache key is the check argv, the forwarded environment, and a SHA-256 of every regular file under the project (manifest directory). A symlink in that tree, or an `erden.lock` whose `packages` list is not `[]`, skips the cache and runs the check. Engine binaries are part of the key by device, inode, size, mtime, and content hash. The hash is recomputed when the stat identity changes. The stage's engine files are hard links to the workspace binaries, so a one-byte flip of the workspace reasoner is the file the daemon runs, and the existing resolver still refuses it (`CHECK_TOOLCHAIN_UNAVAILABLE`).

n3 numbers anonymous blank nodes from a process-global counter. The bundle exposes `__erdenResetBlankNodes`, and each check restores the counter to the value module load left it at, so a second project in the same process keeps the same `sourceShape` labels as a fresh process.

## Windows

Design only. The same frame protocol fits a user-only named pipe `\\.\pipe\erden-checkd-<uid>` with an ACL for the current user. `ERDEN_BENCH_RUN_DIR` would name a directory that holds the pid file; the pipe name is derived from that directory's hash so two bench runs do not share a pipe. Idle timeout and protocol mismatch behave as on Unix.

`erden-shacl` is kept in `--serve` for the life of the daemon. One-shot spawn is still what `runShaclRequest` calls; the daemon hands that call to the resident process, which keeps compiled shapes. Set `ERDEN_CHECKD_SHACL_SERVE=0` to force a new process per validation.

## Score

On this machine, against `bench/latency` (correct, tamper refused):

|                 | SEA baseline | this spike |
| --------------- | -----------: | ---------: |
| gate_p50_ms     |      296.458 |      1.411 |
| gate_cold_ms    |      358.091 |    402.523 |
| gate_rss_mb     |       118.39 |       2.17 |
| gate_cpu_ms     |      365.744 |      0.768 |
| daemon_start_ms |            0 |    217.024 |

Warm is the cache hit on an unchanged project. A hook runs after an edit, so the same client was also timed with the module name in a copy of the pass fixture changed before every call. One-shot SHACL: p50 64.216 ms, p90 71.427 ms. Resident `erden-shacl --serve`: p50 52.208 ms, p90 56.539 ms. Client RSS stayed 2.2 MB. The daemon resident set was about 140 MB, and its CPU for one edited check was about 90–100 ms. In-process phase means on the edited check, after the modules were loaded: load 5.8, parse 0.6, snapshot 0.0, normalize 5.9, reasoner 6.0, verify 0.6, materialize 0.3, validate 38.7, report 0.7. The serve session removes the SHACL process start from that validate phase, about 12 ms of wall time. Reports matched `node apps/cli/dist/bin.js` on every edited copy.

Daemon boot and the first call are recorded and are not a discard. The keep test is steady state: a warm call, and especially a warm call after an edit, has to beat a cold run of the SEA (`gate_p50_ms` 296.458, `gate_cold_ms` 358.091). The unchanged cache hit (1.411 ms) and both edited paths (64.216 ms one-shot, 52.208 ms with `--serve`) do. Boot is still about 220 ms and the harness cold total about 400 ms, paid once so later calls stay cheap.

## Dependency cone

Change detection stops at the first tier that can prove the project did not move.

Tier 1 is a directory watcher plus `dev`, inode, size, mtime, and ctime. Matching metadata reads no file and does not parse. A stat that moved is a SHA-256 of those bytes; a matching hash still does not parse. Tier 2 canonicalizes only a file whose bytes changed, with RDFC-1.0 (`rdf-canonize` 5.0.0, BSD-3-Clause, already depended on by `@erden/ontology`). A comment, whitespace, or triple reorder keeps that canonical graph, and the daemon returns the stored check. Unchanged files are not canonicalized. Tier 3 runs only when the canonical graph differs: the added and removed triples are the cone. A shape is affected when a changed triple is `rdf:type` of its `sh:targetClass` or uses one of its predicate paths. A `moduleName` edit affects `ModuleShape` and not `FunctionShape`. Schema triples (`rdfs:subClassOf` and the like) mark the cone doubtful, because focus nodes can move through entailment. A file that is not an RDF graph, or a canonicalizer refusal, fails closed to a full check.

`erden-shacl --serve` applies that cone itself. It keeps the previous N-Triples and the `validate_dataset` report for each data graph. An unchanged graph, including a self-test fixture whose text did not change, is not validated again. An edit whose triples it can name — IRI subjects, no schema or SHACL predicate, shapes that read only the focus node's own triples plus `rdf:type` of a value — is revalidated with PurRDF's focus filter. Results for those focus nodes replace the previous ones; every other result is kept. The session's own bytes are deterministic: the merged list is ordered by the engine's result key. Equality with a full run is the result graph under RDFC-1.0 (`purrdf_rdf::canonical_flat_nquads`, already a dependency, MIT OR Apache-2.0). Blank-node labels and result numbering are not part of that contract. A blank node, a schema triple, a complex path, SPARQL, or rules fails closed to `validate_dataset` for that graph. The qualified pin is still the previous binary: a checkout that has not rebuilt `erden-shacl` does not have this path, and CI will not install a crate that is not the minted tree.

The reasoner still cannot apply the cone. Axiom ids in the report are hashes of the normalizer's canonical form plus the source digest, so a comment that does not change the graph still changes those ids on a full recompute. A separate spike is removing that whole-file dependence. Tier 2 reuse keeps the stored report rather than minting new ids; this path does not reimplement them. `erden-reasoner` has no retract or derive operation, so a non-empty delta is `entailments: doubtful` and the check still runs the reasoner in full. A reasoner delta would be assert and retract with justifications for the entailments the edit touches, and it would need those axiom ids before a retracted premise can be named. The tiers are what `incremental.test.mjs` checks. The SHACL merge is what `erden-shacl`'s cone test checks: each step of an edit sequence has the same canonical result graph as a one-shot `validate_dataset`, the same inputs produce the same bytes, and a local edit is recorded as incremental rather than a full run.

Measured on this machine, after a warm daemon, ten calls each: metadata tier p50 1.521 ms, byte-hash tier p50 1.507 ms, canonical-graph tier (a comment) p50 2.048 ms, and a real `moduleName` cone that still runs the full check p50 49.899 ms (p90 55.331). The comment path reuses the stored report. Daemon CPU for the three reuse tiers is below the 10 ms accounting tick. The cone's daemon CPU was about 80 ms, client RSS 2.2 MB, daemon RSS about 140 MB.

## Risks

A same-size write that restores mtime, ctime, and inode before the next stat can still look unchanged if the directory watcher also misses it. A watcher event forces a byte compare even when the stat matches. The engine binaries are re-hashed when their `mtimeNs` identity moves. The daemon trusts the local user who can connect to the socket. It is not a multi-user service.
