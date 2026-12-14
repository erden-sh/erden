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

Beside the store, not inside it, is a cache: `<storeRoot>.registration-index/manifests-v1.jsonl` (for the default
store, `$XDG_DATA_HOME/erden/store/v1.registration-index/`; directory 0700, file 0600). Each line is the JSON array
`["<registrationId>","<pathStyle>","<manifestPath>","<name>","<dev>","<ino>","<size>","<mode>","<mtimeNs>","<ctimeNs>"]`
(all strings): the manifest a registration ID was derived from, and the proof, a file of that ID (`<name>` in
`registrations/`) that decoded, with its identity as `lstat` reported it then. It sits outside
the store root because every released CLI refuses an entry it does not know inside the store root, `registrations/` and
`objects/`, and none of them lists the store root's parent.

A line proves itself. It is used only when `registrationIdFor(pathStyle, manifestPath)` is the line's ID, so a stale,
swapped, truncated, corrupt or forged line either names the true manifest of its ID or is skipped: claiming a wrong
manifest would take a SHA-256 preimage. The manifest fixes the project root (the marker decoder requires a
registration's root to be its manifest's directory), and the ID is in every file name, so nothing a line says goes out
of date, and prune leaves lines in place.

A line saves the read only while its proof holds: the named file is in the listing and an `lstat` of it gives the same
device, inode, size, mode, mtime and ctime. Registration files are written once and never changed in place, and any
change to one (rewritten, replaced, chmod, a link added or removed) changes its ctime or inode, so a file whose identity still matches still decodes (on a file system whose timestamps are as coarse as a second, a
same-size rewrite within that second could keep a stale proof; it would only skip a warning, as a forged proof would). When the proof does not hold, the ID's files are read exactly as with no cache, and a line
with the new proof is appended. So whether an ID has a readable file, the only thing the cache answers, gets the same
answer with or without it. A forged proof (only the user can write the cache) could at most suppress the warning about
another project's unreadable registration; it changes no outcome. Lines with no proof or a malformed one are skipped
(prune still leaves lines in place (a rewrite keeps only the IDs still in `registrations/` once the file has many
more lines than that). The cache is read and written only through a directory and file that are not links, belong to
the user and are not group- or world-writable (compared by identity after opening, `O_NOFOLLOW` where the platform has
it); anything else reads as no cache. The cache is written only where a change can be made through the directory itself:
on Linux, the directory is opened once without following a link, checked, and every create, rename and cleanup goes
through `/proc/self/fd/<fd>` (checked to name that directory) and only while its path still names it; after a failed
check nothing is touched. Node has no `openat`, so on macOS and Windows a check and a later pathname change could be
redirected by a directory swapped in between; there the cache is only read, with the same checks, and never created,
changed or removed. Outcomes are the same on every platform; those platforms read other projects' registrations on
each refresh, as with no cache. A file over 32 MiB cannot be read, so the next scan replaces it with what it learns. Lines are appended with
one write; a torn line does not parse and is skipped.

## Which commands read what

`erden store status` and `erden store prune` read every entry, as before. Any corrupt registration, in-flight stage,
prune quarantine or unknown entry anywhere makes status report an issue and prune refuse.

Every other command that touches registrations (`install`, `add`, `remove`, `update`, through the registration
refresh at the end of an install) lists the directory's names once, learns whose each registration ID is, and opens
and authenticates only this project root's entries:

1. Every ID in the listing gets its manifest from the cache when the line's proof holds (one `lstat`), else by reading
   its files until one decodes under that ID (a generation, a prune quarantine or a stage; any decodable file of the ID
   names its manifest), which is then appended to the cache with that file as its proof. Other projects' files are read
   only for an ID the cache cannot prove: once per ID, and again only after one of its files changes.
2. This root's IDs are the five default manifest names' (`erden.config.json`, `.jsonc`, `.yml`, `.yaml`, `.toml`), the
   selected manifest's, and every ID whose manifest is in this root (chosen with `--config`, renamed or removed since).
   Every `previous` link of this root's generations adds its ID too, so a predecessor under another root refuses as
   before. An ID the invocation does not compute counts as this root's only once one of its files is read and decodes:
   an ID the cache names but none of whose files can be read is treated exactly like an ID nothing names (step 3), so
   its entries take part in no check, the portable-name collision check included.
3. An unreadable or corrupt registration file counts as this project's only when its ID is one this invocation can
   compute: the five default manifest names' in this root and the manifest named by `--config`. There it refuses as
   before. Every other unreadable entry (a corrupt generation, an unknown name, or a stage or prune quarantine that does
   not decode) is ignored, with a one-line warning on stderr naming the file and pointing at `erden store status`. The
   cache never decides how an unreadable file is treated: it only saves reading files that can be read.

An entry belongs to an ID when the portable form of its name (NFC, case-folded) starts with `<id>.` or `.<id>.`.
Within the IDs this invocation computes, the rules are the old ones: a portable-name collision, an unknown name, a
corrupt file, a stage or a prune quarantine refuses with `STORE_REFERENCE_INVALID` ("The store registration index
requires repair before refresh"). Under this root's other IDs, a stage or quarantine that decodes still refuses as
busy, and a portable-name collision still refuses. The head is chosen from those generations exactly as before. `erden path` and the other commands that only
read an install do not read registrations.

The outcome of a refresh (success or refusal, its code, the generation written and its `previous`) is the same with
the cache present, absent, stale or garbage, and on every platform, and so are the warnings about ignored registrations;
only the time differs.
`packages/project/test/store-registration-scope.test.ts` checks this with a property test that damages the cache
between refreshes (deleted, truncated, corrupted, swapped, duplicated, forged and garbage lines, a stale proof, a deleted file),
sometimes corrupts a registration of either project, and compares every outcome and every warning of a store that writes the cache
(Linux) and one that only reads it (macOS, Windows) with a store that has no cache.

Residual risk: a project registered only under an unusual `--config` name whose head later becomes corrupt. A
default-manifest install cannot tell that file is this project's, so it ignores it with the warning and starts a new
history (`previous` is null); an install naming that manifest with `--config` still refuses. `erden store status`
reports the corrupt file either way.

### Why the directory is still listed

`registrations/` is flat and a file name carries the registration ID but not the root. So finding this root's
generations, and noticing one another process (a released CLI, or a concurrent install under another manifest name)
just wrote, needs the names. The refresh lists the directory at its existing checkpoints: the scan, the boundary
comparison (which now also serves the head's portable-name check, one listing fewer than before), and the per-step
portable-name rechecks of a publication. Each costs a few milliseconds at 2,000 entries.
`bench/store-registrations/run.mjs` measures install time with 0 and 2,000 unrelated registrations (on one Linux
host under load: a repeat install took 767 and 971 ms, one that registers a new generation 801 and 1,168 ms, and the
first install, which reads every unrelated registration once, 1,686 ms; checking the proofs, 64 `lstat` calls at a
time, costs about 90 ms of that at 2,000). Removing the
listing would take a per-root layout inside the store, which released CLIs refuse.

## Concurrency

What an install writes in the store, and when, is unchanged: stage, then the store-wide administration marker
(`.erden.store-admin.transaction.json`, created by an exclusive link), then the final name. Prune writes only while
it holds that marker. Any change that could alter one project's head is an entry under one of its IDs. The refresh
compares those names and re-reads the head at its boundary, as the whole-directory comparison did before. It also
re-checks that no other ID in the boundary listing maps to this root (confirmed by reading one of its files).

Publication is a compare-and-swap. After linking the administration marker and before linking its generation, an
install recomputes this root's current head from every readable registration (the computed IDs, every ID whose
manifest is in this root, by the cache or by reading, and the `previous` links). If that head is not the predecessor
its generation names, it rolls its publication back and refuses with `STORE_REFERENCE_BUSY`; running the command again
builds on the new head. Without this, two installs of one project under different manifest names could both publish
with the same predecessor and fork the history: one that scanned before the other's stage existed, or (now that an
unreadable stage of an ID the invocation does not compute is skipped) while it was still empty. The race existed with
the whole-store scan too, for two installs that both scanned before either wrote its stage;
`store-registration-scope.test.ts` stops one install before each of its store calls, runs the other to completion,
and checks that there is never more than one current head and that both manifests install again afterward.

Two installs with the same manifest and lock build the same generation, so the same final name. If the other one
published it first, the compare-and-swap finds this very generation as the head: the install retires its own stage
and administration marker and reports the head as found (`hit`). Recovering an interrupted publication accepts a
final of its generation that it did not link (another inode, with the generation's bytes, checked against the marker):
a link of its own would have given the final its stage's inode, and no other process removes a final while the marker
is active, so that publication never linked. Its stage (if still there) and marker are removed and the final is left
alone. Recovery needs nothing the previous attempt may have removed, so it can be killed at any step and run again:
`store-registration-scope.test.ts` kills such an install at each of its 202 store calls after it holds the marker,
recovery included, and checks that the next refresh of the project and of another one succeeds and leaves nothing
behind, and that a final of that name with other bytes is still refused. Before this, the loser kept the marker and every refresh in the store, of any project,
refused with `STORE_ROLLBACK_UNSAFE` until the marker was removed by hand (on main as well, through the failed link).

- Two installs of different projects at once never see each other's entries. Their publications still serialize on
  the administration marker: the administration checks stay store-wide, and the loser of the link reports
  `STORE_REFERENCE_BUSY`.
- An install and a prune never write at the same time: an install refuses while prune holds the marker, and prune
  re-checks the digest of every `registrations/` name, which any entry an install added changes.
- The cache is append-only and self-verifying, so concurrent appends need no lock.
- An install interrupted between writing its administration stage and linking it as the active marker no longer
  blocks every project: once the stage has not changed for 10 minutes (a live publication links it a moment after
  writing it), the next refresh links it as the active marker, which is the state of a publication interrupted after
  its link, and recovers it as before. A younger one still reports `STORE_REFERENCE_BUSY`; a stage that does not
  decode was never complete, so no process can link it, and it is removed.

### One project: the install lock

Two commands that change one project (`install`, `add`, `remove`, `update`) never run at the same time. Each holds
`.erden.install-lock.json` in the project root from reading the manifest and `erden.lock` until its install is
registered and materialized, and refuses while another holds it with `INSTALL_PROJECT_BUSY`: "another erden install is
running in this project; run it again when it finishes". A refused command has read and written nothing. Without it,
an install that had read an older `erden.lock` could register it as the successor of a newer install's generation, or
materialize it over the newer `.erden`, and then fail its final revision check, leaving both behind (on main as well).

The lock holds `{"format":"erden.project-install-lock/v1","token","pid","hostname","host","boot","start","since"}`;
the token is the lock's nonce. It is written whole to a file of its own (`.erden.install-lock.json.<token>.new`) and
then linked to its name, which fails if the name exists, so the lock never exists without its whole record; if the
record cannot be written (for example `ENOSPC`), the file of its own is removed and nothing else is left.

Who holds it. `host`, `boot` and `start` say whether the holder still runs, and where they cannot prove it they are
null. "Provably this host" means, per platform:

- Linux: the same `/etc/machine-id`, the same process-ID namespace (`/proc/self/ns/pid`), the same time namespace
  (`/proc/self/ns/time`: `/proc` shows start times with the reader's boot-time offset, so readers in two time
  namespaces disagree on a live process's start time) and the same kernel boot ID,
  each read from a `/proc` that is this process's own namespace's: `/proc/self` must name `process.pid`, and so must
  the process-ID field of `/proc/self/stat` (in a PID namespace that sees an ancestor's `/proc`, process IDs there are
  the ancestor's, so nothing read there about a process ID of this namespace is trusted; a `/proc` mounted from another
  mount or PID namespace fails the same check). The namespace keeps two
  containers that share a machine ID, or a container and its host, from comparing process IDs. A machine ID can be
  cloned (two machines made from one image sharing a project), so another boot ID is not taken for a reboot: it may be
  a clone that still runs. `start` is the process's start time, field 22 of `/proc/<pid>/stat`. Without a machine ID,
  time namespace, boot ID or start time, or with a foreign `/proc`, the host is null.
- macOS and Windows: nothing here proves the running system's identity (a host name can be shared), so the host is
  null. A check like Linux's would need a boot identity and each process's start time, which Node.js does not expose
  there (it would mean running `sysctl`, PowerShell or WMI and trusting their output), and `process.kill(pid, 0)`
  alone cannot tell a reused process ID from the holder, nor a cloned machine (the same `MachineGuid` or host name)
  from this one. So it stays closed: every lock left by a killed command is refused, naming it, and removed by hand.
  The tests state this: where Linux takes a killed install's lock over, macOS and Windows expect the refusal naming
  `.erden.install-lock.json`, then the install after a person removes it.

Taking over goes by liveness alone, never by age. A lock is taken over only when its holder is provably gone: provably
this host, and no process of its ID (`kill(pid, 0)` fails with `ESRCH`). `/proc` can only make a command refuse
more, never take over: a process of that ID whose start time is the recorded one is alive, and one whose start time
differs or cannot be read is unknown, since a different start time may be a reused ID or a `/proc` that shows another
namespace's view (with equal process-ID numbers, an ancestor's `/proc` can pass the `/proc/self` checks). So a
process ID reused after a crash leaves the lock to be removed by hand. A live process is never taken over, however
long it is suspended or slow. A lock whose holder is not provably on this host (another machine, another boot of this machine ID,
macOS, Windows, a foreign `/proc`) or whose record cannot be read is never taken over automatically: the command
refuses with `INSTALL_PROJECT_BUSY`, naming the process, the host and since when it holds the lock, and saying to
remove `.erden.install-lock.json` once that process is known to have stopped. So on macOS and Windows, after a
reboot on Linux, and when the crashed command's process ID has been reused, a lock left by a command that crashed is
removed by hand. No heartbeat is needed: nothing reads the
lock's age.

Taking over. A lock is removed only by its holder or by the one taker holding the top claim of that very lock, and
nothing is ever renamed over it, so the lock path changes only when the one process allowed to remove its file does
so. A taker that judged a lock gone publishes a claim `.erden.install-lock.json.t<nonce>.claim-<level>` the same way
(whole record, then a link that fails if it exists), with `<nonce>` that of the judged lock. If claims of that lock
exist, the taker takes the next level only if the top claim's holder is gone by the same rule, and is refused
otherwise; a claim of another host is never passed automatically. Holding its claim, it re-reads the lock and removes
it only if it is still the file it judged (device, inode, mtime and nonce); the judged file never comes back (a new
lock is a new file), so every claim of that lock is then garbage and the taker removes them all, and creates its own
lock as usual. Levels are not bounded, so takers that crash one after another never exhaust them. A new holder also
removes claims of any other lock, and the record files (`.new`) of writers that are gone or that are 10 minutes old (a
crash while writing leaves no record to tell; removing one still in use only fails that acquisition). A record file it
cannot read (another user's, say) is judged by its age alone, and one it cannot remove is left; if anything after
linking the lock fails (removing its own record file, the sweep), the lock is removed as a release removes it before
the error is reported. A lock or claim that cannot be read (`EACCES` or any other read error) has an unknown holder:
the command refuses with `INSTALL_PROJECT_BUSY`, naming that file.

A holder checks that the lock path still names its file with its nonce before every irreversible step: every
dependency-state recheck and write (before writing the manifest and `erden.lock`, before registering in the store,
before materializing `.erden`), and at release, which removes the lock only if it is still its own. A command that lost
its lock stops with `INSTALL_PROJECT_BUSY`. With the liveness rule only a person removing the lock by hand can take it
from a live holder.

Why not a tombstone. Taking over by renaming the lock to a tombstone, checking the tombstone, and putting back a live
lock moved by mistake (`link`, which never clobbers) leaves a gap: with three commands, A judges the dead lock
abandoned; B takes it over, creates its lock and passes its check; A renames B's lock away; C creates a lock in the gap
and passes its check; B and C both take their irreversible step. A check before a step cannot close that, since the
check and the step are separate calls. `install-lock-model.test.ts` finds this counterexample.

The protocol is written as step functions that yield one filesystem call at a time; the real lock runs them on the
filesystem, and `install-lock-model.test.ts` runs them on an in-memory one and enumerates every interleaving of the
commands' calls, a crash of any command before any call, a command suspended for good (alive, never taking another
step; one resumed after any number of other steps is just another interleaving), the clock jumping 11 minutes at any
point (every running command resumes after that long, and the record files written before are old, so a suspended
writer's record file is removed under it), and a failed record write, merging interleavings that reach the same files and the same call results. Each command acquires,
checks and takes an irreversible step (a step of its own, after the check), and releases. It checks that no two
commands take overlapping check-and-step windows, that whatever remains once all have finished, crashed or been
suspended belongs to a crashed or suspended one, and that a new command then acquires and releases and leaves nothing,
unless a suspended command still holds a file. A holder is gone exactly when it crashed. Scenarios: a free project (with
crashes, suspensions, write failures and the clock jump), a dead holder (with crashes and suspensions; with the clock
jump), a dead holder past two claims of dead takers, another host's lock (always refused, never removed), and three
commands with at most two preemptions.

The name starts with neither `.erden.dependencies.` nor `.erden.stage-`/`.erden.backup-`, so released CLIs, which do
not know the lock, ignore it (and do not take it). `erden pack` never ships the lock or its claims: like `.erden/`, they
are always excluded from a package (`isAlwaysExcludedPackagePath`), so one left by a stopped install is not packed. Residual risk: a released CLI, or a hand edit of the manifest or
`erden.lock` during an install, is not serialized; the install's final revision check then fails as before, and the
registration and `.erden` it wrote stay until the next install. Two Linux machines cloned while running (sharing a
machine ID and boot ID) are taken for one. `project-install-lock.test.ts` stops an install before it registers and before it materializes, and checks that
another install and a dependency change are refused without a trace, that the first completes with a consistent
registration and `.erden`, that a taker or a releasing holder suspended past ten minutes is never taken over, that
sixteen claims of crashed takers are passed, that another boot, macOS, Windows and a foreign `/proc` are never proven
gone, that an unreadable record file does not block, and the crash, claim, write-failure and other-host rules.

## Migration

None. The first refresh on a store an earlier release wrote reads one file of each registration ID to learn its
manifest, and writes the cache. Older and newer CLIs can share the store in any order:
`packages/project/test/store-registration-compat.test.ts` runs 0.3.0 and 0.3.1, built from their tags by
`scripts/build-released-cli.mjs`, against a store this code wrote, and the reverse; the gate and CI build them first
and fail rather than skip without them. 0.2.x has the same registrations and store-root handling but pins another
reasoner than this tree, so it is not run. Deleting the cache directory is always safe.

## Rust port

`native-store` (branch `rust/store-commands`) must implement the same thing: the same cache path and line format,
verified the same way (a line counts only when the ID is the digest of its manifest path and its proof still matches
the named file's `lstat`), the same per-project
lookup, the same rule for unreadable registrations (refuse under an ID the invocation computes, otherwise ignore with
the warning) and boundary check for refresh, the same recovery of an abandoned administration stage,
and the full scan for status and prune. It must also take the project install lock (same file, record, claims and liveness rule, and the ownership check
before each irreversible step) around every command that changes a project, and report `INSTALL_PROJECT_BUSY`. The cross-implementation diff (`bench/cli/diff.mjs`) should cover a store with
unrelated, corrupt and in-flight registrations, a project registered under a non-default manifest name, and a damaged
cache.
