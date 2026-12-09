# Engine pins

The repository pins its engine binaries by hash: `reasoner/qualification/mint.json`, the platform packages under
`reasoner/*/` and `shacl/*/`, the resolver anchors (`*/distribution/src/artifacts.js`) and
`shacl/qualification/binary-reproducibility.json`. A source change to an engine makes different binaries, so its pins go
stale and CI refuses ("built X, not the pinned Y").

## Changing an engine

1. Change `reasoner/` or `shacl/` (sources, `Cargo.toml`, `Cargo.lock`, build flags) and open a pull request.
2. The **engine-mint** workflow starts by itself. It builds both engines for the six targets on native runners, twice
   each, runs the determinism check, and compares the result with the committed pins. A newer push cancels the older mint.
3. When it finishes, in a checkout of the branch: `pnpm engine:apply-mint --pr <number>` (the number is found from the
   branch if you leave it out; `--run <id>` names a run directly). It downloads the `engine-mint` artifact with `gh`,
   accepts only pin files, writes them and regenerates `pnpm-lock.yaml`.
4. Commit and push: `git add -A reasoner shacl pnpm-lock.yaml && git commit -m "chore(engine): pin the minted engines" && git push`.
   CI runs normally on that commit. It does not mint again, because only pin files changed and they match the source.

Fork pull requests work the same way: the artifact is on the run in this repository's Actions tab.

Nothing commits for you. A push made with the workflow's `GITHUB_TOKEN` does not start workflows, so CI would never run
on it, and a token that would is a new secret.

## Working locally before the mint

`pnpm engine:unpin` returns the reasoner to the unpinned state (anchors null, no mint record or platform packages), so it
builds without a pin to match. Do not commit that state; apply the real pins afterward. erden-shacl has no unpinned
state: use the mint.

## Releases

Unchanged. A release dispatch of `release.yml` mints the engines when the pins are not this checkout's build (it reuses
the same build and `engine-pins.yml` jobs), and otherwise builds the archives from the pinned engines.

## When it fails

- "the engine sources changed, so the committed engine pins are stale": the steps above.
- No engine-mint run on your pull request: it runs only when files under `reasoner/` or `shacl/` change. Pass `--run`.
- The artifact is gone: runs keep artifacts for 90 days. Push again to mint again.
