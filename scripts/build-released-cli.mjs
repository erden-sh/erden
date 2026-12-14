// Builds the CLI of a released tag, for the store compatibility test
// (packages/project/test/store-registration-compat.test.ts), into a cache directory keyed by the tag's commit:
//
//   node scripts/build-released-cli.mjs [--offline] [<tag>...]
//
// Each tag's tree is extracted with `git archive` into `.cache/released-cli/<tag>-<commit>/` under the
// worktree, installed from the lockfile it shipped with, and only the CLI and the workspace packages it
// depends on are built. A tree is complete when its `.erden-built` stamp names the commit; a later run reuses it, and
// an incomplete one is rebuilt. Prints `<tag> <path to apps/cli/dist/bin.js>` per tag. `--offline` installs from the
// local pnpm store only (the gate); without it pnpm may download (CI).
import { spawnSync } from 'node:child_process';
import {
    chmodSync,
    copyFileSync,
    existsSync,
    mkdirSync,
    readFileSync,
    readdirSync,
    renameSync,
    rmSync,
    writeFileSync,
} from 'node:fs';
import { join, resolve } from 'node:path';

const repository = resolve(import.meta.dirname, '..');

/**
 * The tags the compatibility test runs. Every release from 0.2.0 has the current registrations layout, but a release
 * runs only with its own pinned engines, and only those that HEAD pins too are at hand (from the engine cache): 0.3.x.
 * 0.2.x pins another reasoner, whose binary comes only from its reproducible build or its npm package.
 */
export const RELEASED_CLI_TAGS = Object.freeze(['v0.3.0', 'v0.3.1']);
/** `{ "tags": [...], "builds": { "<tag>": "<bin.js>" } }` in the cache root, written after each build. */
export const RELEASED_CLI_MANIFEST = 'released-cli.json';
const ENGINES = Object.freeze({ reasoner: 'erden-reasoner', shacl: 'erden-shacl' });
/** Bump when what a complete tree holds changes, so older trees are rebuilt. */
const TREE_FORMAT = 'released-cli/2';

export function releasedCliRoot(root = join(repository, '.cache', 'released-cli')) {
    return root;
}

function run(argv, options) {
    const result = spawnSync(argv[0], argv.slice(1), { stdio: ['ignore', 'inherit', 'inherit'], ...options });
    if (result.status !== 0) {
        throw new Error(`${argv.join(' ')} exited ${String(result.status ?? result.signal)}`);
    }
}

function commitOf(tag) {
    const result = spawnSync('git', ['rev-parse', '--verify', `${tag}^{commit}`], {
        cwd: repository,
        encoding: 'utf8',
    });
    if (result.status !== 0) {
        throw new Error(`The tag ${tag} is not in this clone; fetch it with \`git fetch --tags\``);
    }
    return result.stdout.trim();
}

function builtTree(tag, root) {
    const commit = commitOf(tag);
    const directory = join(root, `${tag}-${commit.slice(0, 12)}`);
    const stamp = join(directory, '.erden-built');
    const bin = join(directory, 'apps', 'cli', 'dist', 'bin.js');
    const built = existsSync(stamp) && readFileSync(stamp, 'utf8') === `${commit} ${TREE_FORMAT}\n` && existsSync(bin);
    return { commit, directory, stamp, bin, built };
}

/**
 * Gives the tree the engine binaries it pins, from this worktree (`node scripts/engine-cache.mjs ensure <engine>`
 * installs them): for each platform package with a binary here, the tag's package must pin the same binary, byte for
 * byte the same metadata.json.
 */
function installEngines(tree, tag) {
    for (const [engine, executable] of Object.entries(ENGINES)) {
        const binary = process.platform === 'win32' ? `${executable}.exe` : executable;
        const platforms = readdirSync(join(repository, engine), { withFileTypes: true }).filter(
            (entry) => entry.isDirectory() && existsSync(join(repository, engine, entry.name, 'bin', binary)),
        );
        if (platforms.length === 0) {
            throw new Error(`No ${binary} here to give ${tag}; run \`node scripts/engine-cache.mjs ensure ${engine}\``);
        }
        for (const { name } of platforms) {
            const metadata = join(engine, name, 'metadata.json');
            if (!readFileSync(join(repository, metadata)).equals(readFileSync(join(tree, metadata)))) {
                throw new Error(`${tag} pins another ${binary} for ${name} than this worktree`);
            }
            mkdirSync(join(tree, engine, name, 'bin'), { recursive: true });
            copyFileSync(join(repository, engine, name, 'bin', binary), join(tree, engine, name, 'bin', binary));
            chmodSync(join(tree, engine, name, 'bin', binary), 0o755);
        }
    }
}

/** Builds one tag's CLI unless its stamped tree exists; returns the path of its `bin.js`. */
export function buildReleasedCli(tag, { offline = false, root = releasedCliRoot() } = {}) {
    const { commit, directory, stamp, bin, built } = builtTree(tag, root);
    if (built) {
        return bin;
    }
    rmSync(directory, { recursive: true, force: true });
    const partial = `${directory}.partial`;
    rmSync(partial, { recursive: true, force: true });
    mkdirSync(partial, { recursive: true });
    const archive = spawnSync('git', ['archive', '--format=tar', commit], {
        cwd: repository,
        maxBuffer: 1024 * 1024 * 1024,
    });
    if (archive.status !== 0) {
        throw new Error(`git archive ${tag} exited ${String(archive.status)}`);
    }
    run(['tar', '-x', '-C', partial], { input: archive.stdout, stdio: ['pipe', 'inherit', 'inherit'] });
    // The release's own lockfile; no lifecycle scripts (they download engines the store test does not use).
    // 0.2.x declares Node ^24; the test runs every release on the current Node, as users who upgraded Node do.
    run(
        [
            'pnpm',
            'install',
            '--frozen-lockfile',
            '--ignore-scripts',
            '--config.engine-strict=false',
            ...(offline ? ['--offline'] : []),
        ],
        {
            cwd: partial,
            env: { ...process.env, CI: '1' },
        },
    );
    run(['pnpm', 'exec', 'turbo', 'run', 'build', '--filter=@erden/cli...'], {
        cwd: partial,
        env: { ...process.env, TURBO_TELEMETRY_DISABLED: '1', DO_NOT_TRACK: '1' },
    });
    installEngines(partial, tag);
    renameSync(partial, directory);
    writeFileSync(stamp, `${commit} ${TREE_FORMAT}\n`);
    return bin;
}

if (import.meta.url === `file://${process.argv[1]}`) {
    const args = process.argv.slice(2);
    const offline = args.includes('--offline');
    const tags = args.filter((value) => !value.startsWith('--'));
    const root = releasedCliRoot();
    const builds = {};
    for (const tag of tags.length === 0 ? RELEASED_CLI_TAGS : tags) {
        builds[tag] = buildReleasedCli(tag, { offline, root });
        process.stdout.write(`${tag} ${builds[tag]}\n`);
    }
    for (const tag of RELEASED_CLI_TAGS) {
        const tree = builds[tag] === undefined ? builtTree(tag, root) : null;
        if (tree?.built === true) {
            builds[tag] = tree.bin;
        }
    }
    // What the compatibility test reads (it imports nothing from scripts/): the tags it must run and their builds.
    writeFileSync(
        join(root, RELEASED_CLI_MANIFEST),
        `${JSON.stringify({ tags: RELEASED_CLI_TAGS, builds }, null, 4)}\n`,
    );
}
