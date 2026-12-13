import { readdirSync, readFileSync } from 'node:fs';
import { createRequire } from 'node:module';

import { describe, expect, it } from 'vitest';

import {
    isSpdxLicenseExpression,
    ManifestParseError,
    normalizeManifestV1,
    parseManifestText,
    serializeManifestV1,
    spdxLicenseExpressionMessage,
    suggestSpdxLicenseExpression,
    type ManifestV1,
} from '../src/index.js';

// The CLI reads five manifest formats (`manifest-license.test.ts` is the registry's test, ported as it is). These cover
// what the registry's test does not: the refusal in every format, located on the license line, and the golden cases
// (`fixtures/manifest-license-golden.json`) that the native CLI's port of the field reads too.

const BASE = {
    schemaVersion: 1,
    canonicalIri: 'https://example.test/licensed',
    alias: '@example/licensed',
    ownedIriPrefixes: ['https://example.test/licensed#'],
    sources: { ontology: ['ontology.ttl'] },
    requires: { cli: '0.4.0' },
};

const FORMATS = [
    ['json', 'erden.config.json'],
    ['jsonc', 'erden.config.jsonc'],
    ['yml', 'erden.config.yml'],
    ['yaml', 'erden.config.yaml'],
    ['toml', 'erden.config.toml'],
] as const;

/** `BASE` with `license` in `format`, written by hand (the serializers write only valid manifests). */
function manifestText(format: (typeof FORMATS)[number][0], license: string): string {
    const manifest = normalizeManifestV1({ ...BASE, description: 'A licensed layer.' }) satisfies ManifestV1;
    const text = serializeManifestV1(manifest, format);
    const quoted = JSON.stringify(license);
    const line =
        format === 'toml'
            ? `license = ${quoted}`
            : format.startsWith('json')
              ? `"license": ${quoted},`
              : `license: ${quoted}`;
    const anchor = text.split('\n').findIndex((item) => /^\s*"?description"?\s*[:=]/u.test(item));
    const lines = text.split('\n');
    const indent = /^\s*/u.exec(lines[anchor] ?? '')?.[0] ?? '';
    lines.splice(anchor + 1, 0, `${indent}${line}`);
    return lines.join('\n');
}

function refusal(filePath: string, text: string): ManifestParseError {
    try {
        parseManifestText({ filePath, text });
    } catch (error) {
        if (error instanceof ManifestParseError) {
            return error;
        }
        throw error;
    }
    throw new Error(`expected ${filePath} to be refused`);
}

interface GoldenCase {
    readonly name: string;
    readonly license?: unknown;
    readonly requires?: string;
    readonly accepted: boolean;
    readonly diagnostics?: ReadonlyArray<{ readonly code: string; readonly path: string; readonly message: string }>;
    readonly expression?: boolean;
    readonly suggestion?: string | null;
}

interface Golden {
    readonly schema: string;
    readonly lists: Readonly<Record<string, string>>;
    readonly cases: ReadonlyArray<GoldenCase>;
}

const golden = JSON.parse(
    readFileSync(new URL('./fixtures/manifest-license-golden.json', import.meta.url), 'utf8'),
) as Golden;

describe('manifest license in every manifest format', () => {
    it('reads a valid expression from each format exactly as written', () => {
        for (const [format, filename] of FORMATS) {
            const text = manifestText(format, 'Apache-2.0 WITH LLVM-exception');
            expect(parseManifestText({ filePath: `/project/${filename}`, text }).manifest.license, format).toBe(
                'Apache-2.0 WITH LLVM-exception',
            );
        }
    });

    it('refuses an invalid expression in each format, on the line that holds it, with the same message', () => {
        for (const [format, filename] of FORMATS) {
            const text = manifestText(format, 'apache 2');
            const error = refusal(`/project/${filename}`, text);
            expect(
                error.diagnostics.map((item) => [item.code, item.path.join('.'), item.message]),
                format,
            ).toEqual([['validation', 'license', spdxLicenseExpressionMessage('apache 2')]]);
            expect(error.diagnostics[0]?.location.line, format).toBe(
                text.split('\n').findIndex((line) => line.includes('"apache 2"')) + 1,
            );
        }
    });

    it('refuses a license that is not a string in each format', () => {
        const texts = {
            json: `${JSON.stringify({ ...BASE, license: 7 }, null, 4)}\n`,
            jsonc: `// licensed\n${JSON.stringify({ ...BASE, license: ['MIT'] }, null, 4)}\n`,
            yml: manifestText('yml', 'MIT').replace('license: "MIT"', 'license: [MIT]'),
            yaml: manifestText('yaml', 'MIT').replace('license: "MIT"', 'license: true'),
            toml: manifestText('toml', 'MIT').replace('license = "MIT"', 'license = 2.0'),
        };
        for (const [format, filename] of FORMATS) {
            const error = refusal(`/project/${filename}`, texts[format]);
            expect(
                error.diagnostics.map((item) => [item.code, item.path.join('.'), item.message]),
                format,
            ).toEqual([['validation', 'license', spdxLicenseExpressionMessage(null)]]);
        }
    });
});

