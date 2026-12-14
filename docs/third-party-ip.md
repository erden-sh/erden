# Third-party IP: how what Erden ships is evaluated

Every judgment about third-party code and content in what Erden ships is the output of a deterministic procedure over
facts that tools establish, and each rule is proven by a test that breaks it on purpose. This page describes stage 1:
the evaluator of a built CLI archive, the shared license policy, and the proof the gate runs. Stage 2 (below) covers
what stage 1 lists but cannot yet attribute.

The rules apply to the dependencies Erden itself ships and to the code we write. They never restrict the license users
choose for the packages and layers they publish: the manifest `license` field accepts any valid SPDX expression.

## The policy

`release/third-party-ip/policy.json` holds the license classes, and `release/third-party-ip/licenses.mjs` applies them.
Every license check of what Erden ships uses this one module: the CLI archive's npm notices (`release/lib/notices.mjs`),
the native front's notices (`native-cli/qualification/generate-notices.mjs`), ported code (PORTED.json) and the
evaluator. `release/license-policy.json` keeps only how the npm notices find license texts (`withoutLicenseFile`) and
judge data-only packages; `native-cli/qualification/license-policy.json` keeps only the crates native-query vendors.
The engines' own notices (reasoner/ and shacl/ qualification) are pinned with the engines and still use their own
policy files; the evaluator judges every engine crate under the shared policy.

A component's use is a function of how it reaches an artifact:

- **Incorporated:** linked, bundled, embedded or ported, or modified in any way.
- **Redistributed:** shipped byte for byte as published (`verbatim`), as a separate file, with its notice. A component
  with both uses is judged incorporated.

The classes (owner-approved framework, 2026-12-13):

| Class       | Identifiers                                                                                                                                  | Incorporated                                                                                   | Redistributed           |
| ----------- | -------------------------------------------------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------- | ----------------------- |
| Permissive  | MIT, MIT-0, BSD-2-Clause, BSD-3-Clause, ISC, 0BSD, Apache-2.0, Zlib, Unicode-3.0, CDLA-Permissive-2.0, BSL-1.0, Unlicense, CC0-1.0, CC-BY-\* | allowed, notice shipped                                                                        | allowed, notice shipped |
| Conditional | LGPL-_, MPL-_, CDDL-_, CC-BY-SA-_                                                                                                            | only as an unselected alternative, or with a `copyleftExceptions` entry; never for ported code | allowed                 |
| Banned      | GPL, AGPL, SSPL, EPL, EUPL, OSL, CPAL, RPL, FSL, Sustainable Use, BUSL, Elastic, Commons Clause, NonCommercial, NoDerivatives                | refused anywhere in an expression, even as an unselected alternative                           | refused                 |

- The banned class is a closed, explicit list of identifiers and patterns, matched without regard to case, on
  licenses and on the exceptions after `WITH`.
- An identifier in no class, `LicenseRef-*` included, is refused anywhere in an expression until it is classified.
- `alternativeOnly` holds identifiers that may only be an unselected alternative, never selected, and
  `alternativeOnlyExceptions` the `WITH` exceptions that may only be in an unselected alternative (owner decision
  2026-12-14): MulanPSL-2.0 (`MIT OR Apache-2.0 OR MulanPSL-2.0` selects MIT) and LLVM-exception (`Apache-2.0 WITH
LLVM-exception OR MIT` selects MIT; `Apache-2.0 WITH LLVM-exception` alone is refused). `allowedExceptions`, the
  `WITH` exceptions that may be selected, is empty. SunPro, Unicode-DFS-2016, W3C-20150513 and W3C are permissive,
  attribution only (owner decisions 2026-12-14).
