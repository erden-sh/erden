// Whether a change set needs every suite of .github/workflows/ci.yml, from the files it changes. A change set of
// documentation only (DOCUMENTATION below) skips the builds and the distribution suites and runs `pnpm run check:docs`,
// the cheap checks that read those files; any other file, and an empty change set, runs everything. Pushes to main
// never come here: they run everything. The factory gate (scripts/gate.mjs) applies the same rule.
//
// Usage: node scripts/ci-changes.mjs <base> <head>
// Compares <head> with its merge base with <base>, lists the changed files on stderr and prints `full=true|false` on
// stdout for $GITHUB_OUTPUT.
import { spawnSync } from 'node:child_process';
import { realpathSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

/**
 * Files nothing builds, packs or ships: the repository's own pages and docs/. Only format:check, check:boundaries and
 * the guards in scripts/test read them. Markdown elsewhere (package READMEs, the engines' reports) ships in packs or
 * is checked against the code, so it runs everything.
 */
export const DOCUMENTATION = Object.freeze([
    /^(?:CHANGELOG|CONTRIBUTING|README|SECURITY|TRADEMARKS)\.md$/u,
    /^docs\/(?:[^/]+\/)*[^/]+\.md$/u,
]);

export function isDocumentation(path) {
    return DOCUMENTATION.some((pattern) => pattern.test(path));
}

/** `full` is whether `files` need every suite: any file that is not documentation, or no file at all. */
export function classifyChanges(files) {
    return Object.freeze({ full: files.length === 0 || files.some((file) => !isDocumentation(file)) });
}

/** The files changed from the merge base of `base` and `head` to `head`. */
export function changedFiles(base, head, cwd = process.cwd()) {
    const result = spawnSync('git', ['diff', '--name-only', '--no-renames', '-z', `${base}...${head}`], {
        cwd,
        encoding: 'utf8',
        maxBuffer: 1 << 28,
    });
    if (result.status !== 0) {
        throw new Error(`git diff ${base}...${head} failed: ${(result.stderr || '').trim()}`);
    }
    return result.stdout.split('\0').filter((file) => file !== '');
}

if (process.argv[1] !== undefined && realpathSync(process.argv[1]) === fileURLToPath(import.meta.url)) {
    const [base, head] = process.argv.slice(2);
    if (base === undefined || head === undefined) {
        throw new Error('Usage: node scripts/ci-changes.mjs <base> <head>');
    }
    const files = changedFiles(base, head);
    const { full } = classifyChanges(files);
    for (const file of files) {
        process.stderr.write(`${isDocumentation(file) ? 'documentation' : 'source'}\t${file}\n`);
    }
    process.stderr.write(`${String(files.length)} changed files; every suite: ${String(full)}\n`);
    process.stdout.write(`full=${String(full)}\n`);
}
