// Builds the native front (native-cli/, the `erden` a Unix release archive ships as bin/erden) for one target, twice,
// each from its own `git archive` export of the commit, and refuses unless the two are byte-identical (a warning on
// macOS, whose builds use the runner image's linker, as for the engines). The engines' rules apply:
// - Linux targets build in the shacl mint's digest-pinned Rust 1.98.0 images (shacl/qualification/
//   verify-binary-reproducible.mjs; the toolchain native-cli/rust-toolchain.toml names), on a host of their own
//   architecture, never emulated: `rust:1.98.0-bookworm` for glibc, so the front needs glibc 2.36 as the engines do
//   (a host build on Ubuntu 24.04 would need 2.39), and `rust:1.98.0-alpine3.22` for the static musl executables;
// - macOS builds with the host's rustup 1.98.0 and is then signed ad hoc (`codesign -s -`), as the single executable is;
// - paths are remapped (`/erden` for the export, `/cargo` for the Cargo home), Linux links with no build id, and
//   SOURCE_DATE_EPOCH is fixed.
// The export holds what the build reads: native-cli and every crate it reaches by path (native-gate, native-store,
// native-package-format and the engine crates the gate links, with their workspace manifests) and
// apps/cli/package.json, whose version both crates compile in. The built front must print that
// version. Windows has no front: its archive keeps the single executable as bin\erden.exe.
//
// Usage: node release/build-front.mjs <target> --out <directory> [--commit <sha>] [--once]
//
// The record (`<out>/<target>.json`, schema erden.front-build/v1) and the binary (`<out>/<target>/erden`) are what
// build-cli-archive.mjs takes as --front and --front-record. --once builds a single time, for tests that need a front
// and not the proof that it reproduces (test-cli-archive.mjs); its record says so.
import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import {
    copyFileSync,
    existsSync,
    mkdirSync,
    mkdtempSync,
    readFileSync,
    realpathSync,
    renameSync,
    rmSync,
    statSync,
    writeFileSync,
} from 'node:fs';
import { homedir, tmpdir } from 'node:os';
import { join, posix, resolve, sep } from 'node:path';
import { parseArgs } from 'node:util';

import {
    BUILDER_MEMORY,
    cargoConfigurationFiles,
    nativeBuildEnvironment,
} from '../reasoner/qualification/verify-binary-reproducible.mjs';
import { warnInJobSummary } from '../scripts/lib/ci-warning.mjs';
import {
    LINUX_BUILDER_IMAGE,
    LINUX_MUSL_BUILDER_IMAGE,
    RUST_TOOLCHAIN,
} from '../shacl/qualification/verify-binary-reproducible.mjs';

import { builderCpus, nicedShell } from './lib/builder.mjs';
import { RELEASE_PLATFORMS, shipsFront } from './lib/platforms.mjs';

const repository = resolve(import.meta.dirname, '..');

export const FRONT_RECORD_SCHEMA = 'erden.front-build/v1';
export const FRONT_SOURCE_DATE_EPOCH = '1785703783';

/** What a front build reads from the commit (git pathspecs, relative to the repository). */
export const FRONT_EXPORT_PATHS = Object.freeze([
    'apps/cli/package.json',
    'native-cli',
    'native-gate',
    'native-package-format',
    'native-query',
    'native-store',
    'reasoner/Cargo.toml',
    'reasoner/erden-reasoner',
    'shacl/Cargo.toml',
    'shacl/erden-shacl',
]);

/**
 * native-query's getrandom backend: the Linux x64 glibc front links native-query (`erden query`), whose getrandom 0.3
 * calls its seeded entropy (the operating system's outside a local query worker) only with this cfg. No Cargo
 * configuration reaches a front build, so the Linux builds pass it in RUSTFLAGS; the other targets do not link
 * native-query.
 */
