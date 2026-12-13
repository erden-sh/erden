import { describe, expect, it } from 'vitest';

import {
    generateManifestJsonSchema,
    isSpdxLicenseExpression,
    MANIFEST_FIELD_SINCE,
    MANIFEST_LICENSE_LIMITS,
    ManifestParseError,
    normalizeManifestV1,
    normalizePublicationManifestV1,
    parseManifestText,
    serializeManifestV1,
    suggestSpdxLicenseExpression,
} from '../src/index.js';

const BASE = {
    schemaVersion: 1,
    canonicalIri: 'https://example.test/licensed',
    alias: '@example/licensed',
    ownedIriPrefixes: ['https://example.test/licensed#'],
    sources: { ontology: ['ontology.ttl'] },
    requires: { cli: '0.4.0' },
};

const USAGE =
    'Use identifiers from https://spdx.org/licenses/, such as CC-BY-4.0, Apache-2.0 or MIT OR Apache-2.0, ' +
    'or LicenseRef-<name> for a license that is not listed there';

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

describe('manifest license', () => {
    it('accepts SPDX license expressions from the official lists, LicenseRef and exceptions included', () => {
        for (const license of [
            'CC-BY-4.0',
            'Apache-2.0',
            'MIT OR Apache-2.0',
            '(MIT AND (BSD-3-Clause OR CC0-1.0))',
            'Apache-2.0 WITH LLVM-exception',
            'GPL-2.0-or-later',
            'GPL-2.0+',
            'CC-BY-NC-SA-4.0',
            'LicenseRef-Acme-Terms-1',
            'DocumentRef-spdx-doc:LicenseRef-Acme',
        ]) {
            expect(isSpdxLicenseExpression(license), license).toBe(true);
            expect(normalizeManifestV1({ ...BASE, license }).license, license).toBe(license);
        }
    });

    it('refuses what is not an SPDX expression, with a suggestion when one is close', () => {
        expect(refused({ license: 'mit' })).toEqual([
            ['validation', 'license', `"mit" is not an SPDX license expression; did you mean "MIT"? ${USAGE}`],
        ]);
        expect(refused({ license: 'apache 2' })).toEqual([
            [
                'validation',
                'license',
                `"apache 2" is not an SPDX license expression; did you mean "Apache-2.0"? ${USAGE}`,
            ],
        ]);
        expect(refused({ license: 'Proprietary-1.0' })).toEqual([
            ['validation', 'license', `"Proprietary-1.0" is not an SPDX license expression. ${USAGE}`],
        ]);
        expect(refused({ license: '' })).toEqual([
            ['validation', 'license', `"" is not an SPDX license expression. ${USAGE}`],
        ]);
        expect(refused({ license: ' MIT' })).toEqual([
            ['validation', 'license', 'license has a space before or after "MIT"; remove it'],
        ]);
        expect(refused({ license: ['MIT'] })).toEqual([
            ['validation', 'license', `license must be a string holding an SPDX license expression. ${USAGE}`],
        ]);
        const long = `LicenseRef-${'x'.repeat(MANIFEST_LICENSE_LIMITS.maxBytes)}`;
        expect(refused({ license: long })).toEqual([
            ['validation', 'license', `license is longer than 256 bytes. ${USAGE}`],
        ]);
        for (const license of ['MIT OR', 'MIT AND (Apache-2.0', 'UNLICENSED', 'NOASSERTION', 'MIT\nOR Apache-2.0']) {
            expect(isSpdxLicenseExpression(license), license).toBe(false);
            expect(refused({ license })[0]?.slice(0, 2), license).toEqual(['validation', 'license']);
        }
        expect(suggestSpdxLicenseExpression('MIT')).toBeUndefined();
        expect(suggestSpdxLicenseExpression('Proprietary-1.0')).toBeUndefined();
    });

    it('locates the refused value in the manifest file', () => {
        const text = `${JSON.stringify({ ...BASE, license: 'mit' }, null, 4)}\n`;
        try {
            parseManifestText({ filePath: '/project/erden.config.json', text });
            throw new Error('expected the manifest to be refused');
        } catch (error) {
            const [diagnostic] = (error as ManifestParseError).diagnostics;
            expect(diagnostic?.path).toEqual(['license']);
            expect(diagnostic?.location.line).toBe(text.split('\n').findIndex((line) => line.includes('"mit"')) + 1);
        }
    });

    it('is read from 0.4.0, so a manifest that sets it must require it', () => {
        expect(MANIFEST_FIELD_SINCE.license).toBe('0.4.0');
        expect(refused({ requires: { cli: '0.3.0' }, license: 'MIT' })).toEqual([
            [
                'requires-too-low',
                'license',
                'Field "license" needs Erden CLI 0.4.0 or newer, and the manifest says 0.3.0; set "requires": { "cli": "0.4.0" } so an older CLI can name the release it needs',
            ],
        ]);
    });

    it('round-trips through every serialization, after the description', () => {
        const manifest = normalizeManifestV1({
            ...BASE,
            title: 'Licensed',
            description: 'A licensed layer.',
            license: 'MIT OR Apache-2.0',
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
            '  "description": "A licensed layer.",\n  "license": "MIT OR Apache-2.0",\n',
        );
        expect(serializeManifestV1(manifest, 'yaml')).toContain(
            'description: "A licensed layer."\nlicense: "MIT OR Apache-2.0"\n',
        );
        expect(serializeManifestV1(manifest, 'toml')).toContain(
            'description = "A licensed layer."\nlicense = "MIT OR Apache-2.0"\n',
        );
    });

    it('leaves a manifest without a license as it was', () => {
        expect('license' in normalizeManifestV1(BASE)).toBe(false);
        for (const format of ['json', 'yaml', 'toml'] as const) {
            expect(serializeManifestV1(BASE, format)).not.toMatch(/^\s*"?license"?\s*[:=]/mu);
        }
    });

    it('is kept by the publication manifest', () => {
        expect(normalizePublicationManifestV1({ ...BASE, license: 'CC-BY-4.0' }).license).toBe('CC-BY-4.0');
    });

    it('publishes the field in the JSON Schema as an optional, bounded string', () => {
        const schema = generateManifestJsonSchema() as {
            readonly required: ReadonlyArray<string>;
            readonly properties: { readonly license: Record<string, unknown> };
        };
        expect(schema.required).not.toContain('license');
        expect(schema.properties.license).toMatchObject({ type: 'string', minLength: 1, maxLength: 256 });
    });
});
