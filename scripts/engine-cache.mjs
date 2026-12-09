// A host-shared cache of the engine binaries (erden-reasoner, erden-shacl) that the gate needs, so that no worktree
// rebuilds one that another worktree already built from the same inputs.
//
//   node scripts/engine-cache.mjs ensure <reasoner|shacl> [--musl]   install (or point at) the engine for HEAD
//   node scripts/engine-cache.mjs key <reasoner|shacl> [--musl]      print the cache key and entry directory
//
// An entry is `<root>/<engine>/<key>/`, with a `manifest.json` (the SHA-256 of every file) and the files under
// `files/`, mirrored by repository-relative path. The key hashes everything that determines the binary: the git
// objects of the engine crate, Cargo.toml, Cargo.lock, rust-toolchain.toml, the build scripts (flags, layout), the
// distribution pins (artifacts.js), the pinned builder image and the target. On a miss the repository's own build
// script runs once, under a per-key flock, and the entry is renamed into place only when complete.
//
// The default build (glibc) is installed exactly where the build script puts it, then checked with the script's own
// `--check` (the recorded inputs, bytes and, where the pins are set, the pin). With `--musl` the entry holds the
// `verify-binary-reproducible.mjs` output directory and `ensure` prints the path of the binary inside it.
import { execFileSync, spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import {
    chmodSync,
    copyFileSync,
    existsSync,
    mkdirSync,
    mkdtempSync,
    readFileSync,
    readdirSync,
    renameSync,
    rmSync,
    statSync,
    writeFileSync,
} from 'node:fs';
import { dirname, join, relative, resolve, sep } from 'node:path';
import { pathToFileURL } from 'node:url';

const repository = resolve(import.meta.dirname, '..');

export const DEFAULT_CACHE_ROOT = '/mnt/fast/cache/erden-engines';
/** Bump to invalidate every entry when this helper's layout or key changes. */
export const KEY_VERSION = 1;

export const ENGINES = Object.freeze({
    reasoner: {
        directory: 'reasoner',
        crate: 'erden-reasoner',
        binary: 'erden-reasoner',
        anchors: 'QUALIFIED_REASONER_ARTIFACTS',
    },
    shacl: { directory: 'shacl', crate: 'erden-shacl', binary: 'erden-shacl', anchors: 'QUALIFIED_SHACL_ARTIFACTS' },
});

const TARGETS = Object.freeze({
    x64: { gnu: 'x86_64-unknown-linux-gnu', musl: 'x86_64-unknown-linux-musl' },
    arm64: { gnu: 'aarch64-unknown-linux-gnu', musl: 'aarch64-unknown-linux-musl' },
});

export function cacheRoot(environment = process.env) {
    return environment.ERDEN_ENGINE_CACHE ?? DEFAULT_CACHE_ROOT;
}

export function hostTarget(variant = 'gnu', platform = process.platform, arch = process.arch) {
    const target = platform === 'linux' ? TARGETS[arch]?.[variant] : undefined;
    if (target === undefined) {
        throw new Error(`The engine cache serves Linux x64 and arm64 hosts, not ${platform} ${arch}`);
    }
    return target;
}

export function sha256File(path) {
    return `sha256:${createHash('sha256').update(readFileSync(path)).digest('hex')}`;
}

/** The files and trees (relative to the repository) whose git objects determine an engine build. */
export function inputPaths(engine) {
    const { directory, crate } = ENGINES[engine];
    return [
        `${directory}/${crate}`,
        `${directory}/Cargo.toml`,
        `${directory}/Cargo.lock`,
        `${directory}/rust-toolchain.toml`,
        `${directory}/qualification/verify-binary-reproducible.mjs`,
        `${directory}/qualification/build-from-source.mjs`,
        `${directory}/distribution/src/artifacts.js`,
    ];
}

/** The cache key: a SHA-256 over canonical JSON of the inputs, the builder image digest, the target and the variant. */
export function cacheKey({ engine, variant, target, inputs, builderImage }) {
    const canonical = JSON.stringify({
        version: KEY_VERSION,
        engine,
        variant,
        target,
        builderImage,
        inputs: Object.fromEntries(Object.entries(inputs).sort(([a], [b]) => a.localeCompare(b))),
    });
    return createHash('sha256').update(canonical).digest('hex');
}

export function entryDirectory(root, engine, key) {
    return join(root, engine, key);
}

function listFiles(directory) {
    const found = [];
    for (const name of readdirSync(directory, { withFileTypes: true })) {
        const path = join(directory, name.name);
        if (name.isDirectory()) {
            found.push(...listFiles(path));
        } else {
            found.push(path);
        }
    }
    return found;
}

/**
 * Writes an entry for `key` under `root`: every file in `files` (repository-relative paths below `base`) goes below
 * `files/`, with a manifest of digests, built in a temporary directory beside the entry and renamed into place. An
 * entry that already exists is kept.
 */
export function storeEntry({ root, engine, key, base, files, describe = {} }) {
    const final = entryDirectory(root, engine, key);
    if (existsSync(final)) {
        return final;
    }
    mkdirSync(join(root, engine), { recursive: true });
    const temporary = mkdtempSync(join(root, engine, `.tmp-${key.slice(0, 12)}-`));
    try {
        const manifest = { version: KEY_VERSION, key, ...describe, files: {} };
        for (const relativePath of files) {
            const source = join(base, relativePath);
            const target = join(temporary, 'files', relativePath);
            mkdirSync(dirname(target), { recursive: true });
            copyFileSync(source, target);
            chmodSync(target, statSync(source).mode & 0o777);
            manifest.files[relativePath.split(sep).join('/')] = sha256File(target);
        }
        writeFileSync(join(temporary, 'manifest.json'), `${JSON.stringify(manifest, null, 2)}\n`);
        renameSync(temporary, final);
    } catch (error) {
        rmSync(temporary, { recursive: true, force: true });
        if (existsSync(final)) {
            return final;
        }
        throw error;
    }
    return final;
}

/** The manifest of an entry, or an error that names the entry and how to drop it when a file differs from its digest. */
export function verifyEntry(entry) {
    const manifest = JSON.parse(readFileSync(join(entry, 'manifest.json'), 'utf8'));
    for (const [path, digest] of Object.entries(manifest.files)) {
        const stored = join(entry, 'files', path);
        if (!existsSync(stored) || sha256File(stored) !== digest) {
            throw new Error(
                `The cached engine file ${path} in ${entry} does not match its recorded digest ${digest}. ` +
                    `The entry is corrupt: delete the directory ${entry} and rerun the gate to rebuild it.`,
            );
        }
    }
    return manifest;
}

/** Copies the files of a verified entry to `base`, where the build would have put them. */
export function restoreEntry({ entry, base }) {
    const manifest = verifyEntry(entry);
    for (const path of Object.keys(manifest.files)) {
        const target = join(base, path);
        mkdirSync(dirname(target), { recursive: true });
        rmSync(target, { force: true });
        copyFileSync(join(entry, 'files', path), target);
        chmodSync(target, statSync(join(entry, 'files', path)).mode & 0o777);
    }
    return manifest;
}

function git(...args) {
    return execFileSync('git', ['-C', repository, ...args], { encoding: 'utf8' }).trim();
}

async function describeEngine(engine, variant) {
    const { directory } = ENGINES[engine];
    const target = hostTarget(variant);
    const paths = inputPaths(engine);
    const dirty = git('status', '--porcelain', '--', ...paths);
    if (dirty !== '') {
        throw new Error(`The ${engine} build inputs differ from HEAD; commit them first, as the build does:\n${dirty}`);
    }
    const inputs = Object.fromEntries(paths.map((path) => [path, git('rev-parse', `HEAD:${path}`)]));
    const verify = await import(
        pathToFileURL(join(repository, directory, 'qualification', 'verify-binary-reproducible.mjs'))
    );
    // The reasoner's and (on main) the shacl script's own lookup; else the one pinned glibc image, the only target here.
    const builderImage =
        typeof verify.builderImageOf === 'function' ? verify.builderImageOf(target) : verify.LINUX_BUILDER_IMAGE;
    if (typeof builderImage !== 'string') {
        throw new Error(`No pinned builder image for ${target}`);
    }
    const key = cacheKey({ engine, variant, target, inputs, builderImage });
    return { engine, variant, target, key, builderImage, inputs, verify };
}

function anchorOf(engine, target) {
    return import(pathToFileURL(join(repository, ENGINES[engine].directory, 'distribution', 'src', 'index.js'))).then(
        (module) => Object.values(module[ENGINES[engine].anchors]).find((entry) => entry.target === target),
    );
}

async function platformDirectory(engine, target) {
    const module = await import(
        pathToFileURL(join(repository, ENGINES[engine].directory, 'qualification', 'finalize-artifacts.mjs'))
    );
    const platform = module.PLATFORMS.find((entry) => entry.target === target);
    if (platform === undefined) {
        throw new Error(`No ${engine} platform for ${target}`);
    }
    return platform.directory;
}

/**
 * Where the glibc build script leaves its output, repository-relative, and the binary to check against the pin. The
 * platform package's `bin/` is part of the output only when the pin is set (the script installs it only then) or for
 * erden-shacl, whose only output it is.
 */
async function installedFiles(engine, target) {
    const { directory, binary } = ENGINES[engine];
    const platform = await platformDirectory(engine, target);
    const packaged = `${directory}/${platform}/bin/${binary}`;
    if (engine === 'shacl') {
        return { files: [packaged], binary: packaged };
    }
    const anchor = await anchorOf(engine, target);
    const built = `${directory}/source-build/${target}/${binary}`;
    const files = [built, `${directory}/source-build/${target}.json`];
    if (anchor?.sha256 !== null && anchor?.sha256 !== undefined) {
        files.push(packaged);
    }
    return { files, binary: built };
}

function builderEnvironment() {
    return { ...process.env, TMPDIR: process.env.TMPDIR ?? '/mnt/fast/tmp' };
}

function run(file, args, options = {}) {
    const result = spawnSync(file, args, { cwd: repository, stdio: 'inherit', env: builderEnvironment(), ...options });
    if (result.status !== 0) {
        throw new Error(`${file} ${args.join(' ')} exited with ${String(result.status ?? result.signal)}`);
    }
}

/** Wraps a build the way the gate wraps heavy work: a systemd scope with a 16G memory cap, at the lowest priority. */
function heavy(argv) {
    if (process.env.ERDEN_GATE_WRAPPED === '1') {
        return argv;
    }
    return ['systemd-run', '--user', '--scope', '-q', '-p', 'MemoryMax=16G', 'nice', '-n', '19', ...argv];
}

function checkInstalled(description) {
    const { engine } = description;
    const script = `${ENGINES[engine].directory}/qualification/build-from-source.mjs`;
    const result = spawnSync(process.execPath, [script, '--check'], { cwd: repository, encoding: 'utf8' });
    if (result.status !== 0) {
        throw new Error(
            `The cached ${engine} engine ${description.key} is not the build of this checkout's pinned source:\n` +
                `${result.stderr}${result.stdout}Delete ${entryDirectory(cacheRoot(), engine, description.key)} and rerun the gate to rebuild it.`,
        );
    }
}

async function checkAgainstPin(description, binary) {
    const anchor = await anchorOf(description.engine, description.target);
    if (anchor === undefined || anchor.sha256 === null || anchor.sha256 === undefined) {
        return undefined;
    }
    const actual = sha256File(binary);
    if (actual !== anchor.sha256) {
        throw new Error(
            `The ${description.engine} binary ${binary} is ${actual}, not the pinned ${anchor.sha256} for ${description.target}. ` +
                `If the cache entry is stale, delete ${entryDirectory(cacheRoot(), description.engine, description.key)} and rerun; ` +
                'otherwise the pin or the source changed and the pin must be re-minted.',
        );
    }
    return anchor.sha256;
}

/** Builds with the repository's script into a scratch location and stores the result; called with the key lock held. */
async function buildAndStore(description, root) {
    const { engine, variant, target, key } = description;
    const { directory, binary } = ENGINES[engine];
    if (existsSync(entryDirectory(root, engine, key))) {
        return;
    }
    if (variant === 'gnu') {
        run(...spreadCommand(heavy([process.execPath, `${directory}/qualification/build-from-source.mjs`])));
        checkInstalled(description);
        const { files, binary: installed } = await installedFiles(engine, target);
        await checkAgainstPin(description, join(repository, installed));
        storeEntry({
            root,
            engine,
            key,
            base: repository,
            files,
            describe: { engine, variant, target, builderImage: description.builderImage },
        });
        return;
    }
    mkdirSync(root, { recursive: true });
    const scratch = mkdtempSync(join(root, `.build-${key.slice(0, 12)}-`));
    try {
        const commit = git('rev-parse', 'HEAD');
        run(
            ...spreadCommand(
                heavy([
                    process.execPath,
                    `${directory}/qualification/verify-binary-reproducible.mjs`,
                    target,
                    '--commit',
                    commit,
                    '--out',
                    scratch,
                ]),
            ),
        );
        const built = join(scratch, target, binary);
        await checkAgainstPin(description, built);
        const files = listFiles(scratch).map((path) => relative(scratch, path));
        storeEntry({
            root,
            engine,
            key,
            base: scratch,
            files,
            describe: { engine, variant, target, builderImage: description.builderImage },
        });
    } finally {
        rmSync(scratch, { recursive: true, force: true });
    }
}

function spreadCommand(argv) {
    return [argv[0], argv.slice(1)];
}

/**
 * Makes the engine for HEAD available. glibc: installs it where the build script puts it and returns that binary's
 * path. musl: returns the path of the binary inside the cache entry (read-only; do not modify it).
 */
export async function ensureEngine(engine, { variant = 'gnu', root = cacheRoot() } = {}) {
    const description = await describeEngine(engine, variant);
    const { key, target } = description;
    const entry = entryDirectory(root, engine, key);
    if (!existsSync(entry)) {
        mkdirSync(join(root, engine), { recursive: true });
        const lock = join(root, engine, `${key}.lock`);
        // The inner process takes the per-key lock, rechecks, builds and stores; a concurrent gate waits on the lock.
        const result = spawnSync(
            'flock',
            [lock, process.execPath, import.meta.filename, 'build', engine, ...(variant === 'musl' ? ['--musl'] : [])],
            {
                cwd: repository,
                stdio: 'inherit',
                env: { ...builderEnvironment(), ERDEN_ENGINE_CACHE: root },
            },
        );
        if (result.status !== 0) {
            throw new Error(
                `The ${engine} ${variant} engine build failed (exit ${String(result.status ?? result.signal)})`,
            );
        }
        process.stdout.write(`engine-cache: ${engine} ${variant} ${target} ${key.slice(0, 12)}: built and stored\n`);
    } else {
        process.stdout.write(`engine-cache: ${engine} ${variant} ${target} ${key.slice(0, 12)}: hit\n`);
    }
    if (variant === 'musl') {
        verifyEntry(entry);
        const binary = join(entry, 'files', target, ENGINES[engine].binary);
        await checkAgainstPin(description, binary);
        return binary;
    }
    restoreEntry({ entry, base: repository });
    checkInstalled(description);
    const { binary } = await installedFiles(engine, target);
    await checkAgainstPin(description, join(repository, binary));
    return join(repository, binary);
}

async function main() {
    const [command, engine, ...flags] = process.argv.slice(2);
    if (!['ensure', 'key', 'build'].includes(command) || ENGINES[engine] === undefined) {
        throw new Error('Usage: engine-cache.mjs <ensure|key> <reasoner|shacl> [--musl]');
    }
    const variant = flags.includes('--musl') ? 'musl' : 'gnu';
    const root = cacheRoot();
    if (command === 'key') {
        const { key } = await describeEngine(engine, variant);
        process.stdout.write(`${key}\n${entryDirectory(root, engine, key)}\n`);
    } else if (command === 'build') {
        await buildAndStore(await describeEngine(engine, variant), root);
    } else {
        process.stdout.write(`${await ensureEngine(engine, { variant, root })}\n`);
    }
}

if (import.meta.main) {
    main().catch((error) => {
        process.stderr.write(`${error instanceof Error ? error.message : String(error)}\n`);
        process.exitCode = 1;
    });
}