- `permissive.pinnedTexts` classes a `LicenseRef-` identifier permissive for exact texts only, each the owner's
  decision (`basis: "owner"`, its date) and pinned by the SHA-256 of the text with LF line endings: LicenseRef-W3C-Document
  (the W3C Document License page) and LicenseRef-W3C-Test-Suite (the W3C test suite license pages) as PurRDF 3.0.1
  ships them. In a component, the identifier is permissive when one of its files is one of those texts, and that file
  is explained by it; a LicenseRef with any other text stays in no class. In a declared expression a LicenseRef is
  still refused: an expression carries no text.
- The Creative Commons identifiers, jurisdiction ports included (CC-BY-3.0-DE, CC-BY-SA-2.1-JP), and the LGPL, MPL
  and CDDL ones are listed exactly as the pinned SPDX license list (spdx-license-ids, the version pnpm-lock.yaml
  locks) has them: an identifier it does not have (`MPL-999.0`, `CC-BY-SA-9.0`) is in no class and refused.
- CC-BY is permissive, with the notice, but code should carry a software license, so CC-BY is never selected for
  code (a crate, or an npm package that contributes code). A `ccByOnCode` entry, the owner's approval, is the only
  exception, and never for ported code.
- Ported code (PORTED.json, checked by native-cli/qualification/ported.mjs with the same module) is incorporated, and
  stricter: no copyleft exception, no ccByOnCode entry, no `WITH` exception, and no identifier awaiting a class, even
  as an unselected alternative.
- Among the allowed choices, a choice without a conditional license wins, then fewer licenses, then the order of
  `preferred`.

`release/license-selection-vectors.json` lists expressions with the selection, or the refusing rule, under each use;
`scripts/test/release.test.mjs` checks every vector.

### Entries

Three lists in the policy change how one pinned component is judged. `copyleftExceptions` and `ccByOnCode` are empty today; `resolutions` holds four. Each entry names the
component as `name@version` with its lockfile checksum (the pnpm-lock integrity or the Cargo.lock checksum) and the
approval date (for a resolution, the date of its basis, below). Every field of the list's schema is required (`entry-incomplete`). An entry whose component
resolves at another version or checksum fails (`entry-stale`): an approval never carries over.

Each policy file (and PORTED.json) is read strictly: a key given twice in one object fails the evaluation
(`policy-duplicate-key`), and the notices generators refuse it, because `JSON.parse` would keep only the last.

- `copyleftExceptions`: a conditional license selected for an incorporated component, with why no permissive
  alternative exists, why a replacement isn't realistic and how copyleft isn't triggered. It never applies to ported
  code.
