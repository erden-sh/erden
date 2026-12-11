import { mkdirSync, writeFileSync } from 'node:fs';
import { join, resolve } from 'node:path';

import { Effect } from 'effect';
import { afterEach, describe, expect, it } from 'vitest';

import { LintProjectError, nodeLintProjectService } from '@erden/project';

import { cleanupTestTempRoot, makeTestTempRoot } from '../../../scripts/lib/test-temp-root.mjs';
import { CLI_EXIT, CLI_HELP, nodeCliRuntime, runCli, type CliRuntime } from '../src/index.js';

const IRI = 'https://example.test/cli-lint';
const roots: string[] = [];

afterEach(() => {
    for (const root of roots.splice(0)) {
        cleanupTestTempRoot(root);
    }
});

function project(ontology: string, lint?: Readonly<Record<string, string>>): string {
    const root = makeTestTempRoot('erden-cli-lint-');
    roots.push(root);
    mkdirSync(root, { recursive: true });
    writeFileSync(
        join(root, 'erden.config.json'),
        `${JSON.stringify(
            {
                schemaVersion: 1,
                canonicalIri: IRI,
                alias: '@example/cli-lint',
                ownedIriPrefixes: [`${IRI}#`],
                sources: { ontology: ['ontology.ttl'] },
                ...(lint === undefined ? {} : { lint: { rules: lint } }),
            },
            null,
            2,
        )}\n`,
    );
    writeFileSync(join(root, 'ontology.ttl'), ontology);
    writeFileSync(join(root, 'LICENSE'), 'license\n');
    writeFileSync(join(root, 'NOTICE'), 'notice\n');
    return root;
}

function runtime(cwd: string, services: Partial<CliRuntime['services']> = {}) {
    const stdout: string[] = [];
    const stderr: string[] = [];
    const value: CliRuntime = {
        ...nodeCliRuntime,
        cwd: () => cwd,
        stdout: { write: (text) => stdout.push(text) },
        stderr: { write: (text) => stderr.push(text) },
        services: { ...nodeCliRuntime.services, ...services },
    };
    return { value, stdout, stderr };
}

const CLEAN = `@prefix owl: <http://www.w3.org/2002/07/owl#> .\n@prefix ex: <${IRI}#> .\n<${IRI}> a owl:Ontology .\nex:A a owl:Class .\n`;
const IMPORTING = `@prefix owl: <http://www.w3.org/2002/07/owl#> .\n<${IRI}> a owl:Ontology ;\n    owl:imports <https://example.test/elsewhere> .\n`;

describe('erden lint', () => {
    it('is in the help, with its flags', () => {
        expect(CLI_HELP).toContain(
            '  erden lint [project-dir] [--config <file>] [--release-version <version>] [--json]\n',
        );
        expect(CLI_HELP).toContain('Packaging lint (lint):');
    });

    it('prints a passing human report and exits 0', async () => {
        const run = runtime(project(CLEAN));
        expect(await runCli(['lint'], run.value)).toBe(CLI_EXIT.success);
        expect(run.stdout).toEqual(['Erden lint: PASSED (0 errors, 0 warnings)\n']);
        expect(run.stderr).toEqual([]);
    });

    it('exits 1 on an error and names the rule, the place and the fix', async () => {
        const root = project(IMPORTING);
        const run = runtime(join(root, '..'));
        expect(await runCli(['lint', root], run.value)).toBe(CLI_EXIT.semanticFailure);
        expect(run.stdout.join('')).toContain(
            'Erden lint: FAILED (1 error, 0 warnings)\n\nerror[erden/import-without-dependency] ontology.ttl:3:5\n  owl:imports <https://example.test/elsewhere> does not resolve to this project or to any declared dependency\n  fix: ',
        );
        expect(run.stdout.join('')).not.toContain(root);
    });

    it('emits one canonical JSON document with --json, and the same exit code', async () => {
        const root = project(IMPORTING);
        const run = runtime(root);
        expect(await runCli(['lint', '--json', '--release-version', '1.2.3'], run.value)).toBe(
            CLI_EXIT.semanticFailure,
        );
        expect(run.stdout).toHaveLength(1);
        const report = JSON.parse(run.stdout[0] as string) as {
            schema: string;
            outcome: string;
            project: { releaseVersion: string };
            findings: Array<{ rule: string; severity: string; file: string; line: number; column: number }>;
            summary: unknown;
        };
        expect(report.schema).toBe('erden.lint-report/v1');
        expect(report.outcome).toBe('failed');
        expect(report.project.releaseVersion).toBe('1.2.3');
        expect(report.summary).toEqual({ errors: 1, warnings: 0 });
        expect(report.findings).toMatchObject([
            { rule: 'erden/import-without-dependency', severity: 'error', file: 'ontology.ttl', line: 3, column: 5 },
        ]);
        expect(run.stdout[0]).not.toContain(root);
    });

    it('honors a severity override in the manifest and --config', async () => {
        const root = project(IMPORTING, { 'erden/import-without-dependency': 'warn' });
        const run = runtime(join(root, '..'));
        expect(await runCli(['lint', '--config', join(root, 'erden.config.json')], run.value)).toBe(CLI_EXIT.success);
        expect(run.stdout.join('')).toContain(
            'Erden lint: PASSED (0 errors, 1 warning)\n\nwarning[erden/import-without-dependency] ontology.ttl:3:5\n',
        );
    });

    it('refuses unknown flags, extra directories and a release version that is not exact', async () => {
        for (const [arguments_, message] of [
            [['lint', '--fix'], 'unknown lint flag: --fix'],
            [['lint', 'a', 'b'], 'lint accepts at most one project directory'],
            [['lint', 'a', '--config', 'b'], 'lint cannot combine a project directory with --config'],
            [['lint', '--release-version', '^1.0.0'], '--release-version requires an exact version such as 1.2.3'],
            [['lint', '--json', '--json'], '--json may be specified only once'],
        ] as const) {
            const run = runtime(project(CLEAN));
            expect(await runCli(arguments_, run.value), message).toBe(CLI_EXIT.usage);
            expect(run.stderr.join('')).toContain(message);
            expect(run.stdout).toEqual([]);
        }
    });

    it('exits 3 with the manifest diagnostics when the lint cannot run', async () => {
        const root = makeTestTempRoot('erden-cli-lint-');
        roots.push(root);
        const run = runtime(root);
        expect(await runCli(['lint'], run.value)).toBe(CLI_EXIT.operational);
        expect(run.stderr.join('')).toContain('Erden lint could not complete [LINT_MANIFEST_INVALID]');
        expect(run.stdout).toEqual([]);
    });

    it('delegates to the lint service and maps an unexpected failure to an operational exit', async () => {
        const seen: unknown[] = [];
        const run = runtime('/work', {
            lint: {
                lint: (options) => {
                    seen.push(options);
                    return Effect.fail(new LintProjectError('LINT_OPERATION_FAILED', 'boom'));
                },
            },
        });
        expect(await runCli(['lint', 'project', '--release-version', '2.0.0'], run.value)).toBe(CLI_EXIT.operational);
        expect(seen).toEqual([{ from: resolve('/work', 'project'), releaseVersion: '2.0.0' }]);
        expect(run.stderr).toEqual(['Erden lint could not complete [LINT_OPERATION_FAILED]: boom\n']);
        expect(nodeCliRuntime.services.lint).toBe(nodeLintProjectService);
    });
});
