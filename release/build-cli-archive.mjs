// Builds one platform's CLI archive twice, each from its own `git archive` export of the commit, and refuses unless
// the two are byte-identical. Each build installs the export offline from the lockfile, builds the runtime packages,
// deploys `@erden/cli` with its locked production dependencies (`pnpm deploy --prod`, hoisted, so the tree has no links),
// drops pnpm's install-time state files, and puts both engine binaries at their platform packages' `bin/` paths. From
// that deployment it writes the archive tree (lib/sea.mjs): the pinned Node.js as a single executable application with
// the CLI bundled in (`lib/erden-node` on Unix, `bin\erden.exe` on Windows), on Unix the native front as `bin/erden`
// (release/build-front.mjs, given as --front with its build record), `bin/den`, and the `lib/` files the CLI still reads
// from disk (lib/bundle.mjs), with LICENSE, NOTICE and THIRD-PARTY-NOTICES/ for everything the deployment and the front
// hold. The Node.js archive, the engine binaries and the front are checked against their pins and record first. The first build's tree is then run as a user would
// (smoke.mjs) before it is archived, so a run that wrote into the tree would differ from the second build. Linux and
// macOS get a .tar.xz beside the .tar.gz; Windows gets a .zip.
//
// Usage: node release/build-cli-archive.mjs --node <official archive> --reasoner <binary> --shacl <binary>
//            [--front <binary> --front-record <record>] --out <directory> [--commit <sha>] [--source-date-epoch <seconds>]
//        node release/build-cli-archive.mjs --tree <directory> (--node <official archive> | --node-executable <node>)
//            --reasoner <binary> --shacl <binary> [--front <binary> --front-record <record>] [--commit <sha>]
//            [--facts <directory>]
//
// --front and --front-record are required on the platforms that ship a front (every Unix one) and refused on Windows.
//
// --tree builds the archive tree once, runs it (smoke.mjs) and leaves it in <directory>, unarchived: the distribution
// test of the archive layout (scripts/test-cli-archive.mjs). With --facts <directory>, it also writes there the facts the
// third-party IP evaluation (release/third-party-ip/evaluate.mjs) reads with the tree: facts.json (every file the
// build wrote and where it came from, the bundle's esbuild metafile inputs, the front, the single executable's inputs),
// bundle.cjs and erden.blob. Only there may
// Node.js come from an executable of the
// pinned version, such as the one running the test, instead of the pinned archive; that tree has no Node.js notice.
import { execFileSync, spawnSync } from 'node:child_process';
import {
    chmodSync,
    copyFileSync,
    cpSync,
    existsSync,
    mkdirSync,
    mkdtempSync,
    readFileSync,
    readdirSync,
    realpathSync,
    rmSync,
    writeFileSync,
} from 'node:fs';
import { tmpdir } from 'node:os';
import { basename, dirname, join, resolve } from 'node:path';
import { pathToFileURL } from 'node:url';
import { parseArgs } from 'node:util';

import { cargoLockDigest, noticeSetOf } from '../native-cli/qualification/generate-notices.mjs';
import { warnInJobSummary } from '../scripts/lib/ci-warning.mjs';

import { FRONT_RECORD_SCHEMA, builtAsDefined, frontSourceKey, frontTargetOf } from './build-front.mjs';
import { writeArchives, xzVersion } from './lib/archive.mjs';
import { normalizeDeployedWorkspace, prepareLockedDeployment } from './lib/deploy.mjs';
import { copyEngineNotices, writeNpmNotices } from './lib/notices.mjs';
import { RELEASE_PLATFORMS, archiveName, assertPinned, hostPlatform } from './lib/platforms.mjs';
import { writeSeaTree } from './lib/sea.mjs';
import { smokeTest } from './lib/smoke.mjs';
import { FACTS_SCHEMA, canonicalJson, filesUnder } from './third-party-ip/evaluate.mjs';
import { loadPolicy, parseStrictJson } from './third-party-ip/licenses.mjs';

