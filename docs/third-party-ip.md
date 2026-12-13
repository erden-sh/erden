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
- `alternativeOnly` holds identifiers that may only be an unselected alternative. Today that's MulanPSL-2.0
  (`MIT OR Apache-2.0 OR MulanPSL-2.0` selects MIT). `allowedExceptions` holds the `WITH` exceptions that may be
  selected: LLVM-exception. Both come from the native front's policy on main before 2026-12-13, and every report lists
  them under `awaitingClassification` until the owner puts each in a class.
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

Three lists in the policy change how one pinned component is judged. Each is empty today. Each entry names the
component as `name@version` with its lockfile checksum (the pnpm-lock integrity or the Cargo.lock checksum) and the
owner's approval date. Every field of the list's schema is required (`entry-incomplete`). An entry whose component
resolves at another version or checksum fails (`entry-stale`): an approval never carries over.

Each policy file (and PORTED.json) is read strictly: a key given twice in one object fails the evaluation
(`policy-duplicate-key`), and the notices generators refuse it, because `JSON.parse` would keep only the last.

- `copyleftExceptions`: a conditional license selected for an incorporated component, with why no permissive
  alternative exists, why a replacement isn't realistic and how copyleft isn't triggered. It never applies to ported
  code.
- `resolutions`: missing (`license-undeclared`) or contradictory (`license-contradiction`) license metadata, with the
  license that applies and the quoted evidence.
- `ccByOnCode`: a code component accepted under a CC-BY license, with the reason.

## The evaluator

`release/third-party-ip/evaluate.mjs` evaluates one built archive tree. It is a pure function of the lockfiles, the
tree and its build facts, the policy with its entries and PORTED.json (when present), and it writes a canonical JSON
report (sorted keys): every component, its contributions, its evidence and the rule applied.

```sh
node release/build-cli-archive.mjs --tree <tree> --facts <facts> --node-executable "$(command -v node)" \
    --reasoner <binary> --shacl <binary> [--front <binary> --front-record <record>]
node release/third-party-ip/evaluate.mjs --tree <tree> --facts <facts> --out report.json
```

`--facts` writes `facts.json` (every file the build wrote and where it came from, the bundle's esbuild metafile inputs,
the front's build record) and `bundle.cjs`. The facts:

| Contribution | Derived from                                                                                                                                                                                                                                                                                                                                                               |
| ------------ | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `linked`     | `cargo tree -p <binary> --target <target> -e normal` of the binary's workspace: normal edges only, with the features the build resolves. Each crate's license, source and manifest come from `cargo metadata --filter-platform <target>`. A crate missing from `-e normal,no-proc-macro` is marked `procMacro`. Done for the front and for each engine binary in the tree. |
| `bundled`    | the inputs of the esbuild metafile of the single executable's bundle                                                                                                                                                                                                                                                                                                       |
| `verbatim`   | every third-party file under `lib/node_modules`, compared byte for byte with the package's published file                                                                                                                                                                                                                                                                  |
| `ported`     | `native-cli/qualification/ported/PORTED.json`, when it exists                                                                                                                                                                                                                                                                                                              |

A component is verified only through its lockfile checksum:

- An npm package's files are read from the pnpm store (`pnpm store path`). The store's index is keyed by the
  pnpm-lock.yaml integrity, which pnpm checked the downloaded tarball against. Each file is checked against the
  SHA-512 the index records for it. The store keeps no tarball, so the tarball's own hash isn't recomputed here.
- A crates.io crate's `.crate` archive in Cargo's cache is checked against the Cargo.lock checksum.
- A git crate is read from Cargo's git database at the commit Cargo.lock locks.

**Closure.** Every file of the tree must be one the build wrote, and it must be attributed:

- LICENSE and NOTICE equal the repository's.
- The front and the engine binaries are the bytes their build records and pins name.
- The single executable holds the bundle.
- Our workspace packages' files are built by us.
- Every other file under `lib/node_modules` is verbatim.

Anything else fails (`closure-unattributed`). A modified third-party file fails as `verbatim-mismatch`.

**Licenses.** Each component's declared expression is judged under its use. Its license files are cross-checked with
it (`license-contradiction`):

- A license file whose text is a license the expression doesn't name contradicts it.
- Every selected license needs a file with its complete text.

Packages that publish no license file use the kept texts their policy names, each checked against the SHA-256 that
`PROVENANCE.json` records with its source URL.

**Notices.** For each component, the archive's own THIRD-PARTY-NOTICES must list it (`- name version:`). They must also
carry each of its license, copyright and NOTICE files (Apache NOTICE included), compared by SHA-256.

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

| Mutation                                                                                                                                                                                  | Rule                     |
| ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------ |
| an MPL-2.0-only crate linked (a real crate's license in the real `cargo metadata`)                                                                                                        | `copyleft-incorporated`  |
| CC-BY-SA-4.0 bundled (a real bundled package's published package.json)                                                                                                                    | `copyleft-incorporated`  |
| one byte changed in a verbatim file                                                                                                                                                       | `verbatim-mismatch`      |
| an unattributed file added to the tree                                                                                                                                                    | `closure-unattributed`   |
| a copyleft exception approved for another version                                                                                                                                         | `entry-stale`            |
| a key given twice in a policy object                                                                                                                                                      | `policy-duplicate-key`   |
| a crate with only MIT text declared Apache-2.0                                                                                                                                            | `license-contradiction`  |
| `MIT OR GPL-3.0-only`, `MIT OR EPL-2.0`                                                                                                                                                   | `license-banned`         |
| `LicenseRef-foo`                                                                                                                                                                          | `license-unknown`        |
| a license text removed from the notices                                                                                                                                                   | `notice-license-missing` |
| a NOTICE file removed from the notices (purrdf's licenses/NOTICE.txt today), and an Apache NOTICE that a bundled Apache-2.0 package (spdx-correct) is published with but the notices lack | `notice-file-missing`    |

- **Controls:** `MIT OR LGPL-2.1-or-later` on a linked crate (it selects MIT) must pass, and so must an MPL-2.0 crate
  with an exact `copyleftExceptions` entry and a `resolutions` entry for its texts.

The release workflow doesn't run the evaluator on each platform's archive yet: the musl archives are built in an
Alpine container without Cargo.

## Stage 2

The plan is in the third-party IP audit report (license-use-kinds.md). In short:

- `embedded` facts for Node.js from its pinned archive's LICENSE.
- The toolchain's linked code, by pinned toolchain version.
- The oxigraph WebAssembly's crates.
- cargo-auditable cross-derivation, if its section survives our strip step.
- Clone detection (token winnowing) against a hashed corpus of the locked components' sources.