const GETRANDOM_CFG = '--cfg getrandom_backend="custom"';
const LINUX_RUSTFLAGS = `-C link-arg=-Wl,--build-id=none --remap-path-prefix=/work=/erden --remap-path-prefix=/usr/local/cargo=/cargo ${GETRANDOM_CFG}`;
const REMAP_RECORD = '--remap-path-prefix=<export>=/erden --remap-path-prefix=<cargo-home>=/cargo';

/** The targets a front is built for, with the host each builds on (no emulation, no cross-linking). */
const TARGETS = Object.freeze({
    'x86_64-unknown-linux-gnu': {
        host: { platform: 'linux', arch: 'x64' },
        docker: 'linux/amd64',
        image: LINUX_BUILDER_IMAGE,
    },
    'aarch64-unknown-linux-gnu': {
        host: { platform: 'linux', arch: 'arm64' },
        docker: 'linux/arm64',
        image: LINUX_BUILDER_IMAGE,
    },
    'x86_64-unknown-linux-musl': {
        host: { platform: 'linux', arch: 'x64' },
        docker: 'linux/amd64',
        image: LINUX_MUSL_BUILDER_IMAGE,
    },
    'aarch64-unknown-linux-musl': {
        host: { platform: 'linux', arch: 'arm64' },
        docker: 'linux/arm64',
        image: LINUX_MUSL_BUILDER_IMAGE,
    },
    'aarch64-apple-darwin': { host: { platform: 'darwin', arch: 'arm64' } },
});

export const FRONT_TARGETS = Object.freeze(Object.keys(TARGETS).sort());

/** The front's target for a release platform, or undefined for one that ships no front (win32-x64). */
export function frontTargetOf(platform) {
    if (!shipsFront(platform)) {
        return undefined;
    }
    const { target } = RELEASE_PLATFORMS[platform];
    if (!Object.hasOwn(TARGETS, target)) {
        throw new Error(`${platform} ships a front, but the front has no build for ${target}`);
    }
    return target;
}

function definitionOf(target, host) {
    const definition = Object.hasOwn(TARGETS, target) ? TARGETS[target] : undefined;
    if (definition === undefined) {
        throw new Error(`The front has no build for ${target}; it builds for ${FRONT_TARGETS.join(', ')}`);
    }
    if (host.platform !== definition.host.platform || host.arch !== definition.host.arch) {
        throw new Error(
            `The front for ${target} builds only on a ${definition.host.platform} ${definition.host.arch} host; ` +
                `this host is ${host.platform} ${host.arch} (no emulation or cross-linking)`,
        );
    }
    return definition;
}

/** The flags a front's build record names for `target`, on any host. */
export function frontRustflagsRecord(target) {
    if (!Object.hasOwn(TARGETS, target)) {
        throw new Error(`The front has no build for ${target}`);
    }
    return TARGETS[target].docker === undefined ? REMAP_RECORD : LINUX_RUSTFLAGS;
}

/** One clean build of `target`, described without running it; `paths` matters only for a native (macOS) build. */
export function planFrontBuild(target, host, paths = {}, sourceDateEpoch = FRONT_SOURCE_DATE_EPOCH) {
    const definition = definitionOf(target, host);
    const binaryRelativePath = `${target}/release/erden`;
    if (definition.docker !== undefined) {
        return {
            kind: 'docker',
            image: definition.image,
            dockerPlatform: definition.docker,
            command:
                `export CARGO_TARGET_DIR=/target CARGO_INCREMENTAL=0 SOURCE_DATE_EPOCH=${sourceDateEpoch}; ` +
                // Single quotes: the cfg's value is a quoted string. RUSTFLAGS splits on spaces only.
                `export RUSTFLAGS='${LINUX_RUSTFLAGS}'; ` +
                `cargo build --release --locked --target ${target} --bin erden`,
            rustflagsRecord: LINUX_RUSTFLAGS,
            binaryRelativePath,
        };
    }
    const { exportRoot, cargoHome } = paths;
    if (typeof exportRoot !== 'string' || typeof cargoHome !== 'string') {
        throw new Error('A native front build needs the export and the Cargo home');
    }
    return {
        kind: 'native',
        env: {
            CARGO_INCREMENTAL: '0',
            SOURCE_DATE_EPOCH: sourceDateEpoch,
            RUSTFLAGS: `--remap-path-prefix=${exportRoot}=/erden --remap-path-prefix=${cargoHome}=/cargo`,
        },
        args: [
            'run',
            RUST_TOOLCHAIN.rustc,
            'cargo',
            'build',
            '--release',
            '--locked',
            '--target',
            target,
            '--bin',
            'erden',
            '--manifest-path',
            // A front builds on macOS or Linux only: the plan's paths are POSIX whatever host plans it.
            posix.join(exportRoot, 'native-cli', 'Cargo.toml'),
        ],
        rustflagsRecord: REMAP_RECORD,
        binaryRelativePath,
    };
}

