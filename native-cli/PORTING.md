# Porting a command to the native front

The front (`erden`, this crate) answers a command itself only when its answer is byte for byte the Node.js CLI's
(apps/cli). Everything else it hands to the Node.js CLI, unchanged. A port widens what the front answers; it never
changes what the user sees.

## Where things are

| Path                                      | What                                                                     |
| ----------------------------------------- | ------------------------------------------------------------------------ |
| `src/commands/<command>.rs`               | One module per command of `runCli` (apps/cli/src/main.ts). Yours.        |
| `src/commands/<command>/*.rs`             | Submodules, when a command outgrows one file (see `check`).              |
| `src/commands/mod.rs`                     | `Invocation`, `Answer`, `Outcome`, the registry (`commands! { ... }`).   |
| `src/contracts/`                          | Exit codes, manifest, lock, the `erden.error/v1` line and recovery text. |
| `src/output.rs`                           | `terminal_text`, JSON as `JSON.stringify` writes it.                     |
| `src/paths.rs`, `src/dirs.rs`             | `path.posix` arithmetic; state, cache and store directories.             |
| `src/node.rs`                             | The hand-off (exec of the Node.js CLI).                                  |
| `src/session.rs`                          | Telemetry and the update notice around every answered command.           |
| `src/generated/<area>.rs`                 | Tables and texts taken from the TypeScript CLI. Never edit by hand.      |
| `scripts/native-cli-generated/<area>.mjs` | The generator of one area.                                               |
| `bench/cli/cases/<area>.mjs`              | The differential cases of one area.                                      |
| `bench/cli/divergences.md`                | The only allowlist of deliberate differences.                            |

## Files to touch

Every command already has a module that hands off (`pub fn run(_) -> Outcome { Outcome::HandOff }`). A port edits:

1. `src/commands/<command>.rs` (and submodules under `src/commands/<command>/`): the port.
2. `bench/cli/cases/<command>.mjs`: its cases (new file, found by name).
3. If it needs a text or table of the TypeScript CLI: `scripts/native-cli-generated/<area>.mjs` (new file), then
   `node scripts/generate-native-cli.mjs`, and commit what it writes (`src/generated/<area>.rs` and `mod.rs`).
4. Shared modules (`src/contracts/`, `src/output.rs`, ...) only when the helper is truly shared; add, don't rework.

Not `main.rs`, not `Cargo.toml`/`Cargo.lock` (the dependencies are already there, below), not another command's files.
A brand-new command name (none expected) is one sorted line in `commands! { ... }` plus its file.

On a merge conflict in `src/generated/mod.rs`, take either side and run the generator again.

## The contract: answer or hand off, before anything happens

`run(&Invocation) -> Outcome` returns `Outcome::Answered(Answer { stdout, stderr, code, check_path })` or
`Outcome::HandOff` (`check_path` is the telemetry `checkPath` and only `check` sets it).

- Decide **before** anything the Node.js CLI would see: no output (return it in `Answer`; the front starts the session,
  then writes it), no file written or created (not even a directory or a temporary file), no standard input read, no
  network request, no change to the environment or the working directory. Reading files is fine.
- Hand off for anything you have not ported exactly: an argument combination, a usage error you have not ported, a
  manifest outside what `contracts::manifest` accepts (YAML, TOML, JSONC are all hand-offs for now), an environment
  setting, a platform, a refusal, an error code missing from the recovery catalog. Being stricter than the CLI is
  always fine; being looser never is.
- A command that must write (install, init, pack) decides everything it can first, then writes. Once it writes, it
  must finish as the CLI would; it can no longer hand off. Keep that point late and the check before it complete.
- Every failure the front answers goes through `contracts::recovery::write_failure` (or `usage_failure`): the
  `--json` line and the text lines are the CLI's, from the generated catalog. It returns None where it cannot decide
  (a code the catalog lacks, a `cli-too-old` diagnostic): hand off.
