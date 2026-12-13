# Store registrations: per-project lookup

The local package store (`$XDG_DATA_HOME/erden/store/v1`, `erden store path`) keeps one registration per project
generation in `registrations/`. This note is the contract both implementations follow: the TypeScript store in
`packages/project/src/store/operation.ts` and the Rust port, `native-store`, which must match it.

## Layout

The store's layout is unchanged; every released CLI (0.1.0 to 0.3.1) reads a store this one wrote, and the reverse.

| Entry in `registrations/`                                 | Meaning                                                                   |
| --------------------------------------------------------- | ------------------------------------------------------------------------- |
| `<registrationId>.<generationSha256>.json`                | One immutable generation (`erden.store-project-reference/v1`), mode 0444. |
| `.<registrationId>.<generationSha256>.stage-<token>.json` | A generation being published.                                             |
| `.<registrationId>.<generationSha256>.prune-<token>.json` | A generation `erden store prune` is retiring.                             |

`registrationId` is `registrationIdFor(pathStyle, manifestPath)`: SHA-256 of the manifest's canonical absolute path
(on win32, `/` separators and lower case). Every generation's `previous` names the head it replaced, which may be under
another registration ID: the manifest was renamed, changed format, or was chosen with `--config`.

Beside the store, not inside it, is a cache: `<storeRoot>.registration-index/roots-v1.txt` (for the default store,
`$XDG_DATA_HOME/erden/store/v1.registration-index/`; directory 0700, file 0600). Each line is
`<registrationId> <rootKey>`, where `rootKey` is `registrationRootKeyFor(pathStyle, projectRoot)`: SHA-256 of
`erden.store-registration-root/v1\n` followed by the root's canonical path. It sits outside the store root because
every released CLI refuses an entry it does not know inside the store root, `registrations/` and `objects/`, and none
of them lists the store root's parent.

The cache is never needed for correctness. A registration ID is the digest of a manifest path, so the root it maps to
never changes, and a line never goes stale; prune leaves lines in place. A registration ID that is in `registrations/`
but not in the cache is classified by reading one of its files, and then appended. Such IDs come from a released
CLI, or from an install that stopped before appending. A missing, unreadable or malformed cache only costs those
reads. Lines are appended with one `O_APPEND` write each time; readers skip lines that do not parse.

## Which commands read what

`erden store status` and `erden store prune` read every entry, as before. Any corrupt registration, in-flight stage,
prune quarantine or unknown entry anywhere makes status report an issue and prune refuse.

Every other command that touches registrations (`install`, `add`, `remove`, `update`, through the registration
refresh at the end of an install) lists the directory's names and opens only the entries of one project root:

1. the IDs of `join(root, name)` for each of the five manifest filenames discovery accepts
   (`erden.config.json`, `.jsonc`, `.yml`, `.yaml`, `.toml`), and of the selected manifest;
2. the IDs in the listing that the cache maps to this root, after classifying IDs the cache does not know;
3. transitively, the ID of the `previous` link of every generation whose `projectRoot` is this root.

An entry belongs to an ID when the portable form of its name (NFC, case-folded) starts with `<id>.` or `.<id>.`.
Within those IDs, the rules are the old ones: a portable-name collision, an unknown name, a corrupt file, a stage or a
prune quarantine refuses with `STORE_REFERENCE_INVALID` ("The store registration index requires repair before
refresh"), and a predecessor under another root refuses. The head is chosen from those generations exactly as before.
Other projects' files are opened only to classify an ID the cache does not know: once for each ID a released CLI
wrote, and on every lookup for an ID none of whose files authenticates (it proves no root). `erden path` and the other
commands that only read an install do not read registrations.

### Why the directory is still listed

`registrations/` is flat and a file name carries the registration ID but not the root. So finding this root's
generations, and noticing one another process (a released CLI, or a concurrent install under another manifest name)
just wrote, needs the names. The refresh lists the directory at its existing checkpoints: the scan, the boundary
comparison (which now also serves the head's portable-name check, one listing fewer than before), and the per-step
portable-name rechecks of a publication. Each costs a few milliseconds at 2,000 entries.
`bench/store-registrations/run.mjs` measures install time with 0 and 2,000 unrelated registrations. Removing the
listing would take a per-root layout inside the store, which released CLIs refuse.

## Concurrency

What an install writes in the store, and when, is unchanged: stage, then the store-wide administration marker
(`.erden.store-admin.transaction.json`, created by an exclusive link), then the final name. Prune writes only while
it holds that marker. Any change that could alter one project's head is an entry under one of its IDs. The refresh
compares those names and re-reads the head at its boundary, as the whole-directory comparison did before. It also
re-checks that no other ID in the boundary listing maps to this root.

- Two installs of different projects at once never see each other's entries. Their publications still serialize on
  the administration marker: the administration checks stay store-wide, and the loser of the link reports
  `STORE_REFERENCE_BUSY`.
- An install and a prune never write at the same time: an install refuses while prune holds the marker, and prune
  re-checks the digest of every `registrations/` name, which any entry an install added changes.
- The cache is append-only and advisory, so concurrent appends need no lock.

## Migration

None. The first refresh on a store an earlier release wrote reads each registration once to learn its root, and
writes the cache. Older and newer CLIs can share the store in any order:
`packages/project/test/store-registration-compat.test.ts` runs 0.3.1 against a store this code wrote, and the
reverse. Deleting the cache directory is always safe.

## Rust port

`native-store` (branch `rust/store-commands`) must implement the same thing. It uses the same cache path, line format
and `rootKey` derivation, and the same per-project lookup and boundary check for refresh. It classifies unknown IDs by
reading them and keeps the full scan for status and prune. The cross-implementation diff (`bench/cli/diff.mjs`) should
cover a store with unrelated, corrupt and in-flight registrations, and a project registered under a non-default
manifest name.