function run(command, args, options = {}) {
    const child = spawnSync(command, args, { encoding: 'utf8', maxBuffer: 64 * 1024 * 1024, ...options });
    if (child.error !== undefined || child.status !== 0) {
        throw new Error(
            `${command} ${args.join(' ')} failed (${child.error?.message ?? String(child.status)}):\n${child.stderr ?? ''}`,
        );
    }
    return child.stdout;
}

function git(...args) {
    return run('git', ['-c', 'core.autocrlf=false', '-c', 'core.eol=lf', '-C', repository, ...args]).trim();
}

export function sha256(bytes) {
    return `sha256:${createHash('sha256').update(bytes).digest('hex')}`;
}

/** Refuses a toolchain other than the qualified one (`rustc -vV` output). */
function assertToolchain(versionOutput) {
    function field(name) {
        return new RegExp(`^${name}: (.+)$`, 'mu').exec(versionOutput)?.[1]?.trim();
    }
    const actual = { rustc: field('release'), commit: field('commit-hash'), llvm: field('LLVM version') };
    if (JSON.stringify(actual) !== JSON.stringify(RUST_TOOLCHAIN)) {
        throw new Error(
            `Rust toolchain ${JSON.stringify(actual)} is not the qualified ${JSON.stringify(RUST_TOOLCHAIN)}`,
        );
    }
}

/** The git trees and blobs of FRONT_EXPORT_PATHS at `commit`: a key that changes whenever the build's input does. */
export function frontSourceKey(commit) {
    const ids = [...FRONT_EXPORT_PATHS, ...FRONT_BUILD_DEFINITION_PATHS].map(
        (path) => `${path} ${git('rev-parse', `${commit}:${path}`)}`,
    );
    return sha256(`${FRONT_RECORD_SCHEMA}\n${ids.join('\n')}\n${JSON.stringify(frontBuildDefinition())}\n`);
}

/**
 * The scripts that define how a front is built: this one and the engines' qualification scripts it takes the builder
 * images, toolchain and build environment from. Their git objects are part of the source key, so a change to the
 * pinned image or toolchain is a new key.
 */
export const FRONT_BUILD_DEFINITION_PATHS = Object.freeze([
    'release/build-front.mjs',
    'reasoner/qualification/verify-binary-reproducible.mjs',
    'shacl/qualification/verify-binary-reproducible.mjs',
]);

/** What this script builds with, as loaded: every target's image, the toolchain, the flags and the epoch. */
function frontBuildDefinition() {
    return {
        targets: Object.fromEntries(
            FRONT_TARGETS.map((target) => [
                target,
                { image: TARGETS[target].image ?? null, rustflags: frontRustflagsRecord(target) },
            ]),
        ),
        toolchain: RUST_TOOLCHAIN,
        sourceDateEpoch: FRONT_SOURCE_DATE_EPOCH,
        builderMemory: BUILDER_MEMORY,
    };
}