const release = import.meta.dirname;
const repository = resolve(release, '..');
const windows = process.platform === 'win32';
// The system tar for the Node.js archive: on Windows its own bsdtar, which reads the zip Node.js ships there. A Git Bash
// step puts Git's GNU tar, which reads no zip, ahead of it on the PATH.
const SYSTEM_TAR = windows ? join(process.env.SystemRoot ?? 'C:\\Windows', 'System32', 'tar.exe') : 'tar';

function run(command, args, options = {}) {
    const child = windows
        ? spawnSync(process.env.ComSpec ?? 'cmd.exe', ['/d', '/s', '/c', [command, ...args].join(' ')], {
              encoding: 'utf8',
              windowsHide: true,
              maxBuffer: 1 << 28,
              ...options,
          })
        : spawnSync(command, args, { encoding: 'utf8', maxBuffer: 1 << 28, ...options });
    if (child.status !== 0) {
        throw new Error(
            `${command} ${args.join(' ')} failed (${String(child.status)}): ${child.stderr}${child.stdout}`,
        );
    }
    return child.stdout;
}

/**
 * The store the workspace's install filled, as a `--store-dir` argument. pnpm keeps a store per drive or filesystem, so
 * an export in a temporary directory elsewhere (C: on a Windows runner whose checkout and store are on D:) would
 * otherwise look in an empty store and fail offline. On Windows `run` passes its command line through cmd unquoted,
 * so a store path with spaces is not supported there.
 */
function workspaceStoreArguments() {
    const store = dirname(run('pnpm', ['store', 'path'], { cwd: repository }).trim());
    return ['--store-dir', store];
}

function git(...args) {
    return execFileSync('git', ['-c', 'core.autocrlf=false', '-c', 'core.eol=lf', '-C', repository, ...args], {
        encoding: 'utf8',
        windowsHide: true,
    }).trim();
}

/** The commit's tree as `git archive` writes it, extracted into `directory`. */
function exportSource(commit, directory) {
    mkdirSync(directory, { recursive: true });
    const archive = join(directory, '..', `${basename(directory)}.tar`);
    git('archive', '--format=tar', `--output=${archive}`, commit);
    run('tar', ['-xf', basename(archive), '-C', basename(directory)], { cwd: dirname(directory) });
    rmSync(archive);
}

/**
 * pnpm 11 and later check each lockfile entry's publish date against `minimumReleaseAge`, which needs registry
 * metadata an offline build does not have. The online `pnpm install --frozen-lockfile` before a build checks the same
 * committed lockfile, and the deployment's lockfile is a projection of it, so the offline steps skip that check.
 */
const OFFLINE_POLICY = ['--config.minimum-release-age=0'];

/** pnpm's files that record when or how the install ran, and the link farm a launcher never uses. */
function dropInstallState(nodeModules) {
    for (const name of readdirSync(nodeModules)) {
        if (
            name === '.bin' ||
            name === '.modules.yaml' ||
            name === '.pnpm' ||
            name.startsWith('.pnpm-workspace-state')
        ) {
            rmSync(join(nodeModules, name), { recursive: true, force: true });
        }
    }
    for (const entry of readdirSync(nodeModules, { withFileTypes: true, recursive: true })) {
        if (entry.isDirectory() && entry.name === '.bin') {
            rmSync(join(entry.parentPath, entry.name), { recursive: true, force: true });
        }
    }
}

/**
 * The Node.js executable and its LICENSE from the official archive, extracted with the system tar. A runtime with an
 * imageExecutable (linux-arm64-musl) runs where that image's executable is at its path (the musl build container of
 * build-musl-archive.mjs), checked against its pin; its archive is the official source tarball, which gives only the
 * LICENSE.
 */
function extractNode(nodeArchive, runtime, directory) {
    mkdirSync(directory, { recursive: true });
    copyFileSync(nodeArchive, join(directory, basename(nodeArchive)));
    const topName = runtime.file.replace(/\.(?:tar\.(?:gz|xz)|zip)$/u, '');
    const top = join(directory, topName);
    const image = runtime.imageExecutable;
    if (image !== undefined) {
        run(SYSTEM_TAR, ['-xf', basename(nodeArchive), `${topName}/LICENSE`], { cwd: directory });
        assertPinned(image.path, image, `Node.js ${image.path} of ${image.image}`);
        return { executable: image.path, license: join(top, 'LICENSE') };
    }
    run(SYSTEM_TAR, ['-xf', basename(nodeArchive)], { cwd: directory });
    return { executable: join(top, runtime.executable), license: join(top, 'LICENSE') };
}

