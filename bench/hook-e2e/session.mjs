#!/usr/bin/env node
// Optional real Claude Code session. The replay harness in run.mjs is the
// number this spike records. This script is the second layer: the same scripted
// edit with and without the Erden hook, when the Claude Code CLI is installed
// and already signed in. It does not prompt for credentials.

import { spawnSync } from 'node:child_process';
import { cpSync, mkdirSync, mkdtempSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const HERE = dirname(fileURLToPath(import.meta.url));
const PASS = resolve(HERE, '../latency/fixtures/pass');

function skip(reason) {
    process.stdout.write(`skipped: ${reason}\n`);
}

function main() {
    const claude = spawnSync('claude', ['--version'], { encoding: 'utf8' });
    if (claude.error !== undefined || claude.status !== 0) {
        skip('the claude command is not installed');
        return;
    }
    const auth = spawnSync('claude', ['auth', 'status'], { encoding: 'utf8' });
    const signedOut = auth.status !== 0 || /not logged in|please run \/login/iu.test(`${auth.stdout}${auth.stderr}`);
    if (signedOut) {
        skip('claude is installed and not signed in; this environment has no Claude Code credentials');
        return;
    }
    const hook = process.argv[2];
    const artifact = process.argv[3];
    if (hook === undefined || artifact === undefined) {
        process.stderr.write('usage: node bench/hook-e2e/session.mjs <erden-hook> <artifact>\n');
        process.exitCode = 2;
        return;
    }
    const root = mkdtempSync(join(tmpdir(), 'erden-hook-session-'));
    const withHooks = join(root, 'with');
    const without = join(root, 'without');
    cpSync(PASS, withHooks, { recursive: true });
    cpSync(PASS, without, { recursive: true });
    function command(event) {
        return `${hook} --event ${event} -- ${artifact} check ${withHooks} --offline --json`;
    }
    mkdirSync(join(withHooks, '.claude'));
    writeFileSync(
        join(withHooks, '.claude/settings.json'),
        `${JSON.stringify(
            {
                hooks: {
                    PreToolUse: [
                        {
                            matcher: 'Edit|Write',
                            hooks: [{ type: 'command', command: command('PreToolUse'), timeout: 30 }],
                        },
                    ],
                    PostToolUse: [
                        {
                            matcher: 'Edit|Write',
                            hooks: [{ type: 'command', command: command('PostToolUse'), timeout: 30 }],
                        },
                    ],
                    Stop: [{ hooks: [{ type: 'command', command: command('Stop'), timeout: 30 }] }],
                },
            },
            null,
            4,
        )}\n`,
    );
    const prompt = 'In ontology.ttl, change the functionName login to logout. Do not do anything else.';
    for (const [label, cwd] of [
        ['without', without],
        ['with', withHooks],
    ]) {
        const run = spawnSync(
            'claude',
            ['-p', prompt, '--output-format', 'stream-json', '--allowedTools', 'Edit,Write'],
            {
                cwd,
                encoding: 'utf8',
            },
        );
        process.stdout.write(`# ${label} exit ${String(run.status)}\n`);
        process.stdout.write(run.stdout);
        if (run.stderr.trim() !== '') {
            process.stderr.write(run.stderr);
        }
    }
}

try {
    main();
} catch (error) {
    process.stderr.write(`${error instanceof Error ? error.message : String(error)}\n`);
    process.exit(1);
}