/**
 * Whether a front build record was made the way this script builds `target` now: the same builder image (none on
 * macOS), toolchain, flags and source date epoch.
 */
export function builtAsDefined(record, target) {
    const image = Object.hasOwn(TARGETS, target) ? TARGETS[target].image : undefined;
    return (
        record.target === target &&
        record.builderImage === image &&
        JSON.stringify(record.toolchain) === JSON.stringify(RUST_TOOLCHAIN) &&
        record.rustflags === frontRustflagsRecord(target) &&
        String(record.sourceDateEpoch) === FRONT_SOURCE_DATE_EPOCH
    );
}

/** The commit's FRONT_EXPORT_PATHS, extracted into `<root>/<label>`; returns that directory. */
export function exportSource(commit, root, label) {
    const directory = join(root, label);
    mkdirSync(directory);
    const archive = join(root, `${label}.tar`);
    git('archive', '--format=tar', `--output=${archive}`, commit, '--', ...FRONT_EXPORT_PATHS);
    run('tar', ['-xf', archive, '-C', directory]);
    rmSync(archive);
    return directory;
}

/**
 * The Cargo configuration files that would reach a build of `target` from the export at `exportRoot`: those Cargo
 * finds from the build's working directory (native-cli) up, and in the Cargo home. A Linux front builds in its
 * builder image, which mounts the export at /work and has its own Cargo home, so only the export's files reach it; a
 * native build also reads the directories above the export and `cargoHome`. Any target is accepted, so a test can run
 * the discovery for every release platform without compiling.
 */
export function frontCargoConfiguration(target, exportRoot, cargoHome) {
    const found = cargoConfigurationFiles(join(exportRoot, 'native-cli'), cargoHome);
    if (Object.hasOwn(TARGETS, target) && TARGETS[target].docker !== undefined) {
        return found.filter((path) => path.startsWith(`${exportRoot}${sep}`));
    }
    return found;
}

/** Refuses a build that Cargo configuration would reach: the front's flags are the plan's, on every target. */
function refuseCargoConfiguration(target, exportRoot, cargoHome) {
    const configuration = frontCargoConfiguration(target, exportRoot, cargoHome);
    if (configuration.length > 0) {
        throw new Error(`Cargo configuration would reach the build: ${configuration.join(', ')}`);
    }
}

/** One clean build of the export at `exportRoot` into `targetDirectory`; returns the plan and the binary. */
function buildOnce(target, exportRoot, targetDirectory, sourceDateEpoch) {
    const host = { platform: process.platform, arch: process.arch };
    mkdirSync(targetDirectory);
    if (definitionOf(target, host).docker !== undefined) {
        refuseCargoConfiguration(target, exportRoot, process.env.CARGO_HOME ?? join(homedir(), '.cargo'));
        const plan = planFrontBuild(target, host, {}, sourceDateEpoch);
        const owner = typeof process.getuid === 'function' ? `${process.getuid()}:${process.getgid()}` : undefined;
        const handBack = owner === undefined ? '' : ` && chown -R ${owner} /target`;
        const output = run('docker', [
            'run',
            '--rm',
            '--platform',
            plan.dockerPlatform,
            '--memory',
            BUILDER_MEMORY,
            '--memory-swap',
            BUILDER_MEMORY,
            '--cpus',
            builderCpus(),
            '--mount',
            `type=bind,source=${exportRoot},target=/work,readonly`,
            '--mount',
            `type=bind,source=${targetDirectory},target=/target`,
            '--workdir',
            '/work/native-cli',
            plan.image,
            ...nicedShell(`rustc -vV && ${plan.command}${handBack}`),
        ]);
        assertToolchain(output);
        return { plan, binary: join(targetDirectory, plan.binaryRelativePath) };
    }
    // A runner with no Cargo home yet: Cargo would create it during the build, and the remap needs its real path now.
    mkdirSync(process.env.CARGO_HOME ?? join(homedir(), '.cargo'), { recursive: true });
    const cargoHome = realpathSync(process.env.CARGO_HOME ?? join(homedir(), '.cargo'));
    const plan = planFrontBuild(target, host, { exportRoot, cargoHome }, sourceDateEpoch);
    refuseCargoConfiguration(target, exportRoot, cargoHome);
    const env = nativeBuildEnvironment(process.env, plan, targetDirectory);
    const cwd = join(exportRoot, 'native-cli');
    assertToolchain(run('rustup', ['run', RUST_TOOLCHAIN.rustc, 'rustc', '-vV'], { env, cwd }));
    run('rustup', plan.args, { env, cwd, stdio: ['ignore', 'pipe', 'inherit'] });
    const binary = join(targetDirectory, plan.binaryRelativePath);
    if (target.endsWith('-apple-darwin')) {
        // Apple silicon runs only signed code: ad hoc, as the single executable (release/lib/sea.mjs).
        run('codesign', ['--sign', '-', '--force', binary]);
        run('codesign', ['--verify', binary]);
    }
    return { plan, binary };
}

