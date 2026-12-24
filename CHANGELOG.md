# Changelog

Changes to the `erden` CLI that a user or a script can see. Each release's notes on the
[releases page](https://github.com/erden-sh/erden/releases) have the full story.

## Unreleased

### Added

- **Telemetry names the path that answered `erden check`.** A `check` event now carries `checkPath`: `native` when
  the native gate produced the result (its integrity refusal included), `legacy` when the Node.js check ran (every
  fallback included). Other commands, and checks that stop before either path runs, send no such field. The event
  keeps its schema, `erden.telemetry-event/v1`; [docs/telemetry.md](docs/telemetry.md) lists it.
- **`erden check` uses the native gate by default, and `erden check-native`.** `erden check` now decides with the
  native gate (`erden-gate`) where it can: one `erden.config.json` project with Turtle shapes, asserted competency
  questions, no dependencies and the default limits. Where it cannot (no gate on this machine, a project outside
  what the gate covers, or no cache directory for it), it runs the legacy check silently. A refusal about the engines' integrity, or a gate failure
  it does not classify, fails the check (`CHECK_NATIVE_GATE_REFUSED`) and is never retried. This is the `nativeGate`
  future flag, now on by default: turn it off for a project with `"futureFlags": { "nativeGate": false }` in the
  manifest, or for one run with `ERDEN_FUTURE_FLAGS=nativeGate=false`. When the flag is set on explicitly (in the
  manifest or the environment), a fallback to the legacy check writes one note on standard error. Both paths write
  byte-identical reports apart from the fields that name the command that ran. The native path does not write the
  entailment cache, so an `erden query` after a check by the native gate reasons again. `erden check-native` takes
  the arguments of `erden check` and always uses the native gate, failing where it cannot. `ERDEN_NATIVE_GATE` names
  the gate binary; a source checkout's release build is found by itself. The native check keeps two things of its
  own, used by nothing else and safe to delete: the engines it has verified against their pins, so it need not hash
  them on every run, in `engines/` of the CLI's settings directory (`$XDG_CONFIG_HOME/erden/engines/`, or
  `~/.config/erden/engines/`), and its proof cache in `~/.cache/erden-native-gate/`
  (`$XDG_CACHE_HOME/erden-native-gate/`).
- **The `futureFlags` manifest field.** An optional map from flag name to `true` or `false` that switches behavior
  planned to become, or that has just become, the default. The one flag this release knows is `nativeGate`, on by
  default: `"futureFlags": { "nativeGate": false }` makes `erden check` run the legacy check, as
  `ERDEN_FUTURE_FLAGS=nativeGate=false` does. `ERDEN_FUTURE_FLAGS` wins whenever it names the flag, so
  `ERDEN_FUTURE_FLAGS=nativeGate` turns it on for one run whatever the manifest says. A name must match
  `^[a-z][A-Za-z0-9]*$` and a value must be a boolean; anything else is a manifest error. A well-formed name this
  release does not know is accepted, so a manifest that sets a newer release's flag still parses, and the new
  `erden lint` rule `erden/unknown-future-flag` warns about it. The field is read from CLI 0.4.0, so a manifest that
  sets it declares `"requires": { "cli": "0.4.0" }`. Flags change no check result and no package identity; the JSON
  Schema and every manifest format carry them.
