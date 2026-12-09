// Applies the pins of an engine mint to this checkout, so they can be committed and pushed:
//
//   pnpm engine:apply-mint [--pr <number> | --run <id>]
//
// The engine-mint workflow (or a dispatched release.yml engine mint) uploads the `engine-mint` artifact: the pin files
// as changed.tar, deleted.txt, and meta.json. This downloads it with `gh`, accepts only pin paths (scripts/lib/engine-pins.mjs),
// writes them, and regenerates pnpm-lock.yaml locally. With neither option, the pull request of the current branch.
import { execFileSync, spawnSync } from 'node:child_process';
import { existsSync, mkdtempSync, readFileSync, realpathSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { parseArgs } from 'node:util';

import { ENGINE_PINS_DOC, isPinPath } from './lib/engine-pins.mjs';

const root = resolve(import.meta.dirname, '..');

/** The paths of a tar listing, or an error naming the first one that is not a pin file. */
export function checkedPaths(listing) {
    const paths = listing.split('\n').filter(Boolean);
    for (const path of paths) {
        if (path.endsWith('/')) {
            continue;
        } // a directory entry
        if (!isPinPath(path)) {
            throw new Error(`the artifact holds ${path}, which is not an engine pin file; nothing was applied`);
        }
    }
    return paths.filter((path) => !path.endsWith('/'));
}

/** The newest run of the engine-mint workflow for `headSha`, from `gh run list --json` rows. */
export function pickRun(runs, headSha) {
    return runs
        .filter((run) => run.headSha === headSha && run.status !== undefined)
        .sort((a, b) => b.databaseId - a.databaseId)[0];
}

function gh(...args) {
    const child = spawnSync('gh', args, { cwd: root, encoding: 'utf8' });
    if (child.status !== 0) {
        throw new Error(`gh ${args.join(' ')} failed: ${child.stderr || child.stdout}`);
    }
    return child.stdout;
}

function findRun(prArgument) {
    const view = JSON.parse(
        gh('pr', 'view', ...(prArgument ? [prArgument] : []), '--json', 'number,headRefOid,headRefName'),
    );
    const runs = JSON.parse(
        gh(
            'run',
            'list',
            '-w',
            'engine-mint.yml',
            '-b',
            view.headRefName,
            '-L',
            '30',
            '--json',
            'databaseId,headSha,status,conclusion',
        ),
    );
    const run = pickRun(runs, view.headRefOid);
    if (run === undefined) {
        throw new Error(
            `no engine-mint run for PR #${String(view.number)} at ${view.headRefOid}. Push it (the workflow runs only when engine inputs changed), or pass --run <id>. ${ENGINE_PINS_DOC}`,
        );
    }
    if (run.status !== 'completed') {
        throw new Error(
            `run ${String(run.databaseId)} has not finished: gh run watch ${String(run.databaseId)}, then run this again`,
        );
    }
    if (run.conclusion !== 'success') {
        throw new Error(
            `run ${String(run.databaseId)} ${run.conclusion}: gh run view ${String(run.databaseId)} --log-failed`,
        );
    }
    return run.databaseId;
}

function main() {
    const { values } = parseArgs({ options: { pr: { type: 'string' }, run: { type: 'string' } } });
    if (values.pr !== undefined && values.run !== undefined) {
        throw new Error('Use --pr or --run, not both');
    }
    const run = values.run ?? String(findRun(values.pr));
    if (!/^\d+$/u.test(run)) {
        throw new Error('The run id must be a number');
    }
    const directory = mkdtempSync(join(realpathSync.native(tmpdir()), 'erden-engine-mint-'));
    try {
        const downloaded = spawnSync('gh', ['run', 'download', run, '-n', 'engine-mint', '-D', directory], {
            cwd: root,
            encoding: 'utf8',
        });
        if (downloaded.status !== 0 || !existsSync(join(directory, 'changed.tar'))) {
            throw new Error(
                `run ${run} has no engine-mint artifact: its pins already match the source, it failed, or the artifact expired (90 days). ${downloaded.stderr}`,
            );
        }
        const tar = join(directory, 'changed.tar');
        const paths = checkedPaths(execFileSync('tar', ['-tf', tar], { encoding: 'utf8' }));
        const deleted = existsSync(join(directory, 'deleted.txt'))
            ? checkedPaths(readFileSync(join(directory, 'deleted.txt'), 'utf8'))
            : [];
        // pnpm-lock.yaml is regenerated below from this checkout's lock, not taken from the mint's merge checkout.
        execFileSync('tar', ['-xf', tar, '-C', root], { stdio: 'inherit' });
        for (const path of deleted) {
            rmSync(resolve(root, path), { force: true });
        }
        execFileSync('pnpm', ['install', '--lockfile-only', '--ignore-scripts'], { cwd: root, stdio: 'inherit' });
        console.log(
            `Applied ${String(paths.length)} pin files from run ${run}${deleted.length > 0 ? ` and removed ${String(deleted.length)}` : ''}.`,
        );
        console.log(
            'Next: git add -A reasoner shacl pnpm-lock.yaml && git commit -m "chore(engine): pin the minted engines" && git push',
        );
    } finally {
        rmSync(directory, { recursive: true, force: true });
    }
}

if (import.meta.main) {
    main();
}
