// Fills the third-party IP evaluator's npm tarball cache (sources.mjs npmTarballs, in node_modules/.cache): the
// tarball of every package the evaluation of a built tree reads, downloaded from the registry pnpm uses (or the
// lockfile's own tarball URL) and kept only when its SHA-512 is pnpm-lock.yaml's integrity, and the Node.js archive
// release/node-runtime.json pins for the tree's platform. This is the evaluator's
// only network access; a warm cache makes it a no-op, and the evaluation itself never fetches.
//
// Usage: node release/third-party-ip/fetch.mjs --tree <dir> --facts <dir> [--source <repository>]
import { execFileSync } from 'node:child_process';
import { mkdirSync, readFileSync, renameSync, rmSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { parseArgs } from 'node:util';

import { evaluate, readPnpmLock } from './evaluate.mjs';
import { integrityOf, npmCachePath, npmTarballs, pinnedNodeExecutable, tarballUrl } from './sources.mjs';

/** Fetches the tarballs the evaluation of `tree` reads into the cache; returns the packages fetched. */
export function fetchTarballs({ source, tree, facts, cache = npmCachePath(source) }) {
    const lock = readPnpmLock(source);
    // On Windows pnpm is a .cmd script, which only a shell runs.
    const registry = execFileSync('pnpm', ['config', 'get', 'registry'], {
        cwd: source,
        encoding: 'utf8',
        shell: process.platform === 'win32',
    }).trim();
    const fetched = [];
    function fetch(name, version, integrity, path) {
        const url = tarballUrl(name, version, registry, lock.packages?.[`${name}@${version}`]?.resolution);
        mkdirSync(dirname(path), { recursive: true });
        const partial = `${path}.partial`;
        execFileSync('curl', ['-fsSL', '--retry', '3', '-A', 'research-script/0.1', '-o', partial, url]);
        if (integrityOf(readFileSync(partial)) !== integrity) {
            rmSync(partial, { force: true });
            throw new Error(`${url} is not of the lockfile integrity of ${name}@${version}`);
        }
        renameSync(partial, path);
        fetched.push(`${name}@${version}`);
    }
    // The Node.js archive release/node-runtime.json pins for the tree's platform, which the executable's Node.js
    // must come from.
    const recorded = JSON.parse(readFileSync(join(facts, 'facts.json'), 'utf8'));
    pinnedNodeExecutable({
        source,
        platform: recorded.platform,
        fetch(url, path) {
            mkdirSync(dirname(path), { recursive: true });
            execFileSync('curl', ['-fsSL', '--retry', '3', '-A', 'research-script/0.1', '-o', `${path}.partial`, url]);
            renameSync(`${path}.partial`, path);
            fetched.push(url);
        },
    });
    evaluate({ source, tree, facts, npm: npmTarballs({ cache, fetch }) });
    return fetched;
}

function main() {
    const { values } = parseArgs({
        options: {
            tree: { type: 'string' },
            facts: { type: 'string' },
            source: { type: 'string', default: resolve(import.meta.dirname, '..', '..') },
        },
    });
    if (values.tree === undefined || values.facts === undefined) {
        throw new Error('Usage: fetch.mjs --tree <dir> --facts <dir> [--source <repository>]');
    }
    const fetched = fetchTarballs({
        source: resolve(values.source),
        tree: resolve(values.tree),
        facts: resolve(values.facts),
    });
    process.stdout.write(
        `fetched ${fetched.length} tarball(s)${fetched.length === 0 ? '' : `: ${fetched.join(', ')}`}\n`,
    );
}

if (process.argv[1] !== undefined && resolve(process.argv[1]) === resolve(import.meta.filename)) {
    main();
}
