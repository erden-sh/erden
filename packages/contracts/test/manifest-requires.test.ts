import { afterEach, describe, expect, it } from 'vitest';

import {
    declareErdenToolsVersion,
    declaredErdenToolsVersion,
    ManifestParseError,
    manifestRequiresDiagnostics,
    MANIFEST_FIELD_SINCE,
    MANIFEST_REQUIRES_SINCE,
    minimumToolsVersionForFields,
    normalizeManifestV1,
    parseManifestText,
    serializeManifestV1,
    type ManifestDiagnostic,
} from '../src/index.js';

const BASE = {
    schemaVersion: 1,
    canonicalIri: 'https://example.test/requires',
    alias: '@example/requires',
    ownedIriPrefixes: ['https://example.test/requires#'],
    sources: { ontology: ['ontology.ttl'] },
};

function diagnosticsOf(run: () => unknown): ReadonlyArray<ManifestDiagnostic> {
    try {
        run();
    } catch (error) {
        if (error instanceof ManifestParseError) {
            return error.diagnostics;
        }
        throw error;
    }
    throw new Error('the manifest was accepted');
}

function parseJson(value: unknown): unknown {
    return parseManifestText({ filePath: '/project/erden.config.json', text: JSON.stringify(value, null, 2) });
}

afterEach(() => {
    declareErdenToolsVersion(undefined);
});

describe('manifest requires.cli', () => {
    it('is read and written in every manifest format', () => {
        const manifest = normalizeManifestV1({ ...BASE, requires: { cli: '0.3.0' } });
        expect(manifest.requires).toEqual({ cli: '0.3.0' });
        for (const [format, filename] of [
            ['json', 'erden.config.json'],
            ['yaml', 'erden.config.yaml'],
            ['toml', 'erden.config.toml'],
        ] as const) {
            const text = serializeManifestV1(manifest, format);
            expect(parseManifestText({ filePath: `/project/${filename}`, text }).manifest).toEqual(manifest);
        }
        expect(serializeManifestV1(manifest, 'yaml')).toContain('requires:\n  cli: "0.3.0"\n');
        expect(serializeManifestV1(manifest, 'toml')).toContain('\n[requires]\ncli = "0.3.0"\n');
        expect(normalizeManifestV1(BASE).requires).toBeUndefined();
    });

    it('refuses a version that is not exact and a field it does not define', () => {
        expect(diagnosticsOf(() => normalizeManifestV1({ ...BASE, requires: { cli: '>=0.3' } }))[0]).toMatchObject({
            code: 'validation',
            path: ['requires', 'cli'],
        });
        expect(
            diagnosticsOf(() => normalizeManifestV1({ ...BASE, requires: { cli: '0.3.0', node: '26' } }))[0],
        ).toMatchObject({
            code: 'unknown-field',
            path: ['requires', 'node'],
            message: 'Unknown manifest field "node"',
        });
    });

    it('names the release and the unknown fields when the manifest needs a newer CLI than this one', () => {
        declareErdenToolsVersion('0.3.0');
        expect(declaredErdenToolsVersion()).toBe('0.3.0');
        const diagnostics = diagnosticsOf(() =>
            parseJson({
                ...BASE,
                requires: { cli: '0.4.0' },
                futureField: { rules: {} },
                otherFutureField: ['https://example.test/x'],
            }),
        );
        expect(diagnostics).toHaveLength(1);
        expect(diagnostics[0]).toMatchObject({
            code: 'cli-too-old',
            minimumCliVersion: '0.4.0',
            path: ['requires', 'cli'],
            message:
                'This manifest needs Erden CLI 0.4.0 or newer; this is Erden CLI 0.3.0. It uses fields this release does not know: "futureField", "otherFutureField"',
        });
        expect(diagnostics[0]?.location.line).toBeGreaterThan(1);
    });

    it('reads a manifest whose required release this CLI is, or is newer than', () => {
        declareErdenToolsVersion('0.4.0');
        expect(normalizeManifestV1({ ...BASE, requires: { cli: '0.4.0' } }).requires?.cli).toBe('0.4.0');
        declareErdenToolsVersion('0.4.1');
        expect(normalizeManifestV1({ ...BASE, requires: { cli: '0.4.0' } }).requires?.cli).toBe('0.4.0');
    });

    it('reads a release manifest as a candidate of that release, and compares candidates with each other', () => {
        declareErdenToolsVersion('0.4.0-rc.1');
        expect(
            normalizeManifestV1({ ...BASE, requires: { cli: '0.4.0' }, license: 'CC-BY-4.0' }).requires?.cli,
        ).toBe('0.4.0');
        expect(normalizeManifestV1({ ...BASE, requires: { cli: '0.4.0-rc.1' } }).requires?.cli).toBe('0.4.0-rc.1');
        for (const [cli, minimum] of [
            ['0.4.0-rc.2', '0.4.0-rc.2'],
            ['0.4.1', '0.4.1'],
        ] as const) {
            const diagnostics = diagnosticsOf(() => parseJson({ ...BASE, requires: { cli } }));
            expect(diagnostics.map((item) => [item.code, item.minimumCliVersion])).toEqual([['cli-too-old', minimum]]);
        }
    });

    it('keeps the unknown-field text of released CLIs when no newer release is declared', () => {
        declareErdenToolsVersion('0.3.0');
        for (const manifest of [
            { ...BASE, futureField: {} },
            { ...BASE, futureField: {}, requires: { cli: '0.3.0' } },
        ]) {
            const diagnostics = diagnosticsOf(() => parseJson(manifest));
            expect(diagnostics.map((item) => [item.code, item.message])).toEqual([
                ['unknown-field', 'Unknown manifest field "futureField"'],
            ]);
        }
    });

    it('compares nothing in a process that declared no release, such as the registry', () => {
        expect(declaredErdenToolsVersion()).toBeUndefined();
        const diagnostics = diagnosticsOf(() => parseJson({ ...BASE, requires: { cli: '99.0.0' }, futureField: {} }));
        expect(diagnostics.map((item) => item.code)).toEqual(['unknown-field']);
        expect(normalizeManifestV1({ ...BASE, requires: { cli: '99.0.0' } }).requires?.cli).toBe('99.0.0');
        expect(() => {
            declareErdenToolsVersion('newest');
        }).toThrow(TypeError);
    });
});

