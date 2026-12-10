# Hook end-to-end latency

What Erden adds to one step of a Claude Code agent loop, as a hook and as an MCP tool. This is the second number next to [the latency harness](../latency/README.md). It does not change that harness, and it is not a pass/fail test for the gate.

The shape is the same as [autoresearch](https://github.com/karpathy/autoresearch): one fixed harness, one `results.tsv`, and a simpler path when two paths cost the same. `status` is `keep` when the samples matched the decision contract, `discard` when that build was not available to measure, and `crash` when the run failed. A `keep` row is a measurement, not a claim that a gate change got faster.

## What is timed

The primary number is a deterministic replay of a command hook. It is not a live Claude Code process. The contract below is documented behavior from the Claude Code hooks reference, fetched for this spike from <https://code.claude.com/docs/en/hooks> (Hooks reference). Vendor documentation, not a measurement.

Documented shell form, which is what this harness spawns: when a command hook omits `args`, Claude Code runs the command string with `sh -c` on macOS and Linux. The event JSON arrives on stdin. Exit 0 with one JSON object, and nothing else on stdout, is the structured-control path. Exit 2 is a blocking error. The default `timeout` for a command hook is 600 seconds. A timed-out `PreToolUse` command hook does not block the tool call unless `onFailure` is `"block"`. This replay kills a hang at 60 seconds and drops that sample; a successful run never reaches either cap.

Documented decisions this wrapper returns, still from that page:

- `PreToolUse` uses `hookSpecificOutput.permissionDecision`. `allow` on a passing check, `deny` when `erden check` exits 1.
- `PostToolUse` omits `decision` on a pass. A semantic failure sends top-level `decision: "block"` and a `reason`.
- `Stop` omits `decision` on a pass, and does not set `additionalContext` (that field continues the turn). A semantic failure sends `decision: "block"` and a `reason`.

The wrapper is `bench/hook-e2e/hook.c`. It parses the JSON, requires `hook_event_name` to match the event, requires `tool_name` on `PreToolUse` and `PostToolUse`, runs the artifact as `check <project> --offline --json`, and writes only the decision. The check report goes to a side file so stdout stays one JSON object. Stdin is a file opened before `fork`, the same way the latency timer uses files for stdout, so a large body cannot stall the child through a pipe. The parent's write of the JSON is outside the clock.

The MCP number uses a minimal stdio server, `bench/hook-e2e/mcp.c`. Documented MCP stdio, from the spec revision `2025-06-18` at <https://modelcontextprotocol.io/specification/2025-06-18/basic/transports>, is newline-delimited JSON-RPC with no embedded newlines. Vendor specification, not a measurement. The server implements `initialize`, `notifications/initialized`, `tools/list`, and `tools/call` for `erden_check`. Each call spawns the artifact. It does not keep the artifact's heap hot. A resident daemon is a property of the artifact, not of this server.

`bench/hook-e2e/session.mjs` is the live session. It runs only when the `claude` command is installed and already signed in. This environment had neither a usable login nor a reason to invent one, so the recorded numbers are the replay.

## Layers

Every sample is `CLOCK_MONOTONIC` from just before `fork` to `wait4`, in `time-cmd.c`. Peak RSS is the greater of `wait4` `ru_maxrss` and, when a cgroup is available, that cgroup's `memory.peak`. The same rule as the latency harness.

| Point                                   | What the child is                                           |
| --------------------------------------- | ----------------------------------------------------------- |
| `spawn-floor`                           | `/usr/bin/true`                                             |
| `shell-floor`                           | `/bin/sh -c /usr/bin/true`                                  |
| `stdin-floor`                           | `/bin/sh -c 'cat >/dev/null'` with the hook JSON on stdin   |
| `wrapper-only`                          | shell form of the wrapper with `--parse-only`, no artifact  |
| `erden-direct`                          | the artifact's `check`, no shell and no wrapper             |
| `pre-tool-use`, `post-tool-use`, `stop` | shell, wrapper, artifact, decision JSON                     |
| `mcp-startup`                           | fork the server through its `initialize` response, no check |
| `mcp-call`                              | one `tools/call` against a server that is already up        |

`overhead_warm_p50_ms` is derived: warm hook or `mcp-call` p50 minus `erden-direct` warm p50. `mcp-startup`'s overhead column is the startup itself. `setup_p50_ms` is the median of the cold-path setup command (daemon boot). It is not included in `cold_p50_ms`. The latency harness's cold figure, when a setup hook is set, is the sum of those two.

Warm unchanged discards 2 calls, then takes `ERDEN_HOOK_WARM_N` (default 100). Comment and edit take one unmeasured seed check, then mutate, then measure. A comment is a `# comment N` line appended to `ontology.ttl`. An edit replaces the `functionName` literal, the same edit as the latency harness. Cold is `ERDEN_HOOK_COLD_N` (default 5) fresh scratch directories. The harness drops the OS page cache before each cold sample when `sudo -n` can write `/proc/sys/vm/drop_caches`. p50 is the median. p90 and p99 are nearest-rank. With 5 cold samples, cold p99 is the max.

The project is `bench/latency/fixtures/pass` for the timed states and `fixtures/fail` for one untimed deny. A passing direct check must exit 0 with empty stderr, and a failing one must exit 1. Outcome, shapes, and competency questions must match the latency golden. The golden file on this branch was rewritten by the native gate's stable ids, so a CLI report may differ in `id`, `justificationDigest`, `premiseIds`, `inputDigest`, and `requestId` and still pass. A normalized byte match is accepted too. The fail fixture's `PreToolUse` hook must deny. Comment and edit must still finish with outcome `passed` and an allow decision. Exit 3 is not a timing.

PR #54 on this branch did not add large or multi-package fixtures. The timed project is the latency pass fixture only.

## Command

Node 26.13.1 and pnpm 12.21.0, from the repository root. `AGENTS.md` still says pnpm 10.15.0; that is stale.

```bash
node bench/hook-e2e/run.mjs --self-test
node bench/hook-e2e/run.mjs \
  --build native=/absolute/erden-gate \
  --sha native=<commit> \
  --build sea=/absolute/bin/erden \
  --sha sea=<commit> \
  --record
```

`--build id=<argv>` is the artifact prefix. The harness appends `check <project> --offline --json`. Quote the value if the argv has spaces. `--setup id=<argv>` and `--teardown id=<argv>` bracket a resident process. The setup command must return when it accepts a call. The client and the setup command see `ERDEN_BENCH_RUN_DIR`, which is where `autoresearch/dec10-daemon`'s client puts `checkd.sock`.

A build id in `sea`, `slim-js`, `native`, `resident` that was not passed becomes a `discard` slot row.

`results.tsv` columns are the header. `rss_mb` is the median of per-run peaks. `rss_max_mb` is the largest of those peaks. For one MCP series the cgroup peak of the whole series is both.

## Resident daemon

`origin` has no branch `autoresearch/dec10-resident-gate`. The client that does exist is `autoresearch/dec10-daemon` (draft PR #55): `bench/spikes/daemon/client` speaks `check <project> --offline --json`, `--daemon-start` returns when the socket accepts, and `--daemon-stop` stops it. The socket is `$ERDEN_BENCH_RUN_DIR/checkd.sock`. That is the contract this harness measures. Anything else needs those three behaviors, or a `discard` slot stays in the table.

To be measured here the daemon also needs Node 26.13.1 on `PATH` (`ERDEN_NODE` is set to the harness's Node) and a checkout the client can find by walking up from its own binary to `apps/cli/dist/bin.js` and `bench/spikes/daemon/checkd.mjs`. Build `checkd`'s bundle and the client on that branch, then pass the client as `--build resident=...` with the start and stop commands.

## Results so far

Measured on this machine (Linux 6.18.67+ x86_64). Cold p99 with 5 samples is the max. `keep` is a finished N=100 run whose decisions matched. `discard` on a numbered row is a one-sample smoke that passed correctness and is not the score. The N=100 matrix was stopped during slim-js `post-tool-use` warm, before it wrote `results.tsv`, so slim-js has no sample.

Shell plus the parse-only wrapper is about 1 ms (complete). On the native gate, that is the whole hook overhead: warm `PreToolUse` p50 2.092 ms, p90 2.454 ms, about 1.01 ms over the direct check (1.082 ms). A comment is about 3.6 ms p50 and a real edit about 4.2 ms p50, cold about 78 ms. MCP startup is under 1 ms. An MCP call on the native gate matches the direct check (overhead 0.006 ms). The native gate's own warm RSS on that run was not recorded; the hook process peaked near 3.8 MB. The MCP series cgroup peaked at 41 MB because it includes the gate.

One SEA sample, no cold run, sat near 350–400 ms with RSS near 118 MB, in line with the latency harness baseline. The overhead column is noise at N=1. One resident-client sample: warm unchanged about 1.7 ms direct and about 2.9 ms as a hook, a comment about 17 ms, a real edit about 69 ms, cold call about 230 ms, daemon boot about 280 ms, client RSS about 2.2 MB, daemon RSS about 183 MB.

Proposal, not a measured limit: `PreToolUse` under 50 ms p90 feels inline. The native gate is under that, including a real edit. The SEA is not. The resident client's edit is past it on the one sample and needs the N=100 run before anyone treats 69 ms as the number.

Direct RSS for the native gate was added to the harness after the complete run and has not been remeasured.
