# The gate: `check:cached` and `test:cached`

The factory's `gate` command runs `pnpm run check:cached && pnpm run test:cached`. Together they cover everything
`.github/workflows/ci.yml`, `audit.yml`, `reasoner-build.yml` and `shacl-build.yml` run that this host can run, as full
suites and on the host's architecture. Run them as `gate` (no arguments), which holds the host's gate slot and records
the verdict. The scripts do not take the heavy-run lock themselves, so there is nothing to deadlock on.

Both are `node scripts/gate.mjs <check|test>`. Each wraps itself once in
`systemd-run --user --scope -q -p MemoryMax=16G nice -n 19` with `TMPDIR=/mnt/fast/tmp`, puts the Node version of
`.node-version` (from `~/.nvm`) first on `PATH`, runs every step even after a failure and lists the failed steps at the
end. A failed bootstrap or engine step stops the run.

The scripts do not depend on the shell: agent shells default to Node 24 and umask 002, while CI has the pinned Node
(`.node-version`, 26.13.1 at the time of writing, found in `~/.nvm/versions/node`) and umask 022. `gate.mjs` puts the
pinned Node first on `PATH`, sets `umask 022` and sets every tracked file to the mode a fresh checkout has (0644, or
0755 for executables), since 0664 files fail the archive manifest check (`CHECK_MANIFEST_UNAVAILABLE`).

## Documentation-only changes (one rule with CI)

A change set of documentation only builds nothing, in CI and here. Documentation is the repository's own pages
(`README.md`, `CHANGELOG.md`, `CONTRIBUTING.md`, `SECURITY.md`, `TRADEMARKS.md`) and Markdown under `docs/`
(`DOCUMENTATION` in `scripts/ci-changes.mjs`). Markdown elsewhere ships in packages or is checked against the code, so
it counts as source.

- CI: on a pull request, the `changes` job of `ci.yml` runs `scripts/ci-changes.mjs` over the files changed since the
  merge base. When all of them are documentation, `check` runs `pnpm run check:docs` (`check:boundaries`,
  `format:check`, `test:guards`) and the pin check instead of the builds and `check:workspace`, and the distribution
  jobs are skipped. `audit.yml` runs as always. A push to `main` runs everything.
- The gate imports the same `changedFiles` and `classifyChanges` and compares `HEAD` with its merge base with
  `origin/main`. For documentation only, `check:cached` is the bootstrap, `check:boundaries`, `format:check` and the
  two audits, and `test:cached` is the bootstrap and `test:guards`. It prints which it chose and why.

Both run everything when they cannot tell: an empty change set, a failed comparison, no `origin/main`, or a working
tree with uncommitted changes. `ERDEN_GATE_FULL=1 gate` runs the full gate on a documentation-only change.

## `check:cached` (static and distribution checks)

`bootstrap:workspace`, the engine cache for erden-shacl, `check:shacl:engine`, `check:distribution:closure`,
`check:boundaries`, `check:dependency-pins`, `format:check`, `check:package-packs`, `lint`, `typecheck`, and the open-tree
audit of `audit.yml` (`audit`, then `audit-open-tree.mjs . --history --no-containers`, which checks every commit's
emails and message).

## `test:cached` (every test job)

- `ci.yml` `check` job: `test:cli:packed`, `test:cli:archive`, `test:guards`, `test:workspace` (vitest, with
  `ERDEN_REASONER_BIN` set to the cached reasoner).
- `ci.yml` `distribution-linux-arm64` job, on this host's architecture: `test:distribution:clean`,
  `test:distribution:clean:pnpm`.
- `cargo test --release --locked` for `reasoner` and `shacl`, in the pinned toolchains, optimized, because the engines' process tests have wall-clock limits that an unoptimized build overruns on this host, with a shared `CARGO_TARGET_DIR` below the
  cache root. CI does not run these.
- `reasoner-build.yml` and `shacl-build.yml` (they run on pull requests that touch the engines): the determinism request
  sets answered by the glibc and the musl binaries of this host's architecture and compared, the W3C SHACL suite and the
  Core cross-check.

## Excluded, and why

- The reasoner's cross-platform determinism comparison (`determinism.mjs compare`): it needs the answers of all six
  platforms. The gate still answers the request set with this host's binaries (twice each, which must agree).
- The arm64 (other architecture), Windows and macOS legs of `ci.yml`, `reasoner-build.yml` and `shacl-build.yml`: they
  need other hosts or cross-architecture builds. The glibc and musl legs of this host's architecture are included.
- `test:distribution:linux` and `:linux:pnpm`: no CI job runs them on pull requests or main.
- `test:npm:packages`: it needs a release's archives and no pull-request job runs it.
- `release.yml`, `release-canary.yml`, `verify-release.yml`: tag-only or manual, and they publish.

## The engine cache

`scripts/engine-cache.mjs` keeps the engine binaries in `/mnt/fast/cache/erden-engines/<engine>/<key>/` (override with
`ERDEN_ENGINE_CACHE`), shared by every worktree on the host. The directory must exist and be writable by the gate's
user (create it once with `sudo install -d -o <user> /mnt/fast/cache/erden-engines`).

The key is a SHA-256 over: the git objects at HEAD of the engine crate, `Cargo.toml`, `Cargo.lock`,
`rust-toolchain.toml`, `qualification/verify-binary-reproducible.mjs` (flags, layout, builder image),
`qualification/build-from-source.mjs` and `distribution/src/artifacts.js` (the pins), plus the digest-pinned builder
image, the target, the variant (glibc or musl) and a helper version. These are the files CI's cache keys hash, plus the
builder digest. The inputs must be committed: the helper refuses a dirty tree.

- Hit: the files are verified against the entry's manifest and copied where the build puts them
  (`reasoner/source-build/<target>/`, and the platform package's `bin/`), and the script's own `--check` confirms the
  record and the pin. The binary must hash-match the pin in `distribution/src/artifacts.js`; a mismatch is a hard error
  that names the entry to delete. The musl binaries are used in place from the entry, verified the same way.
- Miss: under `flock` on `<key>.lock` (concurrent gates wait, then hit), the repository's official build script runs once
  (`build-from-source.mjs` for glibc, `verify-binary-reproducible.mjs` for musl, both in the pinned container images).
  The result is copied to a temporary directory beside the entry and renamed into place.