- Exit codes come from `contracts::exit`.
- JSON output: a `#[derive(Serialize)]` struct (fields in the CLI's key order) written with `output::json` or
  `output::json_pretty`. Do **not** enable serde_json's `preserve_order`: Cargo would turn it on for the linked native
  gate too. Integral numbers as integer types (serde writes `1.0` for an `f64`, JavaScript `1`).
- Paths as the CLI writes them: `paths::resolve` (`path.posix.resolve`), and `output::terminal_text` for any value in
  text output.
- The native check's code (the native gate, src/engines.rs, src/inspect.rs) stays behind `cfg(native_check)`, which
  build.rs sets on the targets of scripts/lib/native-check-targets.mjs (linux x64 and arm64, glibc and musl, and macOS
  arm64). Other ports must build on every target; return `HandOff` where a platform is not ported.

## Parity bar and the differential

The bar is `bench/cli/diff.mjs`: for every case, standard output, standard error, exit code, project files and the
package store (`home/.local/share/erden`: names, modes, link counts, bytes, link targets) and the entries under home,
cache and config are identical to the Node.js CLI's, and the front answers
(`expect: 'native'`) or hands off (`expect: 'node'`) as the case says.

- Add cases for what you answer **and** for what you deliberately hand off (usage errors, unported flags, refusals).
- A case file exports `CASES` (and/or `SESSION_CASES`); helpers are in `bench/cli/helpers.mjs`. Case names are unique
  across files. The fields are described at the top of `diff.mjs`.
- A case that moves from `node` to `native` because you ported it: change its `expect`, nothing else.
- Deliberate divergences: only with a `## <exact case name>` entry in `bench/cli/divergences.md` that says why, who
  agreed, and what removes it, and gives both approved standard outputs exactly (`node-stdout` and `native-stdout`
  blocks). diff.mjs reports such a case as `DIVERGES` only when each side prints its approved output and nothing else
  differs; anything else fails.
- Run your area while iterating: `node bench/cli/diff.mjs --area <command>` (or `--only '<name>'`, repeatable).

## Generated tables

Never copy a text, code list or table of the TypeScript CLI into Rust by hand. Add an area module
`scripts/native-cli-generated/<area>.mjs` exporting `render({ load, rustRaw, sha256, HEADER, ... })` that returns
`{ 'native-cli/src/generated/<area>.rs': text }`; `load(path)` imports a built module of the repository (run
`pnpm run build:runtime` first). The guard test `scripts/test/native-cli-generated.test.mjs` and
`node scripts/generate-native-cli.mjs --check` fail when a generated file is stale or no longer generated.
To check a writer against the CLI itself, generate samples of its output as `recovery.mjs` does for
`writeCliFailure`, and assert on them in a crate test.

## Dependencies already in Cargo.toml

serde (derive), serde_json, sha2, crc32fast (the `.erdenpkg` gzip CRC), libc. Notes:

- `.erdenpkg` is a fixed profile (packages/package-format): gzip with stored DEFLATE blocks only and a canonical
  ustar archive. Port the codec by hand from codec.ts; no flate2 or tar crate (they accept or write other shapes).
- No semver crate: Cargo's range rules are not npm's. Port what the CLI uses from packages/contracts.
- HTTP: **TODO:** not in Cargo.toml yet. The stack is decided (ureq 3 over rustls 0.23 with aws-lc-rs and
  `prefer-post-quantum`, X25519MLKEM768; see WORKER-RULES.md and tls-audit.md). It is added in one coordinated change,
  never by a port, and never ring. Until then a port that needs the network hands off. Tests use local stub servers.
- The local query engine: native-query (`erden-query`, linux x64 glibc only; the native gate runs on every target with the native check) with oxigraph 0.5.9
  and spareval with one correctness fix (native-query/patches, `[patch.crates-io]`); unordered answers come in the
  native order (native-query/DIVERGENCES.md 1). It needs
  `--cfg getrandom_backend="custom"` in RUSTFLAGS and RUSTDOCFLAGS: no Cargo configuration may reach a front build
  (release/build-front.mjs refuses one), so scripts/gate.mjs, CI and the Linux release builds pass it; by hand,
  `RUSTFLAGS='--cfg getrandom_backend="custom"' cargo build`. The front's executable is also the query worker
  (`--erden-internal-query-worker` with a per-launch token, dispatched first in main.rs). Crates that publish no
  license file take their upstream texts from qualification/licenses/ (PROVENANCE.json), and the patched crate is
  recorded as the published one (license-policy.json `vendored`).
- Not here yet: YAML/TOML/JSONC manifest parsers (hand off).
- License policy for any later addition: MIT, Apache-2.0, BSD-2-Clause, BSD-3-Clause, ISC, 0BSD, CC0-1.0, Zlib,
  Unicode-3.0 and CDLA-Permissive-2.0 only, on the full SPDX expression of every transitive crate; no GPL, AGPL, LGPL
  or SSPL. Ask the integrator; don't edit Cargo.toml in a port.

## The check lane

Every heavy build and test goes through the shared lane, from the worktree root:

    /mnt/fast/work/erden-rust-tools/check -- <command>

It caps host-wide concurrency, runs niced with sccache and `CARGO_BUILD_JOBS=4`. Iterate in the dev profile; build
release only for diff.mjs. Before handing a port back, all green:

    check -- bash -c 'cd native-cli && cargo +1.98.0 test --locked'
    check -- bash -c 'cd native-cli && cargo +1.98.0 clippy --locked --all-targets -- -D warnings'
    (cd native-cli && cargo +1.98.0 fmt --check)
    node scripts/generate-native-cli.mjs --check && node --test scripts/test/native-cli-generated.test.mjs
    check -- bash -c 'cd native-gate && cargo +1.98.0 build --release --locked'
    check -- bash -c 'cd native-cli && cargo +1.98.0 build --release --locked'
    check -- node bench/cli/diff.mjs          # every case identical, not only your area
    check -- pnpm run format:check            # oxfmt
    check -- pnpm run lint                    # oxlint: function declarations and curly braces in .mjs too
    check -- pnpm run audit                   # open-tree audit: no home-directory paths, no real-looking emails

Setup: `source ~/.nvm/nvm.sh; nvm use 26.15.1`, pnpm from `/mnt/fast/tmp/pnpm-12.21.0/node_modules/.bin`,
`pnpm install` and `pnpm run build:runtime`, `node scripts/engine-cache.mjs ensure reasoner` (and `shacl`), `umask 022`
(manifests must be 0644, the worktree not group-writable). Tests never touch the real `~/.config/erden` or `~/.cache`:
set `HOME`/`XDG_*` for child processes, or use a temporary directory. Fixtures use `/var/empty/...` paths and
`user@example.com`.