/** One build of the archive tree from an export, at `stage`. */
async function buildStage(source, stage, inputs) {
    run('pnpm', ['install', '--frozen-lockfile', '--offline', '--ignore-scripts', ...inputs.store, ...OFFLINE_POLICY], {
        cwd: source,
    });
    run('pnpm', ['run', 'build:runtime'], { cwd: source });
    // The full deployment, which the bundle is built from and the notices are written from; the archive holds only
    // its sidecar files.
    const lib = join(dirname(stage), 'deployed');
    const deployment = prepareLockedDeployment(source);
    // Project the shared lockfile instead of legacy deploy's unlocked resolution. Only this temporary export's
    // injection setting changes; the dependency graph stays fixed. Unused workspace patches do not apply here.
    const deploy = [
        'deploy',
        '--prod',
        '--offline',
        '--ignore-scripts',
        ...inputs.store,
        '--config.node-linker=hoisted',
        '--config.inject-workspace-packages=true',
        ...OFFLINE_POLICY,
    ];
    run('pnpm', ['--filter', '@erden/cli', ...deploy, '--config.allow-unused-patches=true', lib], { cwd: source });
    const nodeModules = join(lib, 'node_modules');
    dropInstallState(nodeModules);
    normalizeDeployedWorkspace(source, lib, deployment.lockfile);
    for (const engine of inputs.engines) {
        const packageRoot = join(nodeModules, ...engine.packageName.split('/'));
        const metadata = JSON.parse(readFileSync(join(packageRoot, 'metadata.json'), 'utf8'));
        if (metadata.binary?.sha256 !== engine.pin.sha256 || metadata.binary?.bytes !== engine.pin.bytes) {
            throw new Error(`${engine.packageName}/metadata.json does not pin the binary its resolver pins`);
        }
        const destination = join(packageRoot, engine.pin.binaryPath);
        mkdirSync(dirname(destination), { recursive: true });
        copyFileSync(engine.binary, destination);
        chmodSync(destination, 0o755);
    }
    const node =
        inputs.nodeExecutable === undefined
            ? extractNode(inputs.nodeArchive, inputs.nodeRuntime, join(dirname(stage), 'node-runtime'))
            : { executable: inputs.nodeExecutable, license: undefined };
    const {
        record: sea,
        bundle,
        sidecar,
        executable,
    } = await writeSeaTree({
        deployed: lib,
        node: node.executable,
        os: inputs.platform.os,
        enginePackages: inputs.engines.map((engine) => engine.packageName),
        stage,
        work: join(dirname(stage), 'sea'),
    });
    copyFileSync(join(source, 'LICENSE'), join(stage, 'LICENSE'));
    copyFileSync(join(source, 'NOTICE'), join(stage, 'NOTICE'));
    const notices = join(stage, 'THIRD-PARTY-NOTICES');
    const policy = parseStrictJson(
        readFileSync(join(source, 'release/license-policy.json'), 'utf8'),
        'release/license-policy.json',
    );
    // Every package of the deployment: the bundle holds the code of some (incorporated), the sidecar some files of
    // others (redistributed), and the notices list each.
    const incorporated = new Set(bundle.inputs.map((input) => `${input.package}@${input.version}`));
    const ipPolicy = loadPolicy(join(source, 'release/third-party-ip/policy.json'));
    const packages = writeNpmNotices(nodeModules, notices, policy, '@erden/', { incorporated, ipPolicy });
    if (node.license !== undefined) {
        mkdirSync(join(notices, 'node.js'));
        copyFileSync(node.license, join(notices, 'node.js', 'LICENSE'));
    }
    copyEngineNotices(join(source, 'reasoner/qualification'), notices, 'erden-reasoner');
    copyEngineNotices(join(source, 'shacl/qualification'), notices, 'erden-shacl');
    if (inputs.front !== undefined) {
        writeFront(source, stage, notices, inputs.front);
    }
    // What the third-party IP evaluation reads besides the tree: where each file the build wrote came from, and the
    // bundle with its metafile inputs.
    const origins = new Map([
        ['LICENSE', 'license'],
        ['NOTICE', 'license'],
        [sea.path, 'single-executable'],
        ...sidecar.map((path) => [path, 'sidecar']),
        ...filesUnder(notices).map((path) => [`THIRD-PARTY-NOTICES/${path}`, 'notices']),
        ...['bin/den', 'bin/den.cmd'].filter((path) => existsSync(join(stage, path))).map((path) => [path, 'launcher']),
        ...(inputs.front === undefined ? [] : [['bin/erden', 'front']]),
    ]);
    const facts = {
        schema: FACTS_SCHEMA,
        platform: inputs.platformName,
        files: [...origins].sort(([a], [b]) => (a < b ? -1 : 1)).map(([path, origin]) => ({ path, origin })),
        bundle: { sha256: bundle.sha256, bytes: bundle.bytes, inputs: bundle.inputs },
        // The single executable's inputs: the Node.js executable it was built from (its SHA-256; a copy is kept
        // beside facts.json as node, as the extracted one is removed with the build's temporary directory) and the
        // blob (erden.blob beside facts.json).
        executable: {
            path: sea.path,
            os: executable.os,
            node: { sha256: executable.node.sha256 },
            blob: { sha256: executable.blob.sha256 },
            prepared: sea.executable,
        },
        front:
            inputs.front === undefined
                ? null
                : {
                      path: 'bin/erden',
                      target: inputs.front.record.target,
                      sha256: inputs.front.record.sha256,
                      // How it was compiled, for the evaluation's own check of what each crate compiled in.
                      toolchain: inputs.front.record.toolchain,
                      rustflags: inputs.front.record.rustflags,
                  },
    };
    return {
        packages,
        dependencyLockDigest: deployment.digest,
        sea,
        facts: {
            json: canonicalJson(facts),
            bundle: bundle.path,
            blob: executable.blob.path,
            node: executable.node.path,
        },
    };
}