describe('manifest license golden cases', () => {
    it('pins the SPDX lists the cases were written against', () => {
        const fromContracts = createRequire(import.meta.url);
        const fromParser = createRequire(fromContracts.resolve('spdx-expression-parse'));
        const fromCorrect = createRequire(fromContracts.resolve('spdx-correct'));
        function version(require: NodeJS.Require, name: string): string {
            return (require(`${name}/package.json`) as { readonly version: string }).version;
        }
        expect({
            'spdx-correct': version(fromContracts, 'spdx-correct'),
            'spdx-expression-parse': version(fromContracts, 'spdx-expression-parse'),
            'spdx-exceptions': version(fromParser, 'spdx-exceptions'),
            'spdx-license-ids': version(fromParser, 'spdx-license-ids'),
            'spdx-license-ids (via spdx-correct)': version(fromCorrect, 'spdx-license-ids'),
        }).toEqual(golden.lists);
    });

    for (const item of golden.cases) {
        it(item.name, () => {
            const extra = {
                ...(Object.hasOwn(item, 'license') ? { license: item.license } : {}),
                ...(item.requires === undefined ? {} : { requires: { cli: item.requires } }),
            };
            if (item.accepted) {
                expect(normalizeManifestV1({ ...BASE, ...extra }).license).toBe(item.license);
            } else {
                try {
                    normalizeManifestV1({ ...BASE, ...extra });
                    throw new Error('expected the manifest to be refused');
                } catch (error) {
                    expect(error).toBeInstanceOf(ManifestParseError);
                    expect(
                        (error as ManifestParseError).diagnostics.map((diagnostic) => ({
                            code: diagnostic.code,
                            path: diagnostic.path.join('.'),
                            message: diagnostic.message,
                        })),
                    ).toEqual(item.diagnostics);
                }
            }
            if (typeof item.license === 'string') {
                expect(isSpdxLicenseExpression(item.license)).toBe(item.expression);
                expect(suggestSpdxLicenseExpression(item.license) ?? null).toBe(item.suggestion);
            }
        });
    }
});

describe('manifest license and the license policy of what Erden ships', () => {
    // The release's license policy (release/license-policy.json, selectLicenses) governs only the dependencies Erden
    // itself ships. It never limits the license a project publishes under: any valid SPDX expression is accepted.
    it('accepts licenses that Erden would not ship as a dependency', () => {
        for (const license of ['GPL-3.0-only', 'AGPL-3.0-or-later', 'CC-BY-NC-4.0', 'LicenseRef-Proprietary']) {
            expect(isSpdxLicenseExpression(license), license).toBe(true);
            expect(normalizeManifestV1({ ...BASE, license }).license, license).toBe(license);
        }
    });

    it('does not read the license policy', () => {
        const sources = new URL('../src/', import.meta.url);
        const files = readdirSync(sources, { recursive: true, encoding: 'utf8' }).filter((file) =>
            file.endsWith('.ts'),
        );
        expect(files.length).toBeGreaterThan(0);
        for (const file of files) {
            const text = readFileSync(new URL(file, sources), 'utf8');
            expect(text, file).not.toMatch(/license-policy|selectLicenses/u);
        }
    });
});