- **The `license` manifest field.** The license a project is published under, as an SPDX license expression like
  npm's and Cargo's `license`: `"license": "CC-BY-4.0"`, `"MIT OR Apache-2.0"`, `"Apache-2.0 WITH LLVM-exception"` or
  `"LicenseRef-<name>"` for a license the [SPDX list](https://spdx.org/licenses/) does not have. It is optional, kept
  exactly as written, and at most 256 bytes. Anything else is a manifest error that suggests the closest valid
  expression where there is one, for example `"mit" is not an SPDX license expression; did you mean "MIT"?`, and
  points at the line in every manifest format. The registry shows the license on the release page and the share card.
  The field is read from CLI 0.4.0, so a manifest that sets it declares `"requires": { "cli": "0.4.0" }`; the JSON
  Schema and every manifest format carry it.
- **Errors you can recover from.** Every failure of every command prints, under its unchanged first line, the cause in
  one line, the fix as numbered steps with the exact command, and the address of its advisory page
  (`https://erden.sh/docs/errors/<code>`). With `--json`, a failure is one `erden.error/v1` line on standard error;
  standard output keeps only a command's result. A manifest can say which CLI release it needs with `requires.cli`;
  an older CLI stops with that release and the upgrade command instead of refusing a field it does not know. The
  first release that reads `requires` is 0.3.0.
- **`erden query [project-dir]` queries a local project.** Full SPARQL 1.1 (no `SERVICE`, no updates) over the
  project's sources and its installed dependencies, in the same Oxigraph engine as competency questions and the
  registry. Answers are entailed (what the files imply under Erden's reasoner) when the project's reasoning succeeds,
  else asserted (what the files say), and always say which, with the W3C entailment regime IRIs. They work on a broken
  project: sources that do not parse, missing dependencies and a refused or inconsistent reasoning run each make the
  answer partial, and the answer names what is missing. Output as a table, W3C SPARQL JSON, CSV or TSV, or Erden's
  `erden.local-query-result/v1` envelope (`--json`). `--regime asserted|entailed`, `--timeout`, `--allow-incomplete`.
  See [docs/query.md](docs/query.md).
- **`--registry-compatible`.** A local query the registry's query language would refuse gets a warning that names
  the registry's reason; `--registry-compatible` refuses it instead, so a script can check a query before running it
  on a release.
- **Entailment cache.** `erden check` and `erden query` keep the last proof-checked inferences of a project, by a
  digest of the reasoner and the exact sources, in `~/.cache/erden/entailments/v1` (`XDG_CACHE_HOME`; on Windows
  `%LOCALAPPDATA%\Erden\cache\entailments\v1`), so a query after a check does not reason again. It is safe to delete.

- **Competency questions on their own: `erden query --questions [<id-or-path>…]`.** Runs the project's questions, or
  those named, without the rest of the check, each with its rows, expectation, verdict and regime.
- **`# @regime asserted|entailed`** in a question's header picks its regime (entailed when absent).
- **Expected results files.** `# @expect results <file>` compares the answer with a W3C results file (`.srj`,
  `.json`, `.csv`, `.tsv`), as a set or, with a top-level `ORDER BY`, a sequence; `# @expect contains <file>` checks
  that it holds at least those rows. `erden check` reads them too.
- **One named graph per source.** Questions and local queries can read `urn:erden:source:<source-id>`, which holds what
  one source file asserts.
- **`erden lint [project-dir]` checks how a project is packaged.** Thirteen named rules, each with a default severity:
  every `owl:imports` must name the project or a dependency the manifest declares
  (`erden/import-without-dependency`), the manifest's `canonicalIri` must be an `owl:Ontology` in the sources, and
  warnings cover transitive and unused dependencies, version IRIs that disagree with the release, terms outside the
  owned prefixes, and undeclared, mismatched or unused prefixes. Each finding has a file, a line and a fix. Output is
  human-readable or `erden.lint-report/v1` (`--json`), and lint exits 1 when a rule at severity `error` has a finding.
  `--release-version <version>` checks the version statements against the version you are about to publish. Rules
  that need the installed dependencies are skipped, and listed with the reason, until `erden install` has run. The
  registry runs the same rules on every publication; for now it records their findings and refuses nothing.
- **Two new optional manifest fields, `lint` and `provides`.** `lint.rules` sets a rule's severity (`off`, `warn` or
  `error`), and `lint.allowedImports` accepts an import that no declared dependency provides, with the reason. Lint
  reports every such exception. `provides` lists other IRIs under which the package's ontology may be imported, such
  as the file URL an upstream imports it by. CLI 0.2.x and earlier refuse a manifest with either field, for the
  project and for a dependency, with the `unknown-field` advisory.
- **Erden revisions of mirrored versions: `<upstream>+erden.N`.** A version with `+erden.N` build metadata, such as
  `3.0.1+erden.1`, is a release of its own, ordered after `3.0.1` and before `3.0.2`, so a mirror can keep the upstream
  version and still publish fixes. A range such as `3.0.1` or `^3.0.1` accepts `3.0.1+erden.2`, and the newest
  revision wins; an exact version with build metadata pins that one revision. A new release with any other build
  metadata is refused.

### Changed

- **`erden telemetry status` says when a run sends nothing because it is off a terminal.** With telemetry on, a
  status run whose standard output or standard error is not a terminal adds a line saying that such a run sends
  nothing, so a script or an agent reading "enabled" is not misled about its own runs.
- **The bundled Node.js runtime is 26.15.1.** The release archives ship Node.js 26.15.1 LTS instead of 26.13.1, so
  they carry the fixes of the Node.js 26.15.0 security release (17 CVEs, several in TLS certificate checks), and
  `erden doctor` requires 26.15.1. The arm64 musl archive's runtime now comes from the Node.js Alpine 3.24 image.
- **`erden` now starts through a small native launcher.** On Linux and macOS, the archive's `bin/erden` is a native
  executable that answers `erden --version` and `erden help` itself (and on linux-x64, `erden check` by the native
  gate, unless `nativeGate` is turned off) and starts the CLI's Node.js runtime, which moved to `lib/erden-node`, for
  everything else. Install, upgrade and commands are unchanged. Windows keeps `bin\erden.exe` as the single executable it was.
- **Release builds now send anonymous usage telemetry, as documented.** Since 0.2.0 the single executable
  (`bin/erden`) of the release archives and of the npm packages ran commands without the session that `erden --help` and
  [docs/telemetry.md](docs/telemetry.md) describe, so they sent no telemetry, never printed the first-run notice and
  never printed the update notice, and their registry requests did not carry the `erden/<version> (<os>; <arch>)`
  User-Agent. They now do all of it, for runs a person watches: telemetry runs only when standard output and standard
  error are both terminals and no CI service is detected, so a run whose output a program, an AI agent or a pipe
  captures sends nothing and does not use up the notice (a script started from a terminal shares it, and counts). The first such run after updating without `--json` prints the notice on standard error and sends nothing; later
  runs each queue one event, which a background process sends. Telemetry stays off with
  `erden telemetry disable`, `ERDEN_TELEMETRY_DISABLED=1` or `DO_NOT_TRACK=1`, and in CI. The once-a-day update check
  and notice run only when standard output and standard error are terminals, and `ERDEN_NO_UPDATE_NOTIFIER=1`,
  `NO_UPDATE_NOTIFIER=1`, `DO_NOT_TRACK=1` or a CI service turns them off. Builds from source still send nothing.

- **Check reports name axioms and inferences by their content.** An axiom id is `axiom:` and the SHA-256 of its
  semantic content and source id, without the source file's digest, so a comment or an unrelated edit no longer
  changes it. An inference id is `inferred:` and the SHA-256 of its rule, sorted premise ids and conclusion, where it
  was `inferred:<n>` in the order the reasoner found it, so one new inference renumbered every later one. Each
  inference's `premiseIds` and `justificationDigest`, and the report's `reasoning.inputDigest` and `requestId`,
  follow from those ids; a lemma of a Horn answer is named `lemma:` and the SHA-256 of its rule, premises and
  conclusion. The report schema stays `erden.check-report/v1`: its id fields were opaque identifiers before and are
  now. A script that compared ids across CLI releases sees them all change once. Entries of the entailment cache
  written by an older CLI are no longer read (`erden.entailment-cache/v2`); the next check or query writes them
  again.

- A check of IOF Core (Industrial Ontologies Foundry, release 202603), alone or beside the IOF Supply Chain ontology,
  no longer makes the reasoner hold more than 16 GB within 25 s until the operating system kills it. BFO's chain
  `has occurrent part ∘ has participant ⊑ has participant` closes with its own target, and for such a chain the
  reasoner's `chain-forall` rule applied to its own conclusion without end. The rule now stops where the next
  conclusion adds nothing; when it cannot, the check is refused at once as `recursive-property-chain`, naming the
  chain axiom, instead of running out its budget.
- **The reasoner has a memory budget**, `ERDEN_REASONER_MAX_MEMORY_BYTES` (4 GiB unless set; 16 MiB to 64 GiB). The
  worker process counts what its heap holds and stops itself at the budget, and the check is refused within moments
  as `budget-exhausted` with the diagnostic `memory-budget`, which names the budget and the variable. A worker that
  dies for another reason is reported as `worker-process-failed` with how it ended (on Windows, without the signal).
- **Erden runs on Node.js 26.** The release archives bundle the Node.js 26.13.1 LTS runtime instead of 24.17.0, and
  `erden doctor` requires 26.13.1. On Linux with glibc, that runtime links `libatomic.so.1`, which minimal container
  images may lack: `install.sh` now checks for it before it downloads anything and names the package to install
  (`libatomic1` on Debian and Ubuntu, `libatomic` on Fedora and RHEL). The musl (Alpine) builds do not need it.
- **Usage telemetry is also forwarded to PostHog.** The telemetry Worker still checks and stores each anonymous event
  as before, and now also forwards it to Erden's PostHog Cloud US project (Ingenio Ventures Inc operates Erden and uses
  PostHog as a processor) as `cli_command_run`: the command, outcome, duration, version, channel, OS, architecture and
  country, under a new random ID per event. The install ID, IP address and User-Agent are never forwarded, and PostHog's
  GeoIP lookup is off. The CLI sends the same event as before, and turning telemetry off stops both. See
  [docs/telemetry.md](docs/telemetry.md#forwarding-to-posthog).
- **New exit code 4 (public interface).** `erden query [project-dir]` exits 4 when it answered but the answer is
  partial, or when `--regime entailed` could not be had. 0 to 3 keep their meaning, and no other command returns 4.
  `--allow-incomplete` turns 4 into 0. Anonymous telemetry counts exit 4 as `success`.
- `erden query <identifier>@<version>` is unchanged. A first argument that is not `<alias-or-IRI>@<version>` used to
  be a usage error; it is now the project directory of a local query.
- **`erden check` runs competency questions when its reasoning does not complete.** They run over the asserted
  statements and are reported as advisory, in a new optional `advisoryCompetencyQuestions` section of the
  `erden.check-report/v1` JSON report, or under the error when no report is written. The verdict and exit code do not
  change. Reports without it keep their bytes. A question's result in the report gains an optional `regime:
"asserted"` when it answered asserted, and the metadata diagnostic `invalid-regime` is new.

### Fixed

- **A moment's gateway error no longer ends `erden login`.** While the code waited for approval, any answer but the
  registry's own (a 502 or 504 from a gateway, a 429 rate limit, a 503 without the registry's body) ended the login at
  once with `CLIENT_RESPONSE_INVALID`, so one bad second of a ten-minute wait was enough. A timeout, a rate limit or a
  gateway error is now retried, and the login keeps asking at its interval until the code expires. If the registry
  still has not answered then, the error says the registry is unavailable rather than that nobody approved the code.
- **A canary CLI reads the manifests of the release it leads to.** A CLI versioned `0.4.0-rc.1` refused a manifest
  that declares `"requires": { "cli": "0.4.0" }` as needing a newer CLI, since semver orders a prerelease before its
  release. A canary now counts as its release for `requires.cli` and the fields that need it, and still compares by
  semver against another prerelease: `0.4.0-rc.1` refuses `"requires": { "cli": "0.4.0-rc.2" }`. The native front
  compares the same way, so a canary runs the native gate on such a manifest instead of handing it to the Node.js CLI.
- **The third-party notices carry every license a dependency compiles in for some of its paths.** regex-syntax compiles
  its Unicode tables (`src/unicode_tables`) under the Unicode, Inc. license (Unicode-DFS-2016) kept beside them, which
  its declared `MIT OR Apache-2.0` does not name, and the notices left that text out. The erden-shacl notices of the
  v0.3.0 and v0.3.1 archives, on all six platforms (linux-x64, linux-arm64, linux-x64-musl, linux-arm64-musl,
  darwin-arm64 and win32-x64), lack it; it is now included. The native front's notices now carry it too, on every target
  (the native gate links regex-syntax on Linux x64, and regex links it on the others), and every license and copyright
  notice in the sources of the musl and FreeBSD math code that libm compiles: Sun Microsystems' notices (SunPro, 1993
  and 2004), David Schultz's BSD-2-Clause terms (exp2) and Alexei Sibidanov's copyright (cbrt, MIT); no released archive
  ships that front or libm. For these crates the license policy holds a reviewed list of every file rustc compiles, with
  its SHA-256 and the notices a person read in it, and the notices ship exactly those; a new version, an edited or a new
  file fails until reviewed. purrdf-shapes compiles in the W3C SHACL 1.2 vocabularies under the W3C Software and
  Document License (W3C-20150513): its text and PurRDF's NOTICE.txt were already in the notices of every release, and
  the notices now also name that license for those files. W3C's copyright notice for the SHACL vocabulary was also
  missing: the vocabulary files carry none, so that license asks for the W3C Software and Document Short Notice, which
  no notice included. The erden-shacl notices of v0.3.0 and v0.3.1, on all six platforms, lack it, as does every release
  that compiles the vocabulary in; it is now included for each of the four vocabularies, in the erden-shacl and the
  native front's notices.

- **Writing `erden.lock`, the dependency transaction files and the package store no longer follows a swapped-in
  symlink.** `erden install`, `add`, `remove` and `update`, and the store's put, repair and prune, set the mode of each
  file and directory they create or clean up through an open handle: a staged file through the handle that wrote it,
  anything else opened without following a final symlink and checked against the identity recorded for it. Before, a
  path-based chmod could change the mode of whatever a symlink put in place of that path pointed at, even outside the
  project or the store. Such a swap now stops the command, as other swaps already did. An entry of an abandoned
  store stage that was made unreadable now stops the store operation that would clean it up, instead of being made
  writable by path.

- **`erden query` serves cached inferences only from the current reasoner and profile.** An entry of the entailment
  cache is now used only when the reasoner name, version and calculus digest, and the profile id and digest it records
  are the current toolchain's, and its input and certificate digests are SHA-256 digests. Any other entry is a miss:
  the query reasons again and replaces it. Before, any non-empty provenance was accepted and printed as the answer's.

- **Package extraction never changes the mode of a swapped-in symlink's target.** Extraction set each created
  directory's and staged file's mode by path and only then checked that the path was still what it created. Someone
  with write access to the destination's parent could swap a directory or file for a symlink in that window, and the
  mode change then applied to the symlink's target. The extraction still failed, but the target kept its new mode. A
  directory is now opened without following a symlink and checked against the one extraction created before its mode
  changes through that handle, and a staged file's mode changes through its own handle before it closes. This is a
  local hardening: the swap needs write access to the parent directory.
- **`erden query` works in the installed CLI.** In 0.3.0's release archives every local query (`--file`, `--stdin`,
  `--questions`, either regime) stopped with `LOCAL_QUERY_ENGINE_UNAVAILABLE` ("the query engine stopped without an
  answer"). `erden check`, which runs competency questions in the CLI's own thread, was not affected. The query
  engine's worker now runs from its own file, and a worker that cannot start reports why. The release smoke and install
  tests run `erden query` on the demo project.
- **The lint help says when a registry refuses.** `erden help` said a registry refuses a package with lint errors at
  publication. A registry records the findings, and refuses only where its operator enforces them; the hosted
  registry records them for now.