/**
 * Puts the native front at `bin/erden` (mode 0755) and its notices and SBOM, the committed ones of its notice set
 * (native-cli/qualification/), at THIRD-PARTY-NOTICES/erden-front/. Refuses notices of another Cargo.lock than the
 * front was built from.
 */
function writeFront(source, stage, notices, front) {
    const qualification = join(source, 'native-cli', 'qualification');
    const index = JSON.parse(readFileSync(join(qualification, 'front-notices.json'), 'utf8'));
    const lock = cargoLockDigest(join(source, 'native-cli'));
    if (index.cargoLockSha256 !== lock || front.record.cargoLockDigest !== lock) {
        throw new Error(
            `The front's notices (${index.cargoLockSha256}) or build (${front.record.cargoLockDigest}) are not of native-cli/Cargo.lock ${lock}; run native-cli/qualification/generate-notices.mjs`,
        );
    }
    const set = noticeSetOf(front.record.target);
    if (index.targets[front.record.target] !== set) {
        throw new Error(`native-cli/qualification/front-notices.json does not name ${front.record.target}'s notices`);
    }
    const destination = join(stage, 'bin', 'erden');
    copyFileSync(front.binary, destination);
    chmodSync(destination, 0o755);
    const target = join(notices, 'erden-front');
    mkdirSync(target, { recursive: true });
    for (const name of ['THIRD-PARTY-NOTICES.md', 'licenses', 'sbom.json']) {
        cpSync(join(qualification, set, name), join(target, name), { recursive: true });
    }
}

/**
 * The front of `platform` (--front, --front-record), checked against its record: a front build record of this
 * platform's target and of the commit's CLI version, whose binary is the bytes it names. Undefined on a platform that
 * ships no front (Windows), which refuses one. The front must be built from the commit's sources: its record's source
 * key (the git objects it was built from) is the commit's.
 */
