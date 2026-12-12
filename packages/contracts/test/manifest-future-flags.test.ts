import { describe, expect, it } from 'vitest';

import {
    generateManifestJsonSchema,
    FUTURE_FLAG_DEFAULTS,
    isFutureFlagEnabled,
    isFutureFlagName,
    isKnownFutureFlag,
    KNOWN_FUTURE_FLAGS,
    ManifestParseError,
    MANIFEST_FIELD_SINCE,
    normalizeManifestV1,
    normalizePublicationManifestV1,
    parseManifestText,
    serializeManifestV1,
    unknownFutureFlags,
} from '../src/index.js';

const BASE = {
    schemaVersion: 1,
    canonicalIri: 'https://example.test/flags',
    alias: '@example/flags',
    ownedIriPrefixes: ['https://example.test/flags#'],
    sources: { ontology: ['ontology.ttl'] },
    requires: { cli: '0.4.0' },
};

function refused(extra: Readonly<Record<string, unknown>>): ReadonlyArray<readonly [string, string, string]> {
    try {
        normalizeManifestV1({ ...BASE, ...extra });
    } catch (error) {
        if (error instanceof ManifestParseError) {
            return error.diagnostics.map((item) => [item.code, item.path.join('.'), item.message] as const);
        }
        throw error;
    }
    throw new Error('expected the manifest to be refused');
}