- `resolutions`: missing (`license-undeclared`) or contradictory (`license-contradiction`) license metadata, with the
  license that applies and the quoted evidence. The resolved license then stands for the declared one everywhere: it
  is judged (a resolution naming a banned license fails as `license-banned`), checked against the license files, and
  its texts must be in the notices. Each states its `basis`: `owner`, a decision of the owner (libm's), or
  `framework`, recorded under the approved license framework without an owner decision (geo, oxttl and polyval: the
  permissive third-party terms a source comment attributes). Its `approved` date is the owner's approval for the
  first, the date it was recorded for the second. A framework resolution must keep every obligation of the
  declaration: it is the declared expression, unchanged once its operands are sorted and flattened, AND conjuncts
  whose every license is permissive (`(MIT OR Apache-2.0) AND MIT` for a crate declared `MIT OR Apache-2.0`). Any
  other change, even to the same licenses (`MIT AND MPL-2.0` to `MIT OR MPL-2.0`), needs an owner decision, and fails
  as `entry-basis`.
- `ccByOnCode`: a code component accepted under a CC-BY license, with the reason.

## The evaluator

`release/third-party-ip/evaluate.mjs` evaluates one built archive tree. It is a pure function of the lockfiles, the
tree and its build facts, the policy with its entries and PORTED.json (when present), and it writes a canonical JSON
report (sorted keys): every component, its contributions, its evidence and the rule applied.

```sh
node release/build-cli-archive.mjs --tree <tree> --facts <facts> --node-executable "$(command -v node)" \
    --reasoner <binary> --shacl <binary> [--front <binary> --front-record <record>]
node release/third-party-ip/fetch.mjs --tree <tree> --facts <facts>
node release/third-party-ip/evaluate.mjs --tree <tree> --facts <facts> --out report.json
```

`--facts` writes `facts.json` (every file the build wrote and where it came from, the bundle's esbuild metafile inputs,
the front's build record, the single executable's inputs), `bundle.cjs` and `erden.blob`. The facts:

| Contribution | Derived from                                                                                                                                                                                                                                                                                                                                                               |
| ------------ | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `linked`     | `cargo tree -p <binary> --target <target> -e normal` of the binary's workspace: normal edges only, with the features the build resolves. Each crate's license, source and manifest come from `cargo metadata --filter-platform <target>`. A crate missing from `-e normal,no-proc-macro` is marked `procMacro`. Done for the front and for each engine binary in the tree. |
| `bundled`    | the inputs of the esbuild metafile of the single executable's bundle                                                                                                                                                                                                                                                                                                       |
| `verbatim`   | every third-party file under `lib/node_modules`, compared byte for byte with the package's published file                                                                                                                                                                                                                                                                  |
| `ported`     | `native-cli/qualification/ported/PORTED.json`, when it exists                                                                                                                                                                                                                                                                                                              |

A component is verified only through its lockfile checksum:

- An npm package's files are read from its tarball, whose SHA-512 must equal the pnpm-lock.yaml integrity, recomputed
  on every read. The tarballs are kept in the evaluator's own cache (`node_modules/.cache/erden-third-party-ip/npm`),
  named by that SHA-512; `fetch.mjs` fills it from the registry pnpm uses, and is the evaluator's only network access
  (`test:cli:archive` runs it first, so a cold cache downloads the shipped packages' tarballs). The pnpm store can't
  stand in: it keeps the extracted files and an index naming them, and nothing binds that index to the integrity,
  which is the hash of the gzip stream alone. Only SHA-512 integrities are accepted.
- A crates.io crate's `.crate` archive in Cargo's cache is checked against the Cargo.lock checksum.
- A git crate is read from Cargo's git database at the commit Cargo.lock locks.

**Closure.** Every file of the tree must be one the build wrote, and it must be attributed:

- LICENSE and NOTICE equal the repository's.
- The front and the engine binaries are the bytes their build records and pins name.
- The single executable is rebuilt from its inputs by the build's own steps (`rebuild-sea.mjs`: the Node.js
  executable copied and prepared, the blob injected with postject) and must equal the shipped one byte for byte. The
  rebuild uses the pinned Node.js itself, never the path the build used: the executable extracted from the archive
  `release/node-runtime.json` pins (fetched into `node_modules/.cache/erden-third-party-ip/node` and checked by size
  and SHA-256), or, for linux-arm64-musl, whose pin is the digest-pinned image's executable (`imageExecutable`), the
  build's copy kept beside facts.json (`facts/node`), which must have that pin's SHA-256. `rebuild-sea.mjs` hashes its
  own copy before preparing it and refuses one that isn't the pin's, and the report gives that hash. The build's
  recorded Node.js must be the pin's too, and the blob must be the SEA header, the bundle (`bundle.cjs`) and the V8
  code cache, nothing else. The report names these spans with their offsets and digests (`executable.spans`); stage
  2's are Node.js and the code cache. The build keeps its copy of the Node.js executable in the facts, as the one it
  extracted from an archive goes with its temporary directory.
- `bin/den` and `bin\den.cmd` are the launchers `release/lib/sea.mjs` writes, byte for byte.
- Our workspace packages' files are built by us.
- Every other file under `lib/node_modules` is verbatim.

Anything else fails (`closure-unattributed`). A modified third-party file fails as `verbatim-mismatch`.

**Licenses.** Each component's declared expression (or its resolution) is judged under its use. Then every file of
the component, at any depth, is read (`release/third-party-ip/texts.mjs`), each with its own use: a package's bundled
files (the esbuild metafile's inputs that contribute bytes to its output, `bytesInOutput` above 0) are incorporated, its verbatim ones redistributed, the rest unused. A crate's
files are used as the crate is when rustc compiles them in, unused otherwise: the evaluator runs `cargo check
--release --locked --offline` of each shipped binary's workspace for its target (the front with the `--cfg` flags of
its build record, failing closed on a toolchain that isn't the record's), and reads each crate's dep-info (`.d`),
which lists every file it compiled, whatever `mod`, `#[path]`, `include!`, `include_str!` or `include_bytes!` (with
`concat!` or not) brought in. A build script's inputs are its `rerun-if-changed` paths; one that declares none, or
links a native library, has the whole package as input. What a build script generates (OUT_DIR) is read as the
crate's too. A file the archive takes is read as text whatever its bytes. A license file at the top or in a
`licenses/` directory is the component's; one
beside other files (`src/unicode_tables/LICENSE-UNICODE`, `vendor/LICENSE`) is that directory's.

- Complete terms are found by the SPDX template of each license the policy can select, and of the exceptions it
  allows (`spdx-templates/`, from license-list-data v3.29.0, the list version `spdxLicenseList` pins), by the SPDX
  matching guidelines: case, whitespace, quotes, dashes, `(c)`/`©`, placeholder brackets and markup don't count,
  variable parts match their pattern, optional parts may be absent. Every selected license, the package's and each
  file's own, needs a file with its complete terms, and one of `licenseTexts.needsCopyright` (MIT, the BSDs, ISC,
  Zlib, Unicode-3.0) a copyright line among the license and notice files (`license-text-missing`).
