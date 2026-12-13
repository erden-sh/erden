// Turns a mint's engine builds into pins in this checkout (engine-pins.yml): runs both engines' finalize scripts on the
// downloaded builds, then keeps every pin file they changed, except a mint record that only changed its run.
//
// A finalize script always rewrites its engine's mint record (reasoner/qualification/mint.json,
// shacl/qualification/binary-reproducibility.json), if only to name this run. The record is still a pin: it names the
// crate source tree, lock and flags the binaries were built from, and the check job refuses a checkout whose source is
// not the recorded one (`finalize-artifacts.mjs --matches-source`). So a record is kept as changed whenever the
// committed one did not match this checkout's source, even when the rebuilt binaries are byte for byte the pinned ones
// (a change to the crate's tests, say): only a new record makes such a change pinnable. A record is put back only when
// the committed one already matched the source and none of that engine's other pin files changed, which is the one case
// where the new record differs in nothing but its run.
//
// Usage: node scripts/engine-mint-finalize.mjs --artifacts <dir> --run-id <id>
import { execFileSync, spawnSync } from 'node:child_process';
import { join, resolve } from 'node:path';
import { parseArgs } from 'node:util';

const root = resolve(import.meta.dirname, '..');

/** Each engine's mint record. */
export const MINT_RECORDS = Object.freeze({
    reasoner: 'reasoner/qualification/mint.json',
    shacl: 'shacl/qualification/binary-reproducibility.json',
});

/**
 * The engines whose rewritten mint record must be put back: the committed record matched this checkout's source
 * (`matchedSource[engine]`) and no pin file of that engine other than its record changed (`changedPaths`, repository
 * relative). Every other engine's record stays as the finalize script wrote it.
 */
export function recordsToRestore({ matchedSource, changedPaths }) {
    return Object.keys(MINT_RECORDS).filter(
        (engine) =>
            matchedSource[engine] === true &&
            !changedPaths.some((path) => path.startsWith(`${engine}/`) && path !== MINT_RECORDS[engine]),
    );
}

/** The repository-relative paths `git status --porcelain` lists under reasoner/ and shacl/. */
export function porcelainPaths(output) {
    return output
        .split('\n')
        .filter((line) => line.length > 3)
        .map((line) => line.slice(3))
        .map((path) => (path.includes(' -> ') ? path.slice(path.indexOf(' -> ') + 4) : path));
}

function matchesSource(engine) {
    return (
        spawnSync(
            process.execPath,
            [join(root, engine, 'qualification', 'finalize-artifacts.mjs'), '--matches-source'],
            {
                cwd: root,
                stdio: ['ignore', 'ignore', 'ignore'],
            },
        ).status === 0
    );
}

function main() {
    const { values } = parseArgs({ options: { artifacts: { type: 'string' }, 'run-id': { type: 'string' } } });
    if (values.artifacts === undefined || values['run-id'] === undefined || !/^\d+$/u.test(values['run-id'])) {
        throw new Error('Usage: node scripts/engine-mint-finalize.mjs --artifacts <dir> --run-id <id>');
    }
    const artifacts = resolve(values.artifacts);
    // Read before the finalize scripts rewrite the records.
    const matchedSource = { reasoner: matchesSource('reasoner'), shacl: matchesSource('shacl') };
    for (const [engine, determinism] of [
        ['reasoner', 'determinism-comparison'],
        ['shacl', 'shacl-determinism-comparison'],
    ]) {
        execFileSync(
            process.execPath,
            [
                join(root, engine, 'qualification', 'finalize-artifacts.mjs'),
                '--artifacts',
                artifacts,
                '--determinism',
                join(artifacts, determinism),
                '--run-id',
                values['run-id'],
            ],
            { cwd: root, stdio: 'inherit' },
        );
    }
    const changedPaths = porcelainPaths(
        execFileSync('git', ['status', '--porcelain', '--untracked-files=all', '--', 'reasoner', 'shacl'], {
            cwd: root,
            encoding: 'utf8',
        }),
    );
    for (const engine of recordsToRestore({ matchedSource, changedPaths })) {
        execFileSync('git', ['checkout', '--', MINT_RECORDS[engine]], { cwd: root });
    }
    for (const engine of Object.keys(MINT_RECORDS)) {
        console.log(
            `${engine}: the committed pins ${matchedSource[engine] ? 'matched' : 'did not match'} this checkout's source`,
        );
    }
}

if (import.meta.main) {
    main();
}
