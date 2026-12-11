import { describe, expect, it } from 'vitest';

import {
    encodeCliErrorDocument,
    ERDEN_UPGRADE_COMMANDS,
    ERROR_DOCS_BASE_URL,
    ERROR_RECOVERY_CATALOG,
    errorDocsSlug,
    errorDocsUrl,
    errorRecovery,
    errorRecoveryCodes,
    PUBLICATION_CANDIDATE_REASONS,
    PUBLICATION_FAILURE_RULES,
    renderErrorRecovery,
} from '../src/index.js';

// `telemetry` and `upgrade` are commands of the public CLI (erden-sh/erden). This repository's CLI does not have them, but
// their catalog entries are authoritative here and generate the advisory pages released CLIs link to.
const CLI_COMMANDS = new Set([
    'add',
    'check',
    'doctor',
    'help',
    'init',
    'install',
    'login',
    'logout',
    'pack',
    'path',
    'publication',
    'publish',
    'query',
    'remove',
    'store',
    'telemetry',
    'update',
    'upgrade',
    '--version',
]);
const FAMILIES = new Set([
    'check',
    'cli',
    'client',
    'dependencies',
    'doctor',
    'init',
    'install',
    'lock',
    'login',
    'manifest',
    'pack',
    'path',
    'publication',
    'publication-api',
    'publication-reason',
    'query',
    'reasoner',
    'registry-api',
    'resolution',
    'shacl',
    'store',
    'telemetry',
    'upgrade',
]);