export function checkedFront(values, platformName, version, commit) {
    const target = frontTargetOf(platformName);
    if (target === undefined) {
        if (values.front !== undefined || values['front-record'] !== undefined) {
            throw new Error(`${platformName} ships no native front; its single executable stays bin\\erden.exe`);
        }
        return undefined;
    }
    if (values.front === undefined || values['front-record'] === undefined) {
        throw new Error(`${platformName} ships the native front: --front and --front-record are required`);
    }
    const record = JSON.parse(readFileSync(values['front-record'], 'utf8'));
    if (record.schema !== FRONT_RECORD_SCHEMA || record.target !== target || record.version !== version) {
        throw new Error(
            `${values['front-record']} is not a front build record of ${target} for the CLI ${version} (${String(record.schema)}, ${String(record.target)}, ${String(record.version)})`,
        );
    }
    if (record.sourceKey !== frontSourceKey(commit)) {
        throw new Error(`${values['front-record']} is of a front built from other sources than ${commit}`);
    }
    if (!builtAsDefined(record, target)) {
        throw new Error(
            `${values['front-record']} is of a front built with another image, toolchain, flags or epoch than release/build-front.mjs defines`,
        );
    }
    assertPinned(values.front, record, `The ${target} front`);
    return { binary: resolve(values.front), record };
}

/** The build record's account of the front: what it is, how it was built, and that it reproduced. */
function frontSummary(front) {
    if (front === undefined) {
        return undefined;
    }
    const { record } = front;
    return {
        path: 'bin/erden',
        target: record.target,
        sha256: record.sha256,
        bytes: record.bytes,
        sourceCommit: record.sourceCommit,
        sourceKey: record.sourceKey,
        cargoLockDigest: record.cargoLockDigest,
        // With the sources (sourceCommit), what rebuilds the front byte for byte: release/build-front.mjs.
        sourceDateEpoch: record.sourceDateEpoch,
        toolchain: record.toolchain,
        ...(record.builderImage === undefined ? {} : { builderImage: record.builderImage }),
        rustflags: record.rustflags,
        result: record.result,
    };
}

/** The engine pins of the exported tree for a platform; refuses a platform an engine has no pins for. */
async function enginePins(source, platform) {
    const reasoner = await import(pathToFileURL(join(source, 'reasoner/distribution/src/artifacts.js')).href);
    const shacl = await import(pathToFileURL(join(source, 'shacl/distribution/src/artifacts.js')).href);
    const pins = {
        reasoner: reasoner.QUALIFIED_REASONER_ARTIFACTS[platform.engineKey],
        shacl: shacl.QUALIFIED_ARTIFACTS[platform.engineKey],
    };
    for (const [name, pin] of Object.entries(pins)) {
        if (pin?.sha256 === null || pin?.sha256 === undefined) {
            throw new Error(`The ${name} has no pins for ${platform.engineKey}; mint the engine first`);
        }
    }
    return pins;
}

