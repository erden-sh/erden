import { chmodSync, readdirSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';

import { afterEach, describe, expect, it } from 'vitest';

import { ERROR_RECOVERY_CATALOG, type CheckProjectReport, type CliErrorDocument } from '@erden/contracts';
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
import { CLI_EXIT, runCli, type CliRuntime } from '../src/index.js';
import { cliVersion } from '../src/installation.js';
import { causesBelow, checkReportFailureCodes, writeCliFailure } from '../src/recovery.js';

const roots: string[] = [];

afterEach(() => {
    for (const root of roots.splice(0)) {
        cleanupTestTempRoot(root);
    }
});

interface Captured {
    readonly runtime: CliRuntime;
    readonly stdout: string[];
    readonly stderr: string[];
}

function capture(cwd: string): Captured {
    const stdout: string[] = [];
    const stderr: string[] = [];
    return {
        stdout,
        stderr,
        runtime: {
            cwd: () => cwd,
            stdout: { write: (text) => void stdout.push(text) },
            stderr: { write: (text) => void stderr.push(text) },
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
        },
    };
}

/** A project whose manifest has the fields given, written as the CLI writes a manifest (two-space JSON, mode 0644). */
async function project(extra: Readonly<Record<string, unknown>>): Promise<string> {
    const parent = makeTestTempRoot('erden-cli-recovery-');
    roots.push(parent);
    expect(await runCli(['init', 'project'], capture(parent).runtime)).toBe(CLI_EXIT.success);
    const target = join(parent, 'project');
    const manifestPath = join(target, 'erden.config.json');
    const manifest = JSON.parse(readFileSync(manifestPath, 'utf8')) as Record<string, unknown>;
    writeFileSync(manifestPath, `${JSON.stringify({ ...manifest, ...extra }, null, 2)}\n`, { mode: 0o644 });
    return target;
}

async function run(cwd: string, ...arguments_: string[]): Promise<Captured & { readonly exit: number }> {
    const captured = capture(cwd);
    return { ...captured, exit: await runCli(arguments_, captured.runtime) };
}

function errorDocument(captured: Captured): CliErrorDocument {
    expect(captured.stderr).toHaveLength(1);
    const line = captured.stderr[0] as string;
    expect(line.endsWith('\n')).toBe(true);
    expect(line.trimEnd()).not.toContain('\n');
    return JSON.parse(line) as CliErrorDocument;
}

describe('a manifest field this release does not know', () => {
    it.each([
        ['install', ['install', '--offline'], 'Erden install failed [INSTALL_PROJECT_MANIFEST_UNAVAILABLE]: '],
        ['pack', ['pack', '0.0.1'], 'Erden pack failed [PACK_PROJECT_MANIFEST_UNAVAILABLE]: '],
        ['check', ['check', '--offline'], 'Erden check could not complete [manifest/CHECK_MANIFEST_INVALID]: '],
        ['path', ['path', '@example/other'], 'Erden path failed [PROJECT_PATH_MANIFEST_UNAVAILABLE]: '],
    ] as const)('is named by erden %s, with the cause, the fix and the advisory page', async (_, arguments_, first) => {
        const result = await run(await project({ futureField: { rules: {} } }), ...arguments_);
        expect(result.exit).toBe(CLI_EXIT.operational);
        expect(result.stdout).toEqual([]);
        const text = result.stderr.join('');
        expect(text.startsWith(first)).toBe(true);
        // The exact text released CLIs print, so one advisory covers every release.
        expect(text).toMatch(
            /\n- erden\.config\.json:\d+:\d+ \[unknown-field\] Unknown manifest field "futureField"\n/u,
        );
        expect(text).toContain(
            '\n[unknown-field]\nCause: The manifest has a field this Erden release does not define: a misspelled field, or a field that a newer Erden release added.\nFix:\n',
        );
        expect(text).toContain('\n     $ curl -fsSL https://erden.sh/install | sh\n');
        expect(text).toContain('\nDocs: https://erden.sh/docs/errors/unknown-field\n');
        expect(text.trimEnd().split('\n').at(-1)).toMatch(/^Docs: https:\/\/erden\.sh\/docs\/errors\/[a-z-]+$/u);
    });

    it.each([
        ['install', ['install', '--offline', '--json'], 'INSTALL_PROJECT_MANIFEST_UNAVAILABLE'],
        ['pack', ['pack', '0.0.1', '--json'], 'PACK_PROJECT_MANIFEST_UNAVAILABLE'],
        ['check', ['check', '--offline', '--json'], 'CHECK_MANIFEST_INVALID'],
    ] as const)(
        'is one erden.error/v1 line on standard error for erden %s --json',
        async (command, arguments_, code) => {
            const result = await run(await project({ futureField: ['https://example.test/other'] }), ...arguments_);
            expect(result.exit).toBe(CLI_EXIT.operational);
            expect(result.stdout).toEqual([]);
            const document = errorDocument(result);
            expect(document).toMatchObject({
                schema: 'erden.error/v1',
                command,
                code,
                exitCode: 3,
                cliVersion: cliVersion(),
                diagnostics: [
                    {
                        code: 'unknown-field',
                        message: 'Unknown manifest field "futureField"',
                        file: 'erden.config.json',
                    },
                ],
                recovery: { code, docs: `https://erden.sh/docs/errors/${code.toLowerCase().replaceAll('_', '-')}` },
            });
            expect(document.diagnostics[0]?.line).toBeGreaterThan(1);
            expect(document.related?.[0]).toMatchObject({
                code: 'unknown-field',
                docs: 'https://erden.sh/docs/errors/unknown-field',
            });
            expect(
                document.related?.[0]?.fix.some((step) => step.command === 'curl -fsSL https://erden.sh/install | sh'),
            ).toBe(true);
            expect(document.recovery.fix.length).toBeGreaterThan(0);
            expect(document.stage).toBe(command === 'check' ? 'manifest' : undefined);
        },
    );
});

describe('a manifest that needs a newer CLI', () => {
    it('says which release, which release this is, and how to upgrade', async () => {
        const directory = await project({ requires: { cli: '99.0.0' }, futureField: {} });
        const text = (await run(directory, 'check', '--offline')).stderr.join('');
        expect(text).toContain(
            `[cli-too-old] This manifest needs Erden CLI 99.0.0 or newer; this is Erden CLI ${cliVersion()}. It uses a field this release does not know: "futureField"\n`,
        );
        expect(text).toContain(`\nNeeds: Erden CLI 99.0.0 or newer (this is ${cliVersion()})\n`);
        expect(text).toContain('\n     $ curl -fsSL https://erden.sh/install | sh\n');
        expect(text).not.toContain('[unknown-field]');

        const install = await run(directory, 'install', '--offline', '--json');
        expect(install.exit).toBe(CLI_EXIT.operational);
        const document = errorDocument(install);
        expect(document.code).toBe('INSTALL_PROJECT_MANIFEST_UNAVAILABLE');
        expect(document.recovery).toMatchObject({ minimumCliVersion: '99.0.0', cliVersion: cliVersion() });
        expect(document.related?.[0]).toMatchObject({
            code: 'cli-too-old',
            minimumCliVersion: '99.0.0',
            cliVersion: cliVersion(),
            upgrade: {
                posix: 'curl -fsSL https://erden.sh/install | sh',
                windows: 'irm https://erden.sh/install.ps1 | iex',
            },
        });
    });

    it('reads a manifest that requires this release or an older one', async () => {
        const result = await run(await project({ requires: { cli: cliVersion() } }), 'install', '--offline', '--json');
        expect(result.stderr).toEqual([]);
        expect(result.exit).toBe(CLI_EXIT.success);
    });
});

describe('the error below the one a command reports', () => {
    it.skipIf(process.platform === 'win32')('names a manifest with the wrong file mode', async () => {
        const directory = await project({});
        chmodSync(join(directory, 'erden.config.json'), 0o600);
        const result = await run(directory, 'install', '--offline');
        expect(result.exit).toBe(CLI_EXIT.operational);
        const text = result.stderr.join('');
        expect(text.startsWith('Erden install failed [INSTALL_PROJECT_MANIFEST_UNAVAILABLE]: ')).toBe(true);
        expect(text).toMatch(/\nCaused by: \[PROJECT_DEPENDENCY_STATE_MANIFEST_UNAVAILABLE\] [^\n]*0644[^\n]*\n/u);

        const json = errorDocument(await run(directory, 'install', '--offline', '--json'));
        expect(json.causes?.[0]?.code).toBe('PROJECT_DEPENDENCY_STATE_MANIFEST_UNAVAILABLE');
        expect(json.causes?.[0]?.message).toContain('0644');
    });

    it('lists only errors that carry a code, outermost first, and stops at a cycle', () => {
        const inner = Object.assign(new Error('the file is missing'), { code: 'ENOENT' });
        const middle = Object.assign(new Error('not listed'), { cause: inner });
        const outer = Object.assign(new Error('the lock is invalid'), { code: 'PROJECT_LOCK_INVALID', cause: middle });
        const top = Object.assign(new Error('top'), { code: 'TOP', cause: outer });
        expect(causesBelow(top)).toEqual([
            { code: 'PROJECT_LOCK_INVALID', message: 'the lock is invalid' },
            { code: 'ENOENT', message: 'the file is missing' },
        ]);
        const located = Object.assign(new Error('No manifest in /project/sub or any parent'), {
            code: 'MANIFEST_NOT_FOUND',
        });
        expect(causesBelow({ cause: located })).toEqual([{ code: 'MANIFEST_NOT_FOUND', message: '' }]);
        expect(
            causesBelow({ cause: Object.assign(new Error('open C:\\Users\\x\\a failed'), { code: 'EIO' }) }),
        ).toEqual([{ code: 'EIO', message: '' }]);
        const cyclic: { code: string; message: string; cause?: unknown } = { code: 'LOOP', message: 'loop' };
        cyclic.cause = cyclic;
        expect(causesBelow(cyclic)).toEqual([]);
        expect(causesBelow(undefined)).toEqual([]);
        expect(causesBelow('text')).toEqual([]);
    });
});

describe('usage errors and failed results', () => {
    it('keeps the usage text and adds the advisory page', async () => {
        const directory = await project({});
        const text = (await run(directory, 'check', '--bogus')).stderr.join('');
        expect(text.startsWith('Erden usage error: unknown check flag: --bogus\n\n')).toBe(true);
        expect(text).toContain('\nUsage:\n');
        expect(text.endsWith('Docs: https://erden.sh/docs/errors/cli-usage\n')).toBe(true);

        const result = await run(directory, 'check', '--bogus', '--json');
        expect(result.exit).toBe(CLI_EXIT.usage);
        expect(errorDocument(result)).toMatchObject({
            command: 'check',
            code: 'CLI_USAGE',
            message: 'unknown check flag: --bogus',
            exitCode: 2,
            recovery: { fix: [{ command: 'erden help' }] },
        });
    });

    it('lists each failure code of a result that did not pass, with its own recovery', () => {
        const report = {
            reasoning: { diagnostics: [{ code: 'wall-time-budget', severity: 'error' }] },
            stages: {
                reasoning: { failureCodes: ['budget-exhausted'] },
                shacl: { failureCodes: [] },
                core: { failureCodes: ['borrowed-terms', 'budget-exhausted'] },
            },
        } as unknown as CheckProjectReport;
        expect(checkReportFailureCodes(report)).toEqual(['wall-time-budget', 'budget-exhausted', 'borrowed-terms']);

        const text: string[] = [];
        writeCliFailure(
            { write: (value) => void text.push(value) },
            {
                command: 'check',
                json: false,
                code: 'CHECK_FAILED',
                message: 'The check ran and the project did not pass it',
                exitCode: 1,
                rendered: '',
                relatedCodes: checkReportFailureCodes(report),
            },
        );
        expect(text.join('')).toContain('\n[wall-time-budget]\nCause: ');
        expect(text.join('')).toContain('\n[budget-exhausted]\nCause: ');
        expect(text.join('')).toContain('\n[CHECK_FAILED]\nDocs: https://erden.sh/docs/errors/check-failed\n');

        const json: string[] = [];
        writeCliFailure(
            { write: (value) => void json.push(value) },
            {
                command: 'publish',
                json: true,
                code: 'PUBLICATION_CANDIDATE_VALIDATION_FAILED',
                message: 'Publication attempt-1 failed',
                exitCode: 1,
                rendered: '',
                relatedCodes: ['manifest-invalid', 'not-a-code-in-the-catalog'],
            },
        );
        const document = JSON.parse(json.join('')) as CliErrorDocument;
        expect(document.recovery.docs).toBe('https://erden.sh/docs/errors/publication-candidate-validation-failed');
        expect(document.recovery.fix[0]?.command).toBe('erden check');
        expect(document.related?.map((item) => item.code)).toEqual(['manifest-invalid']);
    });
});

describe('every code the CLI can print has recovery details', () => {
    const repository = new URL('../../../', import.meta.url);

    function source(path: string): string {
        return readFileSync(new URL(path, repository), 'utf8');
    }

    function unionCodes(text: string, name: string): string[] {
        const body = new RegExp(`export type ${name} =([^;]+);`, 'u').exec(text)?.[1];
        expect(body, name).toBeDefined();
        return [...(body ?? '').matchAll(/'([A-Za-z][A-Za-z0-9_-]+)'/gu)].map((match) => match[1] as string);
    }

    it('covers the code unions of every command and of the manifest diagnostics', () => {
        const unions: ReadonlyArray<readonly [string, string]> = [
            ['packages/project/src/init/errors.ts', 'InitProjectErrorCode'],
            ['packages/project/src/install/errors.ts', 'InstallProjectErrorCode'],
            ['packages/project/src/pack/errors.ts', 'PackProjectErrorCode'],
            ['packages/project/src/project-dependencies/errors.ts', 'ProjectDependenciesErrorCode'],
            ['packages/project/src/project-path/errors.ts', 'ProjectPathErrorCode'],
            ['packages/project/src/store-maintenance/errors.ts', 'StoreMaintenanceErrorCode'],
            ['packages/project/src/store-path/errors.ts', 'StorePathErrorCode'],
            ['packages/contracts/src/manifest/diagnostics.ts', 'ManifestDiagnosticCode'],
            ['apps/cli/src/registry.ts', 'CliRegistryStopCode'],
        ];
        for (const [path, name] of unions) {
            const codes = unionCodes(source(path), name);
            expect(codes.length, name).toBeGreaterThan(0);
            for (const code of codes) {
                expect(Object.hasOwn(ERROR_RECOVERY_CATALOG, code), `${name}: ${code}`).toBe(true);
            }
        }
    });

    it('covers every bracketed code in the CLI source and every operational check code', () => {
        const codes = new Set<string>();
        // A printed code is a bracketed code at the end of a line or before a colon or a quote; `${COMP_WORDS[COMP_CWORD]}` in
        // a completion script and a bracketed array of constants are not.
        for (const name of readdirSync(new URL('apps/cli/src/', repository))) {
            for (const match of source(`apps/cli/src/${name}`).matchAll(
                /\[([A-Z][A-Z0-9]*(?:_[A-Z0-9]+)+)\](?=\\n|: |[`'])/gu,
            )) {
                codes.add(match[1] as string);
            }
            for (const match of source(`apps/cli/src/${name}`).matchAll(/'(CLI_[A-Z0-9_]+)'/gu)) {
                codes.add(match[1] as string);
            }
        }
        for (const match of source('packages/project/src/check/operation.ts').matchAll(/'(CHECK_[A-Z0-9_]+)'/gu)) {
            codes.add(match[1] as string);
        }
        expect(codes.size).toBeGreaterThan(25);
        const missing = [...codes].filter((code) => !Object.hasOwn(ERROR_RECOVERY_CATALOG, code)).sort();
        expect(missing).toEqual([]);
    });
});
