// Whether a pull request push needs an engine mint (the engine-mint workflow's gate):
//
//   node scripts/engine-mint-status.mjs [--before <old head sha> --head <new head sha>]
//
// Prints `needed=true` or `needed=false` and why, and writes `needed` to $GITHUB_OUTPUT. A mint is needed unless both
// engines' committed pins are this checkout's build (finalize-artifacts.mjs --matches-source) and the push changed
// nothing but pins (the pin commit that `pnpm engine:apply-mint` makes), so that commit does not mint again.
import { execFileSync, spawnSync } from 'node:child_process';
import { appendFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { parseArgs } from 'node:util';

import { isEngineInput } from './lib/engine-pins.mjs';

const root = resolve(import.meta.dirname, '..');

/** The decision, from whether the pins match the source and the paths this push changed (undefined when unknown). */
export function decide({ pinsMatch, changedPaths }) {
    if (!pinsMatch) {
        return { needed: true, reason: "the committed engine pins are not this checkout's build" };
    }
    if (changedPaths === undefined) {
        return { needed: true, reason: 'the paths this push changed are unknown (first push, or history rewritten)' };
    }
    const inputs = changedPaths.filter(isEngineInput);
    if (inputs.length > 0) {
        return {
            needed: true,
            reason: `engine inputs changed: ${inputs.slice(0, 5).join(', ')}${inputs.length > 5 ? ', ...' : ''}`,
        };
    }
    return { needed: false, reason: 'the pins match the source and this push changed only pin files' };
}

function matchesSource(script) {
    return (
        spawnSync(process.execPath, [resolve(root, script), '--matches-source'], { cwd: root, encoding: 'utf8' })
            .status === 0
    );
}

function changedBetween(before, head) {
    function git(...args) {
        return execFileSync('git', args, { cwd: root, encoding: 'utf8', stdio: ['ignore', 'pipe', 'ignore'] });
    }
    try {
        git('cat-file', '-e', `${before}^{commit}`);
        git('cat-file', '-e', `${head}^{commit}`);
        return git('diff', '--name-only', before, head).split('\n').filter(Boolean);
    } catch {
        return undefined;
    }
}

if (import.meta.main) {
    const { values } = parseArgs({ options: { before: { type: 'string' }, head: { type: 'string' } } });
    const usable = values.before && !/^0+$/u.test(values.before) && values.head;
    const decision = decide({
        pinsMatch:
            matchesSource('reasoner/qualification/finalize-artifacts.mjs') &&
            matchesSource('shacl/qualification/finalize-artifacts.mjs'),
        changedPaths: usable ? changedBetween(values.before, values.head) : undefined,
    });
    console.log(`needed=${String(decision.needed)}: ${decision.reason}`);
    if (process.env.GITHUB_OUTPUT) {
        appendFileSync(process.env.GITHUB_OUTPUT, `needed=${String(decision.needed)}\n`);
    }
}