describe('manifest futureFlags', () => {
    it('knows nativeGate, and reads names that start lowercase and continue with ASCII letters and digits', () => {
        expect(KNOWN_FUTURE_FLAGS).toEqual(['nativeGate']);
        expect(Object.isFrozen(KNOWN_FUTURE_FLAGS)).toBe(true);
        expect(isKnownFutureFlag('nativeGate')).toBe(true);
        expect(isKnownFutureFlag('nativegate')).toBe(false);
        for (const name of ['nativeGate', 'a', 'x2', 'someFlag9']) {
            expect(isFutureFlagName(name), name).toBe(true);
        }
        for (const name of ['', 'NativeGate', 'native-gate', 'native_gate', '1flag', 'native gate', 'nativeGaté']) {
            expect(isFutureFlagName(name), name).toBe(false);
        }
    });

    it('accepts boolean flags, sorted and frozen, and leaves an absent or empty map out', () => {
        const manifest = normalizeManifestV1({ ...BASE, futureFlags: { zeta: false, nativeGate: true } });
        expect(manifest.futureFlags).toEqual({ nativeGate: true, zeta: false });
        expect(Object.keys(manifest.futureFlags ?? {})).toEqual(['nativeGate', 'zeta']);
        expect(Object.isFrozen(manifest.futureFlags)).toBe(true);
        expect(isFutureFlagEnabled(manifest, 'nativeGate')).toBe(true);
        expect(
            isFutureFlagEnabled(normalizeManifestV1({ ...BASE, futureFlags: { nativeGate: false } }), 'nativeGate'),
        ).toBe(false);
        expect('futureFlags' in normalizeManifestV1(BASE)).toBe(false);
        expect('futureFlags' in normalizeManifestV1({ ...BASE, futureFlags: {} })).toBe(false);
        // Unset, a flag takes its default: nativeGate is on from Erden 0.4.0.
        expect(isFutureFlagEnabled(normalizeManifestV1(BASE), 'nativeGate')).toBe(true);
    });

    it('has a default for every known flag', () => {
        expect(Object.keys(FUTURE_FLAG_DEFAULTS).sort()).toEqual([...KNOWN_FUTURE_FLAGS].sort());
        expect(FUTURE_FLAG_DEFAULTS).toEqual({ nativeGate: true });
        expect(Object.isFrozen(FUTURE_FLAG_DEFAULTS)).toBe(true);
    });

    it('refuses a value that is not true or false', () => {
        for (const value of ['true', 1, 0, null, {}, []]) {
            expect(refused({ futureFlags: { nativeGate: value } }), JSON.stringify(value)).toEqual([
                ['validation', 'futureFlags.nativeGate', 'A future flag is true or false'],
            ]);
        }
    });

    it('refuses a name that does not match the flag name pattern, and a map that is not an object', () => {
        for (const name of ['NativeGate', 'native-gate', '1flag', 'native_gate']) {
            expect(refused({ futureFlags: { [name]: true } }), name).toEqual([
                [
                    'validation',
                    `futureFlags.${name}`,
                    'Future flag names start with a lowercase ASCII letter followed by ASCII letters and digits, like nativeGate',
                ],
            ]);
        }
        expect(refused({ futureFlags: ['nativeGate'] })[0]?.slice(0, 2)).toEqual(['validation', 'futureFlags']);
        expect(refused({ futureFlags: true })[0]?.slice(0, 2)).toEqual(['validation', 'futureFlags']);
    });

    it('accepts a flag it does not know, and reports it', () => {
        const manifest = normalizeManifestV1({ ...BASE, futureFlags: { zeta: true, nativeGate: true, alpha: false } });
        expect(manifest.futureFlags).toEqual({ alpha: false, nativeGate: true, zeta: true });
        expect(unknownFutureFlags(manifest)).toEqual(['alpha', 'zeta']);
        expect(unknownFutureFlags(normalizeManifestV1({ ...BASE, futureFlags: { nativeGate: true } }))).toEqual([]);
        expect(unknownFutureFlags(normalizeManifestV1(BASE))).toEqual([]);
    });

    it('is read from 0.4.0, so a manifest that sets flags must require it', () => {
        expect(MANIFEST_FIELD_SINCE.futureFlags).toBe('0.4.0');
        expect(refused({ requires: { cli: '0.3.0' }, futureFlags: { nativeGate: true } })).toEqual([
            [
                'requires-too-low',
                'futureFlags',
                'Field "futureFlags" needs Erden CLI 0.4.0 or newer, and the manifest says 0.3.0; set "requires": { "cli": "0.4.0" } so an older CLI can name the release it needs',
            ],
        ]);
        const { requires: _requires, ...withoutRequires } = BASE;
        try {
            normalizeManifestV1({ ...withoutRequires, futureFlags: { nativeGate: true } });
            throw new Error('expected the manifest to be refused');
        } catch (error) {
            expect((error as ManifestParseError).diagnostics.map((item) => item.code)).toEqual(['requires-too-low']);
        }
    });

    it('round-trips through every serialization, after lint', () => {
        const manifest = normalizeManifestV1({
            ...BASE,
            lint: { rules: { 'erden/unused-prefix': 'off' } },
            futureFlags: { nativeGate: true, laterFlag: false },
        });
        for (const [format, filename] of [
            ['json', 'erden.config.json'],
            ['jsonc', 'erden.config.jsonc'],
            ['yml', 'erden.config.yml'],
            ['yaml', 'erden.config.yaml'],
            ['toml', 'erden.config.toml'],
        ] as const) {
            const text = serializeManifestV1(manifest, format);
            expect(parseManifestText({ filePath: `/project/${filename}`, text }).manifest, format).toEqual(manifest);
        }
        expect(serializeManifestV1(manifest, 'json')).toContain(
            '  "futureFlags": {\n    "laterFlag": false,\n    "nativeGate": true\n  }\n}\n',
        );
        expect(serializeManifestV1(manifest, 'yaml')).toMatch(
            /\nfutureFlags:\n {2}"laterFlag": false\n {2}"nativeGate": true\n$/u,
        );
        expect(serializeManifestV1(manifest, 'toml')).toMatch(
            /\n\[futureFlags\]\n"laterFlag" = false\n"nativeGate" = true\n$/u,
        );
    });

    it('serializes a manifest without flags exactly as before', () => {
        expect(serializeManifestV1(BASE, 'json')).not.toContain('futureFlags');
        expect(serializeManifestV1(BASE, 'yaml')).not.toContain('futureFlags');
        expect(serializeManifestV1(BASE, 'toml')).not.toContain('futureFlags');
    });

    it('is kept by the publication manifest', () => {
        expect(normalizePublicationManifestV1({ ...BASE, futureFlags: { nativeGate: true } }).futureFlags).toEqual({
            nativeGate: true,
        });
    });

    it('publishes the flags in the JSON Schema as a closed map of flag names to booleans', () => {
        const schema = generateManifestJsonSchema() as {
            readonly required: ReadonlyArray<string>;
            readonly properties: { readonly futureFlags: Record<string, unknown> };
        };
        expect(schema.required).not.toContain('futureFlags');
        expect(schema.properties.futureFlags).toMatchObject({
            type: 'object',
            additionalProperties: false,
            patternProperties: { '^[a-z][A-Za-z0-9]*$': { type: 'boolean' } },
        });
    });
});
