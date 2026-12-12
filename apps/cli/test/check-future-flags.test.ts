import { chmodSync, cpSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

import { afterEach, describe, expect, it, vi } from 'vitest';

import {
    makeNodeInstallProjectService,
    nodeCheckProjectService,
    nodeDoctorService,
    nodeInitProjectService,
    nodePackProjectService,
    nodeProjectDependenciesService,
    nodeProjectPathService,
    nodeStoreMaintenanceService,
    nodeStorePathService,
    unavailableDependencyRegistry,
} from '@erden/project';

import { cleanupTestTempRoot, makeTestTempRoot } from '../../../scripts/lib/test-temp-root.mjs';
import { CLI_EXIT, runCli, type CliNativeGateRuntime, type CliRuntime } from '../src/index.js';

import { errorDocument } from './own-lines.js';

// A manifest that sets futureFlags must require CLI 0.4.0, the release that reads the field. These tests run the CLI
// as that release; one runs it as an older one.
const release = vi.hoisted(() => ({ version: '0.4.0' }));
vi.mock(import('../src/installation.js'), async (original) => ({
    ...(await original()),
    cliVersion: () => release.version,
}));

const FIXTURES = fileURLToPath(new URL('../../../bench/latency/fixtures/', import.meta.url));
const NOTE = /^erden: .+; running the full check\n$/u;

const roots: string[] = [];
afterEach(() => {
    release.version = '0.4.0';
    for (const root of roots.splice(0)) {
        cleanupTestTempRoot(root);
    }
});

function scratch(): string {
    const root = makeTestTempRoot('erden-cli-future-flags-');
    roots.push(root);
    return root;
}

/** A copy of the passing latency fixture as `<root>/project`, its manifest extended with `extra`. */
function project(extra: Readonly<Record<string, unknown>>): string {
    const root = scratch();
    const directory = join(root, 'project');
    cpSync(join(FIXTURES, 'pass'), directory, { recursive: true });
    const manifestPath = join(directory, 'erden.config.json');
    const manifest = JSON.parse(readFileSync(manifestPath, 'utf8')) as Record<string, unknown>;
    writeFileSync(manifestPath, `${JSON.stringify({ ...manifest, ...extra }, null, 4)}\n`);
    // The check accepts only canonical 0644 manifest and lock modes; a checkout's umask may differ.
    for (const file of ['erden.config.json', 'erden.lock']) {
        chmodSync(join(directory, file), 0o644);
    }
    return root;
}

function flagged(nativeGate: boolean): string {
    return project({ requires: { cli: '0.4.0' }, futureFlags: { nativeGate } });
}

interface Captured {
    readonly runtime: CliRuntime;
    readonly stdout: string[];
    readonly stderr: string[];
    readonly located: number[];
}

/** A runtime whose native gate is never available, so a check that wants it writes one note and runs the full check. */
function capture(cwd: string, environment: Readonly<Record<string, string>>): Captured {
    const stdout: string[] = [];
    const stderr: string[] = [];
    const located: number[] = [];
    const cache = join(scratch(), 'cache');
    mkdirSync(cache, { recursive: true });
    const env: Record<string, string | undefined> = {
        PATH: process.env.PATH,
        HOME: process.env.HOME,
        XDG_CACHE_HOME: cache,
        ...environment,
    };
    const gate: CliNativeGateRuntime = {
        locate: () => {
            located.push(located.length);
            return { kind: 'absent', reason: 'none in this test' };
        },
        run: () => Promise.reject(new Error('the gate is absent in this test')),
    };
    const runtime: CliRuntime = {
        cwd: () => cwd,
        stdout: { write: (text) => void stdout.push(text) },
        stderr: { write: (text) => void stderr.push(text) },
        environment: () => env,
        nativeGate: gate,
        services: {
            check: nodeCheckProjectService,
            init: nodeInitProjectService,
            doctor: nodeDoctorService,
            install: makeNodeInstallProjectService(unavailableDependencyRegistry),
            dependencies: nodeProjectDependenciesService,
            path: nodeProjectPathService,
            pack: nodePackProjectService,
            storePath: nodeStorePathService,
            storeMaintenance: nodeStoreMaintenanceService,
        },
    };
    return { runtime, stdout, stderr, located };
}

const ARGV = ['check', 'project', '--offline', '--json'];

describe('erden check and futureFlags.nativeGate in the manifest', () => {
    it('turns the native gate on from the manifest', async () => {
        const captured = capture(flagged(true), {});
        expect(await runCli(ARGV, captured.runtime)).toBe(CLI_EXIT.success);
        expect(captured.located).toHaveLength(1);
        expect(captured.stderr).toHaveLength(1);
        expect(captured.stderr[0]).toMatch(NOTE);
        expect(captured.stderr[0]).toContain('not available');
        expect(captured.stdout).toHaveLength(1);
        expect(JSON.parse(captured.stdout[0] as string)).toMatchObject({ outcome: 'passed' });
    });

    it('reads the manifest named by --config', async () => {
        const root = flagged(true);
        const captured = capture(root, {});
        expect(
            await runCli(
                ['check', '--config', join('project', 'erden.config.json'), '--offline', '--json'],
                captured.runtime,
            ),
        ).toBe(CLI_EXIT.success);
        expect(captured.located).toHaveLength(1);
        expect(captured.stderr[0]).toMatch(NOTE);
    });

    it('leaves it off when the manifest sets it false or names only other flags', async () => {
        for (const root of [
            flagged(false),
            project({ requires: { cli: '0.4.0' }, futureFlags: { laterFlag: true } }),
        ]) {
            const captured = capture(root, {});
            expect(await runCli(ARGV, captured.runtime)).toBe(CLI_EXIT.success);
            expect(captured.located).toEqual([]);
            expect(captured.stderr).toEqual([]);
        }
    });

    it('lets ERDEN_FUTURE_FLAGS override the manifest either way', async () => {
        const forcedOff = capture(flagged(true), { ERDEN_FUTURE_FLAGS: 'nativeGate=false' });
        expect(await runCli(ARGV, forcedOff.runtime)).toBe(CLI_EXIT.success);
        expect(forcedOff.located).toEqual([]);
        expect(forcedOff.stderr).toEqual([]);

        const forcedOn = capture(flagged(false), { ERDEN_FUTURE_FLAGS: 'nativeGate' });
        expect(await runCli(ARGV, forcedOn.runtime)).toBe(CLI_EXIT.success);
        expect(forcedOn.located).toHaveLength(1);
        expect(forcedOn.stderr[0]).toMatch(NOTE);

        const unrelated = capture(flagged(true), { ERDEN_FUTURE_FLAGS: 'laterFlag' });
        expect(await runCli(ARGV, unrelated.runtime)).toBe(CLI_EXIT.success);
        expect(unrelated.located).toHaveLength(1);
    });

    it('still refuses an ERDEN_FUTURE_FLAGS value that is not a boolean', async () => {
        const captured = capture(flagged(true), { ERDEN_FUTURE_FLAGS: 'nativeGate=yes' });
        expect(await runCli(ARGV, captured.runtime)).toBe(CLI_EXIT.usage);
        expect(captured.stdout).toEqual([]);
        expect(errorDocument(captured.stderr)).toMatchObject({ code: 'CLI_USAGE' });
    });

    it('leaves an invalid manifest to the check, which reports it as before', async () => {
        const captured = capture(project({ requires: { cli: '0.4.0' }, futureFlags: { nativeGate: 'yes' } }), {});
        expect(await runCli(ARGV, captured.runtime)).toBe(CLI_EXIT.operational);
        expect(captured.located).toEqual([]);
        expect(captured.stdout).toEqual([]);
        expect(errorDocument(captured.stderr)).toMatchObject({ code: 'CHECK_MANIFEST_INVALID' });
    });

    it('is refused as cli-too-old by a CLI older than 0.4.0, without trying the gate', async () => {
        release.version = '0.3.0';
        const captured = capture(flagged(true), {});
        expect(await runCli(ARGV, captured.runtime)).toBe(CLI_EXIT.operational);
        expect(captured.located).toEqual([]);
        expect(captured.stdout).toEqual([]);
        const document = errorDocument(captured.stderr);
        expect(document).toMatchObject({ code: 'CHECK_MANIFEST_INVALID' });
        expect(JSON.stringify(document)).toContain('cli-too-old');
    });
});