- Every license-like file (LICENSE\*, COPYING\*, NOTICE\*, COPYRIGHT\*, and what a `licenses/` directory holds, JSON
  included), at any depth, must be explained completely, word for word. A word is explained only by a complete SPDX
  template match, with what the template may start and end with (the GNU GPL the LGPL-3.0 text carries is
  LGPL-3.0's, not a GPL text), where a variable part explains what it takes only when that is at most 120 characters
  and one clause; by a line that is a bare copyright statement and nothing else (`Copyright (c) 2026 Example
Authors`, but not one followed by another sentence, not even "All rights reserved.") whose holder is grounded; or by a reviewed text: the
  SHA-256 of exactly what the templates leave of the file (less bare copyright statements), normalized, listed in
  `policy.json` `reviewedTexts`, each entry with its locations, its meaning and the date it was reviewed. One word
  more is another text. Anything else fails as `license-unknown`. A title alone ("Mozilla Public License Version
  2.0") explains nothing after it.
- A copyright holder is grounded when it equals or is contained in one of the package's own authors (Cargo.toml
  `authors`; package.json `author`, `contributors` and `maintainers`), or equals an entry of `policy.json`
  `reviewedHolders` exactly (each with the holder, its locations and the date it was reviewed). This holds for a bare
  copyright statement and for a template's copyright line alike (MIT's `Copyright (c) <year> <copyright holders>`):
  free capitalized words could otherwise state a restriction (`Copyright 2026 Example Noncommercial Use Only.`). A
  copyright line of any other holder is text no template explains, refused unless it is part of a reviewed text.
- What's left of a license-like file is also read for license titles (`licenseTitles`, which names the banned
  families too: a GNU GPL text is GPL-3.0-only, so banned), `LicenseRef-` identifiers and, in a short file, a notice
  or JSON, the licenses it names; each is judged by class, and a refused one is the file's finding. An own license
  file (top level, else directly in `licenses/`) of licenses the declaration doesn't name contradicts it
  (`license-contradiction`); any other license text governs its material, so a conditional one there fails as
  `copyleft-incorporated` when that material is incorporated.
- A NOTICE or COPYRIGHT file, at any depth, must ship, and is explained like any other.