describe('fields newer than requires must declare their release', () => {
    const since = { ...MANIFEST_FIELD_SINCE, registry: '0.5.0', title: '0.4.0' };

    it('lists futureFlags and license as the only fields newer than requires so far', () => {
        expect(MANIFEST_FIELD_SINCE).toEqual({
            futureFlags: '0.4.0',
            license: '0.4.0',
            lint: '0.3.0',
            provides: '0.3.0',
            requires: MANIFEST_REQUIRES_SINCE,
        });
        expect(minimumToolsVersionForFields(['requires', 'registry', 'title'])).toBeUndefined();
        expect(
            manifestRequiresDiagnostics({ ...BASE, registry: 'https://registry.example' }, MANIFEST_FIELD_SINCE),
        ).toEqual([]);
    });

    it('asks for the newest release among the fields in use', () => {
        expect(minimumToolsVersionForFields(['title', 'registry', 'alias'], since)).toEqual({
            version: '0.5.0',
            field: 'registry',
        });
        const diagnostics = manifestRequiresDiagnostics(
            { ...BASE, title: 'T', registry: 'https://registry.example' },
            since,
        );
        expect(diagnostics).toHaveLength(1);
        expect(diagnostics[0]).toMatchObject({
            code: 'requires-too-low',
            minimumCliVersion: '0.5.0',
            path: ['registry'],
            message:
                'Field "registry" needs Erden CLI 0.5.0 or newer, and the manifest does not say so; set "requires": { "cli": "0.5.0" } so an older CLI can name the release it needs',
        });
        expect(
            manifestRequiresDiagnostics({ ...BASE, title: 'T', requires: { cli: '0.3.0' } }, since)[0]?.message,
        ).toContain('and the manifest says 0.3.0;');
    });

    it('is satisfied by a declared release that is new enough', () => {
        expect(manifestRequiresDiagnostics({ ...BASE, title: 'T', requires: { cli: '0.4.0' } }, since)).toEqual([]);
        expect(manifestRequiresDiagnostics({ ...BASE, title: 'T', requires: { cli: '1.0.0' } }, since)).toEqual([]);
    });
});