/**
 * The front's `--version`, run where this host can run it, with a temporary home and no telemetry, so nothing is
 * written to the user's state; undefined for a binary of another architecture.
 */
function reportedVersion(binary, target) {
    const native =
        (process.arch === 'x64' && target.startsWith('x86_64-')) ||
        (process.arch === 'arm64' && target.startsWith('aarch64-'));
    if (!native) {
        return undefined;
    }
    const home = mkdtempSync(join(realpathSync(tmpdir()), 'erden-front-version-'));
    try {
        const env = {
            PATH: process.env.PATH ?? '',
            HOME: home,
            XDG_CONFIG_HOME: join(home, '.config'),
            DO_NOT_TRACK: '1',
        };
        return run(binary, ['--version'], { env }).trim();
    } finally {
        rmSync(home, { recursive: true, force: true });
    }
}

/**
 * Builds the front of `target` from `commit` into `out` (twice and compared, or once with `once`); returns the record
 * it writes beside the binary.
 */
export function buildFront({ target, commit, out, once = false, sourceDateEpoch = FRONT_SOURCE_DATE_EPOCH }) {
    definitionOf(target, { platform: process.platform, arch: process.arch });
    const resolved = git('rev-parse', '--verify', `${commit}^{commit}`);
    const version = JSON.parse(git('show', `${resolved}:apps/cli/package.json`)).version;
    mkdirSync(out, { recursive: true });
    const temporary = mkdtempSync(join(realpathSync(tmpdir()), 'erden-front-build-'));
    try {
        const labels = once ? ['a'] : ['a', 'b'];
        const builds = labels.map((label) =>
            buildOnce(
                target,
                exportSource(resolved, temporary, `export-${label}`),
                join(temporary, `target-${label}`),
                sourceDateEpoch,
            ),
        );
        const runs = builds.map((build, index) => ({
            label: `clean-target-${labels[index]}`,
            bytes: statSync(build.binary).size,
            sha256: sha256(readFileSync(build.binary)),
        }));
        const reproducible = !once && runs[0].sha256 === runs[1].sha256 && runs[0].bytes === runs[1].bytes;
        if (!once && !reproducible) {
            if (builds[0].plan.kind === 'docker') {
                throw new Error(`The ${target} front is not byte reproducible: ${runs[0].sha256} vs ${runs[1].sha256}`);
            }
            warnInJobSummary(
                `${target} front: the two clean builds differ (${runs[0].sha256} vs ${runs[1].sha256}); the first is kept`,
            );
        }
        mkdirSync(join(out, target), { recursive: true });
        const binary = join(out, target, 'erden');
        copyFileSync(builds[0].binary, binary);
        const reported = reportedVersion(binary, target);
        if (reported !== undefined && reported !== version) {
            throw new Error(`The ${target} front prints ${reported}, not the CLI version ${version}`);
        }
        const record = {
            schema: FRONT_RECORD_SCHEMA,
            version,
            sourceCommit: resolved,
            sourceKey: frontSourceKey(resolved),
            cargoLockDigest: sha256(readFileSync(join(temporary, 'export-a', 'native-cli', 'Cargo.lock'))),
            sourceDateEpoch: Number(sourceDateEpoch),
            toolchain: RUST_TOOLCHAIN,
            host: { platform: process.platform, arch: process.arch },
            target,
            ...(builds[0].plan.kind === 'docker'
                ? { builderImage: builds[0].plan.image, builderPlatform: builds[0].plan.dockerPlatform }
                : {}),
            rustflags: builds[0].plan.rustflagsRecord,
            bytes: runs[0].bytes,
            sha256: runs[0].sha256,
            runs,
            ...(reported === undefined ? {} : { reportedVersion: reported }),
            result: once ? 'single-build' : reproducible ? 'byte-identical' : 'native-builds-differ',
        };
        writeFileSync(join(out, `${target}.json`), `${JSON.stringify(record, null, 2)}\n`);
        return record;
    } finally {
        rmSync(temporary, { recursive: true, force: true, maxRetries: 5 });
    }
}