<!-- REUSE-IgnoreStart -->

- A file's own `SPDX-License-Identifier` line governs that file, whatever the package declares: it is judged for the
  file's use (an `MPL-2.0` file in an `MIT OR MPL-2.0` package is incorporated MPL-2.0, `copyleft-incorporated`
  without an exception), and an unused file's by class.
- Every license a license-like file holds or names, at any depth (a NOTICE, an inventory, the text of included
  material, even material the published package does not contain), must be one the declared expression covers;
  otherwise it fails as `license-contradiction`. A source file's own license text counts the same way, in a file the
  archive uses (one it does not use is judged by class only): a file that
  holds the complete terms of a license is judged as its SPDX line would be (what that selects needs its complete
  terms in a license file, which the notices must carry), and one that holds a sentence of a license's template
  without its complete terms fails as `license-unknown`.
- Every comment block of an incorporated source file that holds a notice marker is license text, explained to the
  word as a license file is (templates, grounded copyright statements, reviewed texts), else `license-unknown`. A
  comment block is a run of comments of one kind with only whitespace and no blank line between them, anywhere in
  the file; documentation comments (`//!`, `///`, `/**`, `/*!`) are blocks of their own, and read the same way: `//` and `/* */` comments (Rust's nest) in `.rs`, `.js`, `.mjs`, `.cjs`,
  `.ts`, `.jsx`, `.tsx`, C, C++, CSS, Go and Java files, `#` comments in `.py`, `.sh`, `.toml`, `.ttl`, `.yml`, `.rb`
  and `.pl` files. Strings and character literals are skipped; a JavaScript regular expression literal is not told
  apart from code, and a `#!` interpreter line is not a comment. The notice markers are a copyright line (the whole word
  `copyright`, `copyrights` or `copyrighted` in any case, not `copyrightable`; `©`; or `(c)` before a year or a
  capitalized word), an `SPDX-` tag (any, `SPDX-License-Identifier:` included), a license title line, and a sentence of a
  license template (at least eight words, ending in punctuation), complete terms included. In a block, an
  `SPDX-License-Identifier:` line is explained, since the line itself is judged as the file's expression, only when it
  is the tag and an expression that parses and nothing more but a comment's closer: anything after the expression
  (`MIT; commercial use is prohibited.`) is text to explain. An
  `SPDX-FileCopyrightText:` line is a copyright statement.
- Every reviewed text states its `expression`: the terms the text states, an SPDX expression, or `none` when it states
  no terms (a heading, a copyright line); an entry without one is incomplete (`entry-incomplete`). A text that states
  exactly the package's declared expression (compared with operands sorted, so `Apache-2.0 OR MIT` is `MIT OR
Apache-2.0`) or none is explained and adds nothing. Any other text is attributed: one alternative of the
  declaration (wkt's and geojson's Apache-2.0-only headers in `MIT OR Apache-2.0` crates), a part of it (libm's SunPro
  headers) or third-party terms (code adapted from another project, which a resolution records as the declared
  expression AND the added terms). Every license of what it states must be in the package's effective expression
  (`license-contradiction` otherwise); it is judged for the file's use and selects its licenses as an SPDX line does;
  and its text is the attribution: every notices set that ships the package must carry the comment block's own text
  (comment markers included, LF line endings, a final newline: `attributedNoticeText`), once per distinct text, or
  for a license-like file the whole file, by its SHA-256 (`notice-license-missing` otherwise). The front's notices
  generator (native-cli/qualification/generate-notices.mjs) writes each such block of a linked crate to `licenses/`
  and lists, under the crate, the files it covers; it reads them as the evaluator does, from the files the entries
  locate. The engines' committed notices (erden-shacl, erden-reasoner) are written by their own generators, which do
  not write these blocks yet: they are engine inputs, so changing them needs an engine mint. Where the block states no terms (polyval's BearSSL code),
  the entry cites the upstream license it stands on, its URL and SHA-256.
- Not covered: a comment block with no notice marker is not read, nor are files of other kinds (a Markdown or text
  file `include_str!` compiles in), except for `SPDX-License-Identifier` lines, license title lines and template
  sentences. A restriction written in words of its own, with no marker, passes: a bundled file headed `// You can use
this software only for educational purposes.` is not refused. Explaining every comment word for word instead was
  measured on the archive at 43,677 lines in 1,972 files (1,678 of them documentation comments), which no review could
  keep up with.

Packages that publish no license file use the kept texts their policy names, each checked against the SHA-256 that
`PROVENANCE.json` records with its source URL.

**Notices.** For each component, the archive's own THIRD-PARTY-NOTICES must list it (`- name version:`). They must also
carry each of its license, copyright and NOTICE files (Apache NOTICE included), compared by SHA-256, and, for each
license it selects, a file whose complete terms selected it, wherever that file is in the package (a `tests/LICENSE`
that is its only MIT text ships too, and so does a source file holding complete terms, as libm's SunPro terms in
`src/math`).

- A missing license text or entry fails as `notice-license-missing`.
- A missing NOTICE or copyright file fails as `notice-file-missing`.

The npm platform packages hold the archive's tree byte for byte (`release/npm-packages.mjs --pack` checks this), so
the archive's report covers them. Erden publishes no container image.

**Unattributed by design (stage 2).** Every report lists, under `stage2`, what stage 1 can't attribute yet:

- the code inside Node.js
- the Rust standard library and C runtimes
- the crates inside oxigraph's WebAssembly
- esbuild's helpers
- the V8 code cache
- the rdf-validate-shacl messages
- undeclared ports
- the vendored crates' original bytes
- the cargo-auditable cross-derivation

## The proof

`scripts/test-cli-archive.mjs` (`pnpm run test:cli:archive`, in the gate's `test:cached`) builds the archive tree with
`--facts` and runs `release/third-party-ip/mutations.mjs` on it:

- **Determinism:** the evaluator runs twice, each in its own process, and the two reports must be byte-identical.
- **The mutation suite:** each mutation changes one real input. It must fail for exactly its own rule and no other:

| Mutation                                                                                                                                                                                  | Rule                                        |
| ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------- |
| an MPL-2.0-only crate linked (a real crate's license in the real `cargo metadata`)                                                                                                        | `copyleft-incorporated`                     |
| CC-BY-SA-4.0 bundled (a real bundled package's published package.json)                                                                                                                    | `copyleft-incorporated`                     |
| one byte changed in a verbatim file                                                                                                                                                       | `verbatim-mismatch`                         |
| an unattributed file added to the tree                                                                                                                                                    | `closure-unattributed`                      |
| a copyleft exception approved for another version                                                                                                                                         | `entry-stale`                               |
| a key given twice in a policy object                                                                                                                                                      | `policy-duplicate-key`                      |
| a crate with Apache-2.0 and MIT texts declared Apache-2.0                                                                                                                                 | `license-contradiction`                     |
| `MIT OR GPL-3.0-only`, `MIT OR EPL-2.0`                                                                                                                                                   | `license-banned`                            |
| `LicenseRef-foo`                                                                                                                                                                          | `license-unknown`                           |
| a license text removed from the notices                                                                                                                                                   | `notice-license-missing`                    |
| a NOTICE file removed from the notices (purrdf's licenses/NOTICE.txt today), and an Apache NOTICE that a bundled Apache-2.0 package (spdx-correct) is published with but the notices lack | `notice-file-missing`                       |
| a resolution naming GPL-3.0-only for a crate                                                                                                                                              | `license-banned`                            |
| a framework resolution adding MPL-2.0 as an alternative (`MIT AND (MIT OR MPL-2.0)`)                                                                                                      | `entry-basis`                               |
| a framework resolution turning a declared `MIT AND MPL-2.0` into `MIT OR MPL-2.0`                                                                                                         | `entry-basis`                               |
| a source comment with an `SPDX-License-Identifier: MIT` line, then "Commercial use is prohibited."; a copyright line, then `SPDX-License-Identifier: MIT; commercial use is prohibited.`  | `license-unknown`                           |
| a page of the W3C Document License that is not the pinned text, naming LicenseRef-W3C-Document                                                                                            | `license-unknown`                           |
| a `pinnedTexts` entry whose basis is not the owner                                                                                                                                        | `entry-incomplete`                          |
| a reviewed text without its `expression`                                                                                                                                                  | `entry-incomplete`                          |
| a comment stating MIT alone in a crate declared `MIT OR Apache-2.0` (attributed), its text not in the notices; the same with its text in the notices                                      | `notice-license-missing`; none              |
| a LICENSE-GPL beside a crate's MIT text, shipped in its notices                                                                                                                           | `license-banned`                            |
| an `SPDX-License-Identifier: LicenseRef-Proprietary` line in a crate's source                                                                                                             | `license-unknown`                           |
| a pointer to MIT in place of its terms, shipped in the notices                                                                                                                            | `license-text-missing`                      |
| no license declared; `MIT AND` declared                                                                                                                                                   | `license-undeclared`, `license-unparseable` |
| CC-BY-4.0 declared for a linked crate                                                                                                                                                     | `cc-by-on-code`                             |
| a `ccByOnCode` entry without its reason                                                                                                                                                   | `entry-incomplete`                          |
| one byte changed in a bundled package's cached tarball                                                                                                                                    | `component-unverified`                      |
| one byte appended to the single executable; the `den` launcher replaced                                                                                                                   | `closure-unattributed`                      |
| a GNU GPL text nested at `vendor/LICENSE-GPL` in a bundled package                                                                                                                        | `license-banned`                            |
| a NOTICE nested at `vendor/NOTICE` in a bundled package, not shipped                                                                                                                      | `notice-file-missing`                       |
| a `LICENSE-other` of `MIT OR LicenseRef-Proprietary`; the MIT text with "commercial use is prohibited" added                                                                              | `license-unknown`                           |
| a source comment attributing third-party MIT terms ("Example Lib is copyright its authors and available under an MIT license.") with no reviewed text                                     | `license-unknown`                           |
| a source comment saying "This code is copyrighted; you can use it only for educational purposes."; the same with "copyrightable" (not a notice marker)                                    | `license-unknown`; none                     |
| an `SPDX-License-Identifier: MPL-2.0` source in a crate declared `MIT OR MPL-2.0`                                                                                                         | `copyleft-incorporated`                     |
| the Node.js executable the rebuild uses changed in one byte after it was verified                                                                                                         | `closure-unattributed`                      |

<!-- REUSE-IgnoreEnd -->

- **Controls:** `MIT OR LGPL-2.1-or-later` on a linked crate (it selects MIT) must pass, and so must an MPL-2.0 crate
  whose files are the MPL-2.0 text, shipped in its notices, with an exact `copyleftExceptions` entry, and a crate
  declared `MIT OR LGPL-3.0-only` with the complete LGPL-3.0 text, the GNU GPL it incorporates included.

`mutations.mjs --against-base` runs the suite on a tree with findings of its own (before the owner settles them): a
mutation must then add failures of exactly its rule.

The release workflow doesn't run the evaluator on each platform's archive yet: the musl archives are built in an
Alpine container without Cargo.

## Stage 2

The plan is in the third-party IP audit report (license-use-kinds.md). In short:

- `embedded` facts for Node.js from its pinned archive's LICENSE.
- The toolchain's linked code, by pinned toolchain version.
- The oxigraph WebAssembly's crates.
- cargo-auditable cross-derivation, if its section survives our strip step.
- Clone detection (token winnowing) against a hashed corpus of the locked components' sources.