async function main() {
    const { values } = parseArgs({
        options: {
            node: { type: 'string' },
            reasoner: { type: 'string' },
            shacl: { type: 'string' },
            out: { type: 'string' },
            tree: { type: 'string' },
            front: { type: 'string' },
            'front-record': { type: 'string' },
            'node-executable': { type: 'string' },
            commit: { type: 'string', default: 'HEAD' },
            'source-date-epoch': { type: 'string' },
            facts: { type: 'string' },
        },
    });
    const tree = values.tree === undefined ? undefined : resolve(values.tree);
    for (const name of ['reasoner', 'shacl', ...(tree === undefined ? ['node', 'out'] : [])]) {
        if (values[name] === undefined) {
            throw new Error(`--${name} is required`);
        }
    }
    if (tree !== undefined && (values.node === undefined) === (values['node-executable'] === undefined)) {
        throw new Error('--tree needs one of --node and --node-executable');
    }
    if (tree === undefined && values['node-executable'] !== undefined) {
        throw new Error('--node-executable is only for --tree; an archive ships the pinned Node.js archive');
    }
    if (tree === undefined && values.facts !== undefined) {
        throw new Error('--facts is only for --tree');
    }
    const platformName = hostPlatform();
    if (platformName === undefined) {
        throw new Error(`No release platform for ${process.platform} ${process.arch}`);
    }
    const platform = RELEASE_PLATFORMS[platformName];
    const commit = git('rev-parse', '--verify', `${values.commit}^{commit}`);
    const epoch = Number(
        values['source-date-epoch'] ?? process.env.SOURCE_DATE_EPOCH ?? git('show', '-s', '--format=%ct', commit),
    );
    if (!Number.isSafeInteger(epoch) || epoch < 315532800) {
        throw new Error('The source date epoch must be 1980 or later');
    }
    const version = JSON.parse(git('show', `${commit}:apps/cli/package.json`)).version;
    const front = checkedFront(values, platformName, version, commit);
    // An archive ships a front proved to reproduce (on macOS, built natively, a difference is a warning, as for the
    // engines); a single build is for the --tree test only.
    const acceptedFront =
        front?.record.result === 'byte-identical' ||
        (front?.record.result === 'native-builds-differ' && platform.os === 'darwin');
    if (tree === undefined && front !== undefined && !acceptedFront) {
        throw new Error(
            `The ${front.record.target} front's build is ${String(front.record.result)}, not byte-identical`,
        );
    }
    const nodeRuntimes = JSON.parse(git('show', `${commit}:release/node-runtime.json`));
    const nodeRuntime = nodeRuntimes.platforms[platformName];
    const nodeExecutable = values['node-executable'] === undefined ? undefined : resolve(values['node-executable']);
    if (nodeExecutable === undefined) {
        assertPinned(values.node, nodeRuntime, `Node.js ${nodeRuntimes.version} for ${platformName}`);
    } else {
        const reported = execFileSync(nodeExecutable, ['--version'], { encoding: 'utf8' }).trim();
        if (reported !== `v${nodeRuntimes.version}`) {
            throw new Error(`${nodeExecutable} is Node.js ${reported}, not the pinned ${nodeRuntimes.version}`);
        }
    }
    const out = tree === undefined ? resolve(values.out) : undefined;
    if (out !== undefined) {
        mkdirSync(out, { recursive: true });
    }
    const name = archiveName(version, platformName);
    const names = platform.xz ? [name, archiveName(version, platformName, 'tar.xz')] : [name];
    const prefix = name.replace(/\.(?:tar\.gz|zip)$/u, '');
    const store = workspaceStoreArguments();
    // The native real path expands a Windows 8.3 short name, so the smoke run's tree has no aliased parent.
    const temporary = mkdtempSync(join(realpathSync.native(tmpdir()), 'erden-cli-archive-'));
    try {
        const runs = [];
        let smoke;
        let pins;
        for (const label of tree === undefined ? ['a', 'b'] : ['a']) {
            const source = join(temporary, label, 'source');
            exportSource(commit, source);
            pins ??= await enginePins(source, platform);
            const engines = [
                { packageName: pins.reasoner.packageName, pin: pins.reasoner, binary: values.reasoner },
                { packageName: pins.shacl.packageName, pin: pins.shacl, binary: values.shacl },
            ];
            for (const engine of engines) {
                assertPinned(engine.binary, engine.pin, engine.packageName);
            }
            const stage = join(temporary, label, prefix);
            const { packages, dependencyLockDigest, sea, facts } = await buildStage(source, stage, {
                engines,
                nodeArchive: values.node === undefined ? undefined : resolve(values.node),
                nodeExecutable,
                nodeRuntime,
                platform,
                platformName,
                store,
                front,
            });
            if (label === 'a') {
                // The front answers the native check on linux-x64 (glibc) only: there the smoke run checks it too.
                smoke = smokeTest(stage, join(source, 'examples/erden-demo'), {
                    nativeFixture:
                        front?.record.target === 'x86_64-unknown-linux-gnu'
                            ? join(source, 'bench', 'latency', 'fixtures', 'pass')
                            : undefined,
                });
            }
            if (tree !== undefined) {
                rmSync(tree, { recursive: true, force: true });
                cpSync(stage, tree, { recursive: true });
                if (values.facts !== undefined) {
                    rmSync(values.facts, { recursive: true, force: true });
                    mkdirSync(values.facts, { recursive: true });
                    writeFileSync(join(values.facts, 'facts.json'), facts.json);
                    copyFileSync(facts.bundle, join(values.facts, 'bundle.cjs'));
                    copyFileSync(facts.blob, join(values.facts, 'erden.blob'));
                    // Before the build's temporary directory (and the Node.js executable extracted into it) goes.
                    copyFileSync(facts.node, join(values.facts, 'node'));
                }
                process.stdout.write(
                    `${JSON.stringify({ tree, smoke, singleExecutable: sea, front: frontSummary(front) })}\n`,
                );
                return;
            }
            const archives = writeArchives(
                stage,
                prefix,
                names.map((file) => join(temporary, label, file)),
                epoch,
            ).map((archive, index) => ({ file: names[index], ...archive }));
            runs.push({ label, packages, dependencyLockDigest, sea, archives });
        }
        const reproducible = runs[0].archives.every(
            (archive, index) =>
                archive.sha256 === runs[1].archives[index].sha256 && archive.bytes === runs[1].archives[index].bytes,
        );
        // On Linux a difference fails the build. On Windows and macOS, whose runner images no pin covers, it is a
        // warning and the first build is kept: the pins name its bytes, and the tag publishes exactly those.
        function digests(build) {
            return build.archives.map((archive) => archive.sha256).join(', ');
        }
        if (!reproducible && process.platform === 'linux') {
            throw new Error(`${name} is not reproducible: ${digests(runs[0])} vs ${digests(runs[1])}`);
        }
        if (!reproducible) {
            warnInJobSummary(
                `${name}: the two builds differ (${digests(runs[0])} vs ${digests(runs[1])}); the first is kept`,
            );
        }
        for (const file of names) {
            copyFileSync(join(temporary, 'a', file), join(out, file));
        }
        const [primary, xz] = runs[0].archives;
        const record = {
            schema: 'erden.cli-archive-build/v1',
            version,
            platform: platformName,
            sourceCommit: commit,
            sourceDateEpoch: epoch,
            archive: primary,
            ...(xz === undefined ? {} : { xzArchive: { ...xz, xz: xzVersion() } }),
            node: {
                version: nodeRuntimes.version,
                file: nodeRuntime.file,
                sha256: nodeRuntime.sha256,
                ...(nodeRuntime.imageExecutable === undefined
                    ? {}
                    : {
                          imageExecutable: {
                              image: nodeRuntime.imageExecutable.image,
                              path: nodeRuntime.imageExecutable.path,
                              sha256: nodeRuntime.imageExecutable.sha256,
                          },
                      }),
            },
            singleExecutable: runs[0].sea,
            ...(front === undefined ? {} : { front: frontSummary(front) }),
            dependencyLockDigest: runs[0].dependencyLockDigest,
            engines: {
                reasoner: { packageName: pins.reasoner.packageName, sha256: pins.reasoner.sha256 },
                shacl: { packageName: pins.shacl.packageName, sha256: pins.shacl.sha256 },
            },
            npmPackages: runs[0].packages,
            runs: runs.map(({ label, archives }) => ({ label, archives })),
            smoke,
            result: reproducible ? 'byte-identical' : 'native-builds-differ',
        };
        writeFileSync(join(out, `${platformName}.json`), `${JSON.stringify(record, null, 2)}\n`);
        for (const archive of runs[0].archives) {
            process.stdout.write(
                `${archive.file}: ${archive.sha256} (${String(archive.bytes)} bytes); ${reproducible ? 'both builds match' : 'the first build kept'}\n`,
            );
        }
    } finally {
        if (existsSync(temporary)) {
            rmSync(temporary, { recursive: true, force: true, maxRetries: 5 });
        }
    }
}

if (import.meta.main) {
    await main();
}