/**
 * A single build of `target`'s front from `commit` for a test (`once`), kept in `cache` under its source key so a
 * later run with the same sources reuses it; without `cache`, built into `out`. Returns the binary and its record.
 */
export function testFront({ target, commit = 'HEAD', cache, out }) {
    const resolved = git('rev-parse', '--verify', `${commit}^{commit}`);
    const key = frontSourceKey(resolved).slice('sha256:'.length);
    const directory = cache === undefined ? out : join(cache, `${key}-${target}`);
    const binary = join(directory, target, 'erden');
    const recordPath = join(directory, `${target}.json`);
    if (cache !== undefined && existsSync(recordPath) && existsSync(binary)) {
        const record = JSON.parse(readFileSync(recordPath, 'utf8'));
        if (
            record.sha256 === sha256(readFileSync(binary)) &&
            record.sourceKey === `sha256:${key}` &&
            builtAsDefined(record, target)
        ) {
            return { binary, record: recordPath };
        }
    }
    if (cache === undefined) {
        buildFront({ target, commit: resolved, out: directory, once: true });
        return { binary, record: recordPath };
    }
    mkdirSync(cache, { recursive: true });
    const staging = mkdtempSync(join(cache, `.${key}-`));
    try {
        buildFront({ target, commit: resolved, out: staging, once: true });
        rmSync(directory, { recursive: true, force: true });
        renameSync(staging, directory);
    } finally {
        rmSync(staging, { recursive: true, force: true });
    }
    return { binary, record: recordPath };
}

function main() {
    const { values, positionals } = parseArgs({
        allowPositionals: true,
        options: {
            out: { type: 'string' },
            commit: { type: 'string', default: 'HEAD' },
            once: { type: 'boolean', default: false },
            'source-date-epoch': { type: 'string', default: FRONT_SOURCE_DATE_EPOCH },
        },
    });
    const [target] = positionals;
    if (target === undefined || positionals.length !== 1 || values.out === undefined) {
        throw new Error('Usage: build-front.mjs <target> --out <directory> [--commit <sha>] [--once]');
    }
    if (!/^[0-9]+$/u.test(values['source-date-epoch'])) {
        throw new Error('The source date epoch must be a whole number of seconds');
    }
    const record = buildFront({
        target,
        commit: values.commit,
        out: resolve(values.out),
        once: values.once,
        sourceDateEpoch: values['source-date-epoch'],
    });
    process.stdout.write(`${target}: ${record.sha256} (${String(record.bytes)} bytes); ${record.result}\n`);
}

if (import.meta.main) {
    main();
}
