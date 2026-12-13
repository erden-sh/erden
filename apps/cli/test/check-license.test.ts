import { chmodSync, cpSync, existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

import { afterEach, describe, expect, it, vi } from 'vitest';

import {
    locateNativeGate,
    makeNodeInstallProjectService,
    NATIVE_GATE_RUNTIME,
    nativeGateRuntimeKey,
    nodeCheckProjectService,
    nodeDoctorService,
    nodeInitProjectService,
    nodePackProjectService,
    nodeProjectDependenciesService,
    nodeProjectPathService,
    nodeStoreMaintenanceService,
    nodeStorePathService,
    runNativeGate,
    unavailableDependencyRegistry,
} from '@erden/project';

import { cleanupTestTempRoot, makeTestTempRoot } from '../../../scripts/lib/test-temp-root.mjs';
import { CLI_EXIT, runCli, type CliRuntime } from '../src/index.js';

import { errorDocument, ownLines } from './own-lines.js';

// A manifest that sets license must require CLI 0.4.0, the release that reads the field. These tests run the CLI as
// that release; one runs it as an older one.
const release = vi.hoisted(() => ({ version: '0.4.0' }));
vi.mock(import('../src/installation.js'), async (original) => ({
    ...(await original()),
    cliVersion: () => release.version,
}));

const FIXTURES = fileURLToPath(new URL('../../../bench/latency/fixtures/', import.meta.url));
const USAGE =
    'Use identifiers from https://spdx.org/licenses/, such as CC-BY-4.0, Apache-2.0 or MIT OR Apache-2.0, ' +
    'or LicenseRef-<name> for a license that is not listed there';

const roots: string[] = [];
afterEach(() => {
    release.version = '0.4.0';
    for (const root of roots.splice(0)) {
        cleanupTestTempRoot(root);
    }
});

/** A copy of the passing latency fixture as `<root>/project`, its manifest requiring 0.4.0 and setting `license`. */
function project(license: unknown): string {
    const root = makeTestTempRoot('erden-cli-license-');
    roots.push(root);
    const directory = join(root, 'project');
    cpSync(join(FIXTURES, 'pass'), directory, { recursive: true });
    const manifestPath = join(directory, 'erden.config.json');
    const manifest = JSON.parse(readFileSync(manifestPath, 'utf8')) as Record<string, unknown>;
    writeFileSync(manifestPath, `${JSON.stringify({ ...manifest, requires: { cli: '0.4.0' }, license }, null, 4)}\n`);
    // The check accepts only canonical 0644 manifest and lock modes; a checkout's umask may differ.
    for (const file of ['erden.config.json', 'erden.lock']) {
        chmodSync(join(directory, file), 0o644);
    }
    return root;
}

interface Captured {
    readonly runtime: CliRuntime;
    readonly stdout: string[];
    readonly stderr: string[];
}

/**
 * A runtime with no native gate, so `erden check` runs the legacy check; or, given `gate`, one that finds and runs that
 * gate binary as the CLI does, with the nativeGate flag forced on.
 */
function capture(cwd: string, gate?: string): Captured {
    const stdout: string[] = [];
    const stderr: string[] = [];
    const cache = join(cwd, 'cache');
    mkdirSync(cache, { recursive: true });
    const env: Record<string, string | undefined> = {
        PATH: process.env.PATH,
        HOME: cwd,
        XDG_CACHE_HOME: cache,
        ...(gate === undefined ? {} : { ERDEN_FUTURE_FLAGS: 'nativeGate', ERDEN_NATIVE_GATE: gate }),
    };
    const runtime: CliRuntime = {
        cwd: () => cwd,
        stdout: { write: (text) => void stdout.push(text) },
        stderr: { write: (text) => void stderr.push(text) },
        environment: () => env,
        nativeGate:
            gate === undefined
                ? {
                      locate: () => ({ kind: 'absent', reason: 'none in this test' }),
                      run: () => Promise.reject(new Error('the gate is absent in this test')),
                  }
                : {
                      locate: (environment) => locateNativeGate({ environment }),
                      run: async (input) => await runNativeGate(input),
                  },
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
    return { runtime, stdout, stderr };
}

describe('erden check and the manifest license', () => {
    it('accepts an SPDX license expression', async () => {
        for (const license of ['CC-BY-4.0', 'MIT OR Apache-2.0', 'Apache-2.0 WITH LLVM-exception']) {
            const captured = capture(project(license));
            expect(await runCli(['check', 'project', '--offline', '--json'], captured.runtime), license).toBe(
                CLI_EXIT.success,
            );
        }
    });

    it('reports a license that is not an SPDX expression, with the suggestion, in --json and in text', async () => {
        const root = project('mit');
        const json = capture(root);
        expect(await runCli(['check', 'project', '--offline', '--json'], json.runtime)).toBe(CLI_EXIT.operational);
        expect(json.stdout).toEqual([]);
        const document = errorDocument(json.stderr);
        expect(document).toMatchObject({ code: 'CHECK_MANIFEST_INVALID' });
        const manifestLines = readFileSync(join(root, 'project', 'erden.config.json'), 'utf8').split('\n');
        const diagnostics = document.diagnostics as ReadonlyArray<Readonly<Record<string, unknown>>>;
        expect(diagnostics).toHaveLength(1);
        expect(Object.keys(diagnostics[0] ?? {}).sort()).toEqual(['code', 'column', 'file', 'line', 'message']);
        expect(diagnostics[0]).toMatchObject({
            code: 'validation',
            file: 'erden.config.json',
            line: manifestLines.findIndex((line) => line.includes('"license": "mit"')) + 1,
            message: `"mit" is not an SPDX license expression; did you mean "MIT"? ${USAGE}`,
        });

        const text = capture(root);
        expect(await runCli(['check', 'project', '--offline'], text.runtime)).toBe(CLI_EXIT.operational);
        expect(ownLines(text.stderr).join('')).toContain(
            `"mit" is not an SPDX license expression; did you mean "MIT"? ${USAGE}`,
        );
    });

    it('is refused as cli-too-old by a CLI older than 0.4.0', async () => {
        release.version = '0.3.0';
        const captured = capture(project('MIT'));
        expect(await runCli(['check', 'project', '--offline', '--json'], captured.runtime)).toBe(CLI_EXIT.operational);
        const document = errorDocument(captured.stderr);
        expect(document).toMatchObject({ code: 'CHECK_MANIFEST_INVALID' });
        expect(JSON.stringify(document)).toContain('cli-too-old');
    });
});

const BUILT_GATE = fileURLToPath(new URL('../../../native-gate/target/release/erden-gate', import.meta.url));

/** Renumbers the n3 parser's blank-node labels (`n3-N`) in order of first appearance. */
function blankLabels(text: string): string {
    const labels = new Map<string, string>();
    return text.replace(/\bn3-\d+\b/gu, (label) => {
        const known = labels.get(label) ?? `n3-blank-${String(labels.size)}`;
        labels.set(label, known);
        return known;
    });
}

describe.skipIf(nativeGateRuntimeKey() !== NATIVE_GATE_RUNTIME || !existsSync(BUILT_GATE))(
    'a manifest with a license and the built native gate',
    () => {
        it('gets the legacy report from the gate, byte for byte', async () => {
            const root = project('MIT OR Apache-2.0');
            const legacy = capture(root);
            const native = capture(root, BUILT_GATE);
            expect(await runCli(['check', 'project', '--offline', '--json'], legacy.runtime)).toBe(CLI_EXIT.success);
            expect(await runCli(['check', 'project', '--offline', '--json'], native.runtime)).toBe(CLI_EXIT.success);
            expect(native.stderr).toEqual([]);
            expect(native.stdout).toHaveLength(1);
            // Blank-node labels are numbered per process, and both checks run in this one.
            expect(native.stdout.map(blankLabels)).toEqual(legacy.stdout.map(blankLabels));
        });
    },
);
