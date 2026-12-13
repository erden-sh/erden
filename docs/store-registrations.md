# Store registrations: per-project lookup

The local package store (`$XDG_DATA_HOME/erden/store/v1`, `erden store path`) keeps one registration per project
generation in `registrations/`. This note is the contract both implementations follow: the TypeScript store in
`packages/project/src/store/operation.ts` and the Rust port, `native-store`, which must match it.

## Layout

| Entry in `registrations/`                                 | Meaning                                                                   |
| --------------------------------------------------------- | ------------------------------------------------------------------------- |
| `<registrationId>.<generationSha256>.json`                | One immutable generation (`erden.store-project-reference/v1`), mode 0444. |
| `.<registrationId>.<generationSha256>.stage-<token>.json` | A generation being published.                                             |
| `.<registrationId>.<generationSha256>.prune-<token>.json` | A generation `erden store prune` is retiring.                             |
| `root-<rootKey>.<registrationId>`                         | Index: this root has generations under this ID. Empty file, mode 0444.    |
| `index-v1`                                                | Index: every ID that needs a root entry has one. Empty file, mode 0444.   |

`registrationId` is `registrationIdFor(pathStyle, manifestPath)`: SHA-256 of the manifest's canonical absolute path
(on win32, `/` separators and lower case). `rootKey` is `registrationRootKeyFor(pathStyle, projectRoot)`: SHA-256 of
`erden.store-registration-root/v1\n` followed by the root's canonical path. Every generation's `previous` names the
head it replaced, which may be under another registration ID: the manifest was renamed, changed format, or was
chosen with `--config`.

## Which commands read what

`erden store status` and `erden store prune` read every entry, as before. Any corrupt registration, in-flight stage,
prune quarantine or unknown entry anywhere makes status report an issue and prune refuse. They check that index
entries are empty regular files and do not count them as registrations.

Every other command that touches registrations (`install`, `add`, `remove`, `update`, through the registration
refresh at the end of an install) lists the directory's names and opens only the entries of one project root:

1. the IDs of `join(root, name)` for each of the five manifest filenames discovery accepts
   (`erden.config.json`, `.jsonc`, `.yml`, `.yaml`, `.toml`), and of the selected manifest;
2. the IDs of this root's index entries, `root-<rootKey>.*`;
3. transitively, the ID of the `previous` link of every generation whose `projectRoot` is this root.

An entry belongs to an ID when the portable form of its name (NFC, case-folded) starts with `<id>.` or `.<id>.`, and
to a root when it starts with `root-<rootKey>.`. Within that set, the rules are the old ones: a portable-name
collision, an unknown name, a corrupt file, a stage or a prune quarantine refuses with `STORE_REFERENCE_INVALID`
("The store registration index requires repair before refresh"), and a predecessor under another root refuses. The
head is chosen from those generations exactly as before. Entries of other projects are never opened. `erden path`
and the other commands that only read an install do not read registrations.

Listing names still costs a little per entry: the refresh re-lists the directory at each of its existing checkpoints
(portable-name checks, the boundary comparison), a few milliseconds per listing at 2,000 entries.
`bench/store-registrations/run.mjs` measures install time with 0 and 2,000 unrelated registrations.

The five default filenames and the selected manifest cannot name every ID a root has had: `--config` accepts any
filename with a manifest extension. The root entries close that gap. Publication writes
`root-<rootKey>.<registrationId>` before the stage whenever the ID is not one of the five defaults, so no generation
under such an ID is ever visible without its root entry.

## Migration

A store written before this change has no `index-v1`. The first registration refresh to find it missing reads every
generation, stage and prune quarantine once, writes the root entry of each one whose ID is not a default, and then
writes `index-v1`. It skips a file it cannot decode, which proves no root; status and prune still refuse that file.
Each write is idempotent (`wx`, or accept an existing empty file), so an interrupted migration simply runs again.

An earlier release refuses a `registrations/` directory that holds an index entry ("An unknown registration entry
requires repair"). After this release has touched a store, an older release cannot use that store until the index
entries are removed. The index is only a lookup aid: deleting `index-v1` and every `root-*` entry restores the old
layout, and the next refresh by this release builds the index again.

Prune leaves root entries in place. An entry whose ID has no generation left costs one name comparison and nothing
else; a later release may retire such entries inside the prune transaction.

## Concurrency

Writers follow one protocol. Root entry (when needed) and stage first, then the store-wide administration marker
(`.erden.store-admin.transaction.json`, created by an exclusive link), then the final name. Prune writes only while
it holds that marker. So every change that could alter one project's head creates, renames or removes an entry the
project's lookup owns. The refresh compares that set of names and re-reads the head at its boundary, as the
whole-directory comparison did before.

- Two installs of different projects at once never see each other's entries. Their publications still serialize on
  the administration marker: the administration checks stay store-wide, and the loser of the link reports
  `STORE_REFERENCE_BUSY`.
- An install and a prune never write at the same time: an install refuses while prune holds the marker, and prune
  re-checks the digest of every `registrations/` name, which any entry an install added changes.

## Rust port

`native-store` (branch `rust/store-commands`) must implement the same thing. Same layout, the same `rootKey`
derivation, the per-project lookup for refresh, the full scan for status and prune, the one-time migration, and root
entries written before the stage. The cross-implementation diff (`bench/cli/diff.mjs`) should cover a store with
unrelated, corrupt and in-flight registrations, and a project registered under a non-default manifest name.