describe('error recovery catalog', () => {
    it('gives every code one line of cause, at least one fix step, and a family', () => {
        expect(errorRecoveryCodes().length).toBeGreaterThan(200);
        for (const code of errorRecoveryCodes()) {
            const entry = ERROR_RECOVERY_CATALOG[code];
            expect(entry, code).toBeDefined();
            expect(code).toMatch(/^[A-Za-z][A-Za-z0-9_-]{2,127}$/u);
            expect(entry?.cause, code).toMatch(/^[^\n\r]{20,400}$/u);
            expect(FAMILIES.has(entry?.family ?? ''), `${code} family`).toBe(true);
            expect(entry?.fix.length, code).toBeGreaterThan(0);
            for (const step of entry?.fix ?? []) {
                expect(step.description, code).toMatch(/^[^\n\r]{3,400}$/u);
                expect(step.command ?? 'x', code).toMatch(/^[^\n\r]{1,300}$/u);
            }
        }
    });

    it('names only commands this CLI has', () => {
        for (const code of errorRecoveryCodes()) {
            for (const step of ERROR_RECOVERY_CATALOG[code]?.fix ?? []) {
                for (const match of (step.command ?? '').matchAll(/(?:^|[\s;&|(])erden ([a-z-]+)/gu)) {
                    expect(CLI_COMMANDS.has(match[1] as string), `${code}: ${step.command ?? ''}`).toBe(true);
                }
            }
        }
    });

    it('gives every code its own advisory page under one stable address', () => {
        const slugs = new Map<string, string>();
        for (const code of errorRecoveryCodes()) {
            const slug = errorDocsSlug(code);
            // The docs site's grammar for one path segment.
            expect(slug, code).toMatch(/^[a-z0-9](?:[a-z0-9-]{0,62}[a-z0-9])?$/u);
            expect(slug).not.toBe('index');
            expect(slugs.get(slug), `${code} shares ${slug}`).toBeUndefined();
            slugs.set(slug, code);
            expect(errorDocsUrl(code)).toBe(`${ERROR_DOCS_BASE_URL}/${slug}`);
        }
        expect(errorDocsUrl('CHECK_MANIFEST_INVALID')).toBe('https://erden.sh/docs/errors/check-manifest-invalid');
        expect(errorDocsUrl('unknown-field')).toBe('https://erden.sh/docs/errors/unknown-field');
        expect(errorDocsUrl('NOT_A_CODE_ERDEN_HAS')).toBe('https://erden.sh/docs/errors');
    });

    it('covers every publication failure code and every capture reason', () => {
        for (const code of [...Object.keys(PUBLICATION_FAILURE_RULES), ...Object.keys(PUBLICATION_CANDIDATE_REASONS)]) {
            expect(Object.hasOwn(ERROR_RECOVERY_CATALOG, code), code).toBe(true);
        }
    });

    it('covers every refusal reason and diagnostic code the reasoner refuses with', () => {
        // The reasons of the reasoner protocol, then the diagnostic codes its engine and its supervisor attach.
        for (const code of [
            'unsupported-construct',
            'named-graph',
            'unknown-reserved-term',
            'bottom-property',
            'cyclic-expression',
            'known-divergence',
            'unknown-result',
            'boundary-exhausted',
            'budget-exhausted',
            'missing-provenance',
            'incomplete-certificate',
            'bottom-data-property-known-divergence',
            'bottom-object-property-known-divergence',
            'cyclic-expression-known-divergence',
            'dataset-build',
            'horn-axiom',
            'inconsistency-unconfirmed',
            'individual-unnamed',
            'malformed-normalized-axiom',
            'max-chain-steps',
            'max-inferences',
            'max-input-axioms',
            'max-union-cases',
            'memory-budget',
            'memory-budget-setting',
            'non-regular-property-hierarchy',
            'non-simple-property-in-cardinality',
            'purrdf-boundary',
            'purrdf-budget-exhausted',
            'purrdf-classify',
            'purrdf-open',
            'purrdf-satisfiability',
            'purrdf-unknown',
            'recursive-property-chain',
            'thing-nothing-empty-domain-known-divergence',
            'uncheckable-inconsistency',
            'uncheckable-unsatisfiable-class',
            'union-case-limit',
            'union-domain-not-local',
            'unsupported-expression-context',
            'unsupported-import',
            'unsupported-opaque-axiom',
            'wall-time-budget',
            'worker-output-invalid',
            'worker-process-failed',
            'worker-stdout-limit',
        ]) {
            expect(Object.hasOwn(ERROR_RECOVERY_CATALOG, code), code).toBe(true);
        }
    });

    it('covers the errors of the on-hold changes that released CLIs will meet', () => {
        for (const code of [
            'unknown-field',
            'cli-too-old',
            'requires-too-low',
            'PUBLICATION_CANDIDATE_VALIDATION_FAILED',
            'CHECK_PACKAGING_LINT_FAILED',
            'budget-exhausted',
            'memory-budget',
            'recursive-property-chain',
            'worker-output-invalid',
            'worker-process-failed',
        ]) {
            expect(Object.hasOwn(ERROR_RECOVERY_CATALOG, code), code).toBe(true);
        }
    });
});

describe('errorRecovery', () => {
    it('carries the cause, the fix steps and the advisory page', () => {
        const recovery = errorRecovery('unknown-field');
        expect(recovery.code).toBe('unknown-field');
        expect(recovery.cause).toContain('a field that a newer Erden release added');
        expect(recovery.fix.map((step) => step.command)).toEqual([
            undefined,
            'curl -fsSL https://erden.sh/install | sh',
            'erden check',
        ]);
        expect(recovery.docs).toBe('https://erden.sh/docs/errors/unknown-field');
        expect(recovery.minimumCliVersion).toBeUndefined();
        expect(recovery.upgrade).toBeUndefined();
    });

    it('names the minimum release, this release and every upgrade command when a newer CLI is the fix', () => {
        const recovery = errorRecovery('cli-too-old', { minimumCliVersion: '0.4.0', cliVersion: '0.3.0' });
        expect(recovery.minimumCliVersion).toBe('0.4.0');
        expect(recovery.cliVersion).toBe('0.3.0');
        expect(recovery.upgrade).toEqual(ERDEN_UPGRADE_COMMANDS);
        expect(recovery.fix[0]?.command).toBe(ERDEN_UPGRADE_COMMANDS.posix);
        // The entry's own upgrade step is not repeated.
        expect(recovery.fix.filter((step) => step.command === ERDEN_UPGRADE_COMMANDS.posix)).toHaveLength(1);
    });

    it('puts the upgrade first for an entry that has no upgrade step of its own', () => {
        const recovery = errorRecovery('CHECK_LOCK_STALE', { minimumCliVersion: '0.4.0' });
        expect(recovery.fix[0]?.command).toBe(ERDEN_UPGRADE_COMMANDS.posix);
        expect(recovery.cliVersion).toBeUndefined();
    });

    it('still answers for a code this release does not know', () => {
        const recovery = errorRecovery('SOME_FUTURE_CODE');
        expect(recovery.code).toBe('SOME_FUTURE_CODE');
        expect(recovery.docs).toBe('https://erden.sh/docs/errors');
        expect(recovery.fix[0]?.command).toBe(ERDEN_UPGRADE_COMMANDS.posix);
    });

    it('renders as terminal lines with each command on its own line', () => {
        expect(renderErrorRecovery(errorRecovery('cli-too-old', { minimumCliVersion: '0.4.0', cliVersion: '0.3.0' })))
            .toBe(`Cause: The manifest declares, under requires.cli, a newer Erden CLI release than the one that is running, so this release cannot read it.
Needs: Erden CLI 0.4.0 or newer (this is 0.3.0)
Fix:
  1. Upgrade the Erden CLI to the newest release
     $ curl -fsSL https://erden.sh/install | sh
  2. Confirm the installed release is at least the one the message names
     $ erden --version
  3. If the manifest belongs to a dependency and you cannot upgrade, depend on an older release of it
     $ erden add <identifier>@<older-range>
Docs: https://erden.sh/docs/errors/cli-too-old
`);
    });

    it('encodes the error document as one line of JSON', () => {
        const encoded = encodeCliErrorDocument({
            schema: 'erden.error/v1',
            command: 'install',
            code: 'INSTALL_PROJECT_MANIFEST_UNAVAILABLE',
            message: 'The project manifest could not be located, decoded, or authenticated',
            exitCode: 3,
            diagnostics: [],
            recovery: errorRecovery('INSTALL_PROJECT_MANIFEST_UNAVAILABLE'),
        });
        expect(encoded.endsWith('\n')).toBe(true);
        expect(encoded.trimEnd()).not.toContain('\n');
        const decoded = JSON.parse(encoded) as { recovery: { docs: string; fix: unknown[] } };
        expect(decoded.recovery.docs).toBe('https://erden.sh/docs/errors/install-project-manifest-unavailable');
        expect(decoded.recovery.fix.length).toBeGreaterThan(0);
    });
});
