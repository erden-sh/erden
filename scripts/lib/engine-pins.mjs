// What a stale engine pin means and what to do about it, shared by every check that can find one, and which files are
// pins (what an engine mint writes and `pnpm engine:apply-mint` accepts). See docs/engine-pins.md.
import { existsSync } from 'node:fs';
import { join, posix } from 'node:path';

export const ENGINE_PINS_DOC = 'https://github.com/erden-sh/erden/blob/main/docs/engine-pins.md';

/** The advice appended to a failure that means the committed engine pins are not what the sources build. */
export function stalePinsAdvice() {
    return [
        '',
        'The engine sources (reasoner/ or shacl/) changed, so the committed engine pins are stale: the pinned binaries are',
        'not what this source builds. Pins come from an engine mint, which CI runs for you on the pull request.',
        '  0. Where a local gate guards pushes (reasoner only): pnpm engine:unpin, commit that, and gate it.',
        '  1. Push the branch and open the pull request. The "engine-mint" workflow builds both engines on native runners',
        '     and uploads the new pins as the engine-mint artifact:  gh run list -w engine-mint.yml',
        '  2. When that run has finished:  pnpm engine:apply-mint --pr <number>   (the number is found from the branch when omitted)',
        '  3. Commit what it changed and push:  git add -A reasoner shacl pnpm-lock.yaml && git commit -m "chore(engine): pin the minted engines"',
        `More: ${ENGINE_PINS_DOC}`,
        '',
    ].join('\n');
}

/** Runs `action`; a failure comes back with the stale-pins advice appended to its message. */
export function withStalePinsAdvice(action) {
    try {
        return action();
    } catch (error) {
        const message = error instanceof Error ? error.message : String(error);
        throw new Error(`${message}\n${stalePinsAdvice()}`, { cause: error });
    }
}

const PLATFORM_DIRECTORIES = [
    'linux-x64-gnu',
    'linux-arm64-gnu',
    'linux-x64-musl',
    'linux-arm64-musl',
    'darwin-arm64',
    'win32-x64-msvc',
];
const PLATFORM_FILES = new Set([
    'package.json',
    'metadata.json',
    'README.md',
    'LICENSE',
    'NOTICE',
    'THIRD-PARTY-NOTICES.md',
    'test/index.test.ts',
]);
const FIXED_PINS = new Set([
    'reasoner/distribution/src/artifacts.js',
    'reasoner/distribution/package.json',
    'reasoner/qualification/mint.json',
    'shacl/distribution/src/artifacts.js',
    'shacl/distribution/package.json',
    'shacl/qualification/binary-reproducibility.json',
]);

/** Whether a repository-relative path is one an engine mint writes: a platform package's pin files, the anchors, the resolver's manifest or the record. */
export function isPinPath(path) {
    if (
        typeof path !== 'string' ||
        path.includes('\\') ||
        path !== posix.normalize(path) ||
        path.startsWith('/') ||
        path.startsWith('../')
    ) {
        return false;
    }
    if (FIXED_PINS.has(path)) {
        return true;
    }
    const [engine, directory, ...rest] = path.split('/');
    return (
        (engine === 'reasoner' || engine === 'shacl') &&
        PLATFORM_DIRECTORIES.includes(directory) &&
        PLATFORM_FILES.has(rest.join('/'))
    );
}

/** Whether a path is an engine input: under reasoner/ or shacl/ and not a pin. */
export function isEngineInput(path) {
    return (path.startsWith('reasoner/') || path.startsWith('shacl/')) && !isPinPath(path);
}

/**
 * Whether the reasoner is in the state `pnpm engine:unpin` leaves: no mint record. A branch that changes the reasoner
 * commits that state to pass the local gate and open its pull request; the mint's pin commit replaces it before merge,
 * and CI's `check` job refuses it (scripts/engine-pins-present.mjs), so `main` never holds it.
 */
export function reasonerUnpinned(root) {
    return !existsSync(join(root, 'reasoner', 'qualification', 'mint.json'));
}
