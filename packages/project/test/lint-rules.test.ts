import { describe, expect, it } from 'vitest';

import { encodeLintReport, LINT_FINDINGS_PER_RULE, LINT_RULES, renderLintReport } from '../src/index.js';

import {
    CLEAN,
    findingsOf,
    LINT_IRI,
    lintTestProject,
    PREFIXES,
    type LintTestDependency,
} from './support/lint-project.js';

const CORE = 'https://example.test/core';
const BASE = 'https://example.test/base';

function core(extra: Partial<LintTestDependency> = {}): LintTestDependency {
    return {
        identifier: '@example/core',
        canonicalIri: CORE,
        sources: { 'core.ttl': `@prefix owl: <http://www.w3.org/2002/07/owl#> .\n<${CORE}> a owl:Ontology .\n` },
        ...extra,
    };
}

describe('lint engine', () => {
    it('passes a clean project and lists every rule with its default severity', () => {
        const report = lintTestProject({ sources: { 'ontology.ttl': CLEAN } });
        expect(report.outcome).toBe('passed');
        expect(report.findings).toEqual([]);
        expect(report.summary).toEqual({ errors: 0, warnings: 0 });
        expect(report.rules.map((rule) => [rule.name, rule.severity])).toEqual(
            LINT_RULES.map((rule) => [rule.meta.name, rule.meta.defaultSeverity]),
        );
        expect(report.rules.filter((rule) => rule.severity === 'error').map((rule) => rule.name)).toEqual([
            'erden/import-without-dependency',
            'erden/ontology-iri-mismatch',
            'erden/unknown-rule',
        ]);
        expect(renderLintReport(report)).toBe('Erden lint: PASSED (0 errors, 0 warnings)\n');
    });

    it('gives every rule a unique erden/ name and a summary', () => {
        const names = LINT_RULES.map((rule) => rule.meta.name);
        expect(new Set(names).size).toBe(names.length);
        for (const rule of LINT_RULES) {
            expect(rule.meta.name).toMatch(/^erden\/[a-z]+(?:-[a-z]+)*$/u);
            expect(rule.meta.summary.endsWith('.')).toBe(true);
        }
    });

    it('applies the manifest severity overrides: off silences, warn passes, error fails', () => {
        const sources = {
            'ontology.ttl': `${PREFIXES}<${LINT_IRI}> a owl:Ontology ; owl:imports <https://example.test/elsewhere> .\n`,
        };
        const byDefault = lintTestProject({ sources });
        expect(byDefault.outcome).toBe('failed');
        expect(byDefault.summary).toEqual({ errors: 1, warnings: 2 });
        const warned = lintTestProject({
            sources,
            manifest: { lint: { rules: { 'erden/import-without-dependency': 'warn', 'erden/unused-prefix': 'off' } } },
        });
        expect(warned.outcome).toBe('passed');
        expect(warned.summary).toEqual({ errors: 0, warnings: 1 });
        expect(warned.findings.map((finding) => [finding.rule, finding.severity])).toEqual([
            ['erden/import-without-dependency', 'warn'],
        ]);
        const strict = lintTestProject({
            sources: { 'ontology.ttl': CLEAN },
            files: ['erden.config.json', 'ontology.ttl'],
            manifest: { lint: { rules: { 'erden/missing-license': 'error', 'erden/missing-notice': 'off' } } },
        });
        expect(strict.outcome).toBe('failed');
        expect(strict.findings.map((finding) => finding.rule)).toEqual(['erden/missing-license']);
    });

    it('reports a rule name it does not know instead of ignoring it', () => {
        const report = lintTestProject({
            sources: { 'ontology.ttl': CLEAN },
            manifest: { lint: { rules: { 'erden/unused-dependencies': 'off' } } },
        });
        expect(report.outcome).toBe('failed');
        expect(findingsOf(report, 'erden/unknown-rule')).toEqual([
            [
                'erden.config.json',
                15,
                'lint.rules names "erden/unused-dependencies", which is not a rule of this release of Erden',
            ],
        ]);
        expect(report.findings[0]?.hint).toContain('erden/unused-dependency,');
    });

    it('warns about a future flag it does not know instead of ignoring it, and passes a known one', () => {
        const report = lintTestProject({
            sources: { 'ontology.ttl': CLEAN },
            manifest: { requires: { cli: '0.4.0' }, futureFlags: { nativeGate: true, nativeGates: false } },
        });
        expect(report.outcome).toBe('passed');
        expect(report.summary).toEqual({ errors: 0, warnings: 1 });
        expect(report.findings.map((finding) => [finding.rule, finding.severity])).toEqual([
            ['erden/unknown-future-flag', 'warn'],
        ]);
        expect(findingsOf(report, 'erden/unknown-future-flag')).toEqual([
            [
                'erden.config.json',
                18,
                'futureFlags names "nativeGates", which is not a future flag of this release of Erden, so it has no effect',
            ],
        ]);
        expect(report.findings[0]?.hint).toContain('The flags are: nativeGate.');
        expect(report.findings[0]?.data).toEqual({ flag: 'nativeGates' });
        const known = lintTestProject({
            sources: { 'ontology.ttl': CLEAN },
            manifest: { requires: { cli: '0.4.0' }, futureFlags: { nativeGate: false } },
        });
        expect(known.findings).toEqual([]);
    });

    it('skips the rules that read the dependency closure when it is unavailable, and says why', () => {
        const report = lintTestProject({
            sources: {
                'ontology.ttl': `${PREFIXES}<${LINT_IRI}> a owl:Ontology ; owl:imports <${CORE}> .\nex:A a owl:Class .\n`,
            },
            manifest: { dependencies: { '@example/core': '^1.0.0' } },
            dependencies: null,
        });
        expect(report.outcome).toBe('passed');
        expect(report.skipped).toEqual(
            [
                'erden/import-without-dependency',
                'erden/transitive-dependency-use',
                'erden/unused-dependency',
                'erden/term-outside-owned-prefix',
            ].map((rule) => ({
                rule,
                reason: 'erden.lock is missing or the dependencies are not installed; run erden install',
            })),
        );
        expect(renderLintReport(report)).toContain(
            'skipped[erden/import-without-dependency] erden.lock is missing or the dependencies are not installed; run erden install\n',
        );
    });

    it('emits canonical JSON and a human rendering with the place and the fix', () => {
        const report = lintTestProject({
            sources: {
                'ontology.ttl': `${PREFIXES}<${LINT_IRI}> a owl:Ontology ;\n    owl:imports <https://example.test/elsewhere> .\nex:A a owl:Class ; rdfs:label "A" .\n`,
            },
        });
        const json = encodeLintReport(report);
        expect(json.endsWith('\n')).toBe(true);
        expect(JSON.parse(json)).toEqual(JSON.parse(JSON.stringify(report)));
        expect(
            json.startsWith('{"allowed":[],"findings":[{"column":5,"data":{"iri":"https://example.test/elsewhere"'),
        ).toBe(true);
        expect(renderLintReport(report)).toBe(
            [
                'Erden lint: FAILED (1 error, 0 warnings)',
                '',
                'error[erden/import-without-dependency] ontology.ttl:5:5',
                '  owl:imports <https://example.test/elsewhere> does not resolve to this project or to any declared dependency',
                "  fix: Add the package that publishes <https://example.test/elsewhere> to dependencies in erden.config.json (erden add <identifier>@<range>). If a declared dependency is that ontology under another IRI (a file URL, say), list <https://example.test/elsewhere> under provides in that dependency's manifest, or under lint.allowedImports here with the reason. If no package publishes it, publish it first, or allow it under lint.allowedImports with the reason.",
                '',
            ].join('\n'),
        );
    });

    it('lists at most a bounded number of findings per rule and still counts them all', () => {
        const count = LINT_FINDINGS_PER_RULE + 5;
        const prefixes = Array.from(
            { length: count },
            (_, index) => `@prefix p${String(index)}: <https://example.test/p${String(index)}#> .`,
        );
        const report = lintTestProject({ sources: { 'ontology.ttl': `${prefixes.join('\n')}\n${CLEAN}` } });
        expect(report.rules.find((rule) => rule.name === 'erden/unused-prefix')?.findingCount).toBe(count);
        expect(report.findings).toHaveLength(LINT_FINDINGS_PER_RULE);
        expect(report.summary.warnings).toBe(count);
        expect(renderLintReport(report)).toContain('erden/unused-prefix: 5 more findings are not listed\n');
    });
});

describe('erden/import-without-dependency', () => {
    function importing(iri: string) {
        return {
            'ontology.ttl': `${PREFIXES}<${LINT_IRI}> a owl:Ontology ; owl:imports <${iri}> .\nex:A a owl:Class ; rdfs:label "A" .\n`,
        };
    }

    it('accepts an import of the project itself, of another ontology it declares, and of its version IRI', () => {
        const report = lintTestProject({
            sources: {
                'ontology.ttl': `${PREFIXES}<${LINT_IRI}> a owl:Ontology ; owl:versionIRI <${LINT_IRI}/1.0.0> ;\n    owl:imports <${LINT_IRI}/module>, <${LINT_IRI}/1.0.0>, <${LINT_IRI}> .\nex:A a owl:Class ; rdfs:label "A" .\n`,
                'module.ttl': `@prefix owl: <http://www.w3.org/2002/07/owl#> .\n<${LINT_IRI}/module> a owl:Ontology .\n`,
            },
        });
        expect(findingsOf(report, 'erden/import-without-dependency')).toEqual([]);
    });

    it('accepts an import of a declared dependency by canonical IRI, differing by a trailing # or /', () => {
        for (const iri of [CORE, `${CORE}#`, `${CORE}/`]) {
            const report = lintTestProject({ sources: importing(iri), dependencies: [core()] });
            expect(report.outcome, iri).toBe('passed');
            expect(findingsOf(report, 'erden/unused-dependency')).toEqual([]);
        }
    });

    it('accepts an import of an ontology or a version IRI that a declared dependency declares in its sources', () => {
        const dependency = core({
            sources: {
                'core.ttl': `@prefix owl: <http://www.w3.org/2002/07/owl#> .\n<${CORE}> a owl:Ontology ; owl:versionIRI <${CORE}/2024> .\n<${CORE}/part> a owl:Ontology .\n`,
            },
        });
        for (const iri of [`${CORE}/2024`, `${CORE}/part`]) {
            expect(lintTestProject({ sources: importing(iri), dependencies: [dependency] }).outcome, iri).toBe(
                'passed',
            );
        }
    });

    it('resolves an import of a dependency by its version IRI even when the project restates that version IRI', () => {
        // The project says which version of the dependency it means and imports it by that IRI. The statement is
        // about the dependency, not about an ontology of the project, so the dependency's own sources decide.
        const dependency = core({
            sources: {
                'core.ttl': `@prefix owl: <http://www.w3.org/2002/07/owl#> .\n<${CORE}> a owl:Ontology ; owl:versionIRI <${CORE}/1.0.0> .\n`,
            },
        });
        const report = lintTestProject({
            sources: {
                'ontology.ttl': `${PREFIXES}<${LINT_IRI}> a owl:Ontology ; owl:imports <${CORE}/1.0.0> .\n<${CORE}> owl:versionIRI <${CORE}/1.0.0> .\nex:A a owl:Class ; rdfs:label "A" .\n`,
            },
            dependencies: [dependency],
        });
        expect(findingsOf(report, 'erden/import-without-dependency')).toEqual([]);
        // A version IRI the project only claims for the dependency does not make the import resolve.
        const claimed = lintTestProject({
            sources: {
                'ontology.ttl': `${PREFIXES}<${LINT_IRI}> a owl:Ontology ; owl:imports <${CORE}/9.9.9> .\n<${CORE}> owl:versionIRI <${CORE}/9.9.9> .\nex:A a owl:Class ; rdfs:label "A" .\n`,
            },
            dependencies: [dependency],
        });
        expect(findingsOf(claimed, 'erden/import-without-dependency')).toHaveLength(1);
    });

    it('refuses an import by a version IRI of another version than the locked dependency, and says so', () => {
        // The lock holds core 1.0.0, whose sources declare <core/1.0.0>. An import of <core/0.9.0> names a release the
        // project does not have: the statements it would import are not in the closure, so it is unresolved, an
        // error. The message names the declared dependency so the fix is a version change, not a new package.
        const dependency = core({
            sources: {
                'core.ttl': `@prefix owl: <http://www.w3.org/2002/07/owl#> .\n<${CORE}> a owl:Ontology ; owl:versionIRI <${CORE}/1.0.0> .\n`,
            },
        });
        const report = lintTestProject({ sources: importing(`${CORE}/0.9.0`), dependencies: [dependency] });
        expect(report.outcome).toBe('failed');
        const finding = report.findings.find((item) => item.rule === 'erden/import-without-dependency');
        expect(finding?.message).toBe(
            `owl:imports <${CORE}/0.9.0> does not resolve to this project or to any declared dependency; @example/core is declared, but the locked release 1.0.0 does not answer to that IRI`,
        );
        expect(finding?.hint).toBe(
            `If <${CORE}/0.9.0> is another version of @example/core, depend on the version that declares it (erden add @example/core@<range>) or import the IRI release 1.0.0 declares. Otherwise list it under provides in that package's manifest, or under lint.allowedImports in erden.config.json with the reason.`,
        );
        expect(finding?.data).toEqual({
            iri: `${CORE}/0.9.0`,
            resolution: 'unresolved',
            near: CORE,
            nearVersion: '1.0.0',
        });
    });

    it('refuses an import nothing provides, at the import statement', () => {
        const report = lintTestProject({
            sources: importing('https://example.test/elsewhere'),
            dependencies: [core()],
        });
        expect(report.outcome).toBe('failed');
        expect(findingsOf(report, 'erden/import-without-dependency')).toEqual([
            [
                'ontology.ttl',
                4,
                'owl:imports <https://example.test/elsewhere> does not resolve to this project or to any declared dependency',
            ],
        ]);
        expect(report.findings.find((finding) => finding.rule === 'erden/import-without-dependency')?.data).toEqual({
            iri: 'https://example.test/elsewhere',
            resolution: 'unresolved',
        });
    });

    it('refuses an import that only a transitive dependency provides, and names the package to declare', () => {
        const report = lintTestProject({
            sources: importing(BASE),
            dependencies: [core({ dependsOn: [BASE] }), { identifier: null, canonicalIri: BASE, version: '2.1.0' }],
        });
        const finding = report.findings.find((item) => item.rule === 'erden/import-without-dependency');
        expect(finding?.severity).toBe('error');
        expect(finding?.message).toBe(
            `owl:imports <${BASE}> is provided by <${BASE}>@2.1.0, which is not a declared dependency; it is installed only because @example/core depends on it`,
        );
        expect(finding?.hint).toBe(`Declare it: erden add ${BASE}@^2.1.0`);
        expect(finding?.data).toEqual({
            iri: BASE,
            resolution: 'transitive',
            provider: BASE,
            providerVersion: '2.1.0',
        });
    });

    // The IATA ONE Record cargo ontology imports its code lists by the file's URL, and a mirror keeps upstream bytes.
    const FILE_URL = 'https://raw.githubusercontent.com/example/ontology/main/code-lists.ttl';

    it('refuses an import of a declared dependency by a file URL the dependency does not declare', () => {
        const report = lintTestProject({ sources: importing(FILE_URL), dependencies: [core()] });
        expect(findingsOf(report, 'erden/import-without-dependency').map(([, , message]) => message)).toEqual([
            `owl:imports <${FILE_URL}> does not resolve to this project or to any declared dependency`,
        ]);
        // The dependency is declared and still looks unused, which points at the same gap.
        expect(findingsOf(report, 'erden/unused-dependency')).toHaveLength(1);
    });

    it('accepts that import once the declared dependency lists the file URL under provides', () => {
        const report = lintTestProject({
            sources: importing(FILE_URL),
            dependencies: [core({ provides: [FILE_URL] })],
        });
        expect(report.outcome).toBe('passed');
        expect(report.findings).toEqual([]);
        expect(report.allowed).toEqual([]);
    });

    it('does not accept a provided IRI from a package that is only a transitive dependency', () => {
        const report = lintTestProject({
            sources: importing(FILE_URL),
            dependencies: [core({ dependsOn: [BASE] }), { identifier: null, canonicalIri: BASE, provides: [FILE_URL] }],
        });
        expect(report.findings.find((item) => item.rule === 'erden/import-without-dependency')?.data).toMatchObject({
            resolution: 'transitive',
            provider: BASE,
        });
    });

    it('accepts an import of the project by an IRI its own manifest provides', () => {
        const report = lintTestProject({ sources: importing(FILE_URL), manifest: { provides: [FILE_URL] } });
        expect(findingsOf(report, 'erden/import-without-dependency')).toEqual([]);
    });

    it('accepts an import the manifest allows with a reason, and lists the exception in the report', () => {
        const reason = 'Upstream imports the code lists by file URL; @example/core is that ontology.';
        const report = lintTestProject({
            sources: importing(FILE_URL),
            dependencies: [core()],
            manifest: {
                dependencies: { '@example/core': '^1.0.0' },
                lint: { allowedImports: { [FILE_URL]: reason, 'https://example.test/gone': 'No longer imported.' } },
            },
        });
        expect(findingsOf(report, 'erden/import-without-dependency')).toEqual([]);
        expect(report.rules.find((rule) => rule.name === 'erden/import-without-dependency')?.severity).toBe('error');
        expect(report.allowed).toEqual([
            {
                rule: 'erden/import-without-dependency',
                subject: 'https://example.test/gone',
                reason: 'No longer imported.',
                used: false,
            },
            { rule: 'erden/import-without-dependency', subject: FILE_URL, reason, used: true },
        ]);
        const rendered = renderLintReport(report);
        expect(rendered).toContain(`allowed[erden/import-without-dependency] <${FILE_URL}>: ${reason}\n`);
        expect(rendered).toContain(
            'allowed[erden/import-without-dependency] <https://example.test/gone>: No longer imported. (no source imports it any more; remove the entry)\n',
        );
    });

    it('allows only the imports it names: another unresolved import is still an error', () => {
        const report = lintTestProject({
            sources: {
                'ontology.ttl': `${PREFIXES}<${LINT_IRI}> a owl:Ontology ; owl:imports <${FILE_URL}>, <https://example.test/elsewhere> .\nex:A a owl:Class ; rdfs:label "A" .\n`,
            },
            manifest: { lint: { allowedImports: { [FILE_URL]: 'Mirrored upstream file.' } } },
        });
        expect(report.outcome).toBe('failed');
        expect(findingsOf(report, 'erden/import-without-dependency').map(([, , message]) => message)).toEqual([
            'owl:imports <https://example.test/elsewhere> does not resolve to this project or to any declared dependency',
        ]);
    });

    it('reports one finding per file for an import written twice', () => {
        const report = lintTestProject({
            sources: {
                'ontology.ttl': `${PREFIXES}<${LINT_IRI}> a owl:Ontology ; owl:imports <https://example.test/x> .\n<${LINT_IRI}/b> a owl:Ontology ; owl:imports <https://example.test/x> .\nex:A a owl:Class ; rdfs:label "A" .\n`,
            },
        });
        expect(findingsOf(report, 'erden/import-without-dependency')).toHaveLength(1);
    });
});

describe('erden/unused-dependency and erden/transitive-dependency-use', () => {
    function using(term: string) {
        return {
            'ontology.ttl': `${PREFIXES}@prefix core: <${CORE}#> .\n@prefix base: <${BASE}#> .\n<${LINT_IRI}> a owl:Ontology .\nex:A a owl:Class ; rdfs:subClassOf ${term} .\n`,
        };
    }

    it('warns about a declared dependency the project neither imports nor uses, at its manifest line', () => {
        const report = lintTestProject({ sources: { 'ontology.ttl': CLEAN }, dependencies: [core()] });
        expect(report.outcome).toBe('passed');
        expect(findingsOf(report, 'erden/unused-dependency')).toEqual([
            [
                'erden.config.json',
                14,
                `Dependency @example/core (<${CORE}>) is declared, but this project imports none of its ontologies and uses none of its terms`,
            ],
        ]);
    });

    it('counts a term under an owned prefix, a datatype, and a shape or question that names the package as uses', () => {
        expect(
            findingsOf(
                lintTestProject({ sources: using('core:Thing'), dependencies: [core()] }),
                'erden/unused-dependency',
            ),
        ).toEqual([]);
        const datatype = {
            'ontology.ttl': `${PREFIXES}@prefix core: <${CORE}#> .\n<${LINT_IRI}> a owl:Ontology .\nex:A a owl:Class ; rdfs:label "x"^^core:code .\n`,
        };
        expect(
            findingsOf(lintTestProject({ sources: datatype, dependencies: [core()] }), 'erden/unused-dependency'),
        ).toEqual([]);
        const shaped = lintTestProject({
            sources: { 'ontology.ttl': CLEAN },
            dependencies: [core()],
            auxiliaryTexts: [`PREFIX core: <${CORE}#>\nASK { ?s a core:Thing }`],
        });
        expect(findingsOf(shaped, 'erden/unused-dependency')).toEqual([]);
    });

    it('warns when the terms come from a package that is only a transitive dependency', () => {
        const report = lintTestProject({
            sources: using('base:Thing'),
            dependencies: [core({ dependsOn: [BASE] }), { identifier: null, canonicalIri: BASE }],
        });
        expect(findingsOf(report, 'erden/transitive-dependency-use')).toEqual([
            [
                'ontology.ttl',
                7,
                `1 statement uses terms owned by <${BASE}>@1.0.0 (first: <${BASE}#Thing>), which is not a declared dependency; it is installed only because @example/core depends on it`,
            ],
        ]);
        expect(findingsOf(report, 'erden/unused-dependency').map(([, , message]) => message.slice(0, 24))).toEqual([
            'Dependency @example/core',
        ]);
    });

    it('gives a term to the package with the longest owned prefix', () => {
        const report = lintTestProject({
            sources: {
                'ontology.ttl': `${PREFIXES}@prefix sub: <${CORE}/sub#> .\n<${LINT_IRI}> a owl:Ontology .\nex:A a owl:Class ; rdfs:subClassOf sub:Thing .\n`,
            },
            dependencies: [
                core({ ownedIriPrefixes: [CORE] }),
                { identifier: '@example/sub', canonicalIri: `${CORE}/sub` },
            ],
        });
        expect(findingsOf(report, 'erden/unused-dependency').map(([, , message]) => message.slice(0, 24))).toEqual([
            'Dependency @example/core',
        ]);
    });
});

describe('erden/ontology-iri-mismatch and erden/missing-ontology-header', () => {
    it('refuses sources whose only ontology is not the canonical IRI', () => {
        const report = lintTestProject({
            sources: {
                'ontology.ttl': `${PREFIXES}<https://example.test/other> a owl:Ontology .\nex:A a owl:Class ; rdfs:label "A" .\n`,
            },
        });
        expect(report.outcome).toBe('failed');
        expect(findingsOf(report, 'erden/ontology-iri-mismatch')).toEqual([
            [
                'ontology.ttl',
                4,
                `The sources declare the owl:Ontology <https://example.test/other>, but none is the manifest's canonicalIri <${LINT_IRI}>`,
            ],
        ]);
    });

    it('accepts several ontologies when one is canonical, and a canonical IRI that differs by a trailing #', () => {
        const several = lintTestProject({
            sources: {
                'ontology.ttl': `${PREFIXES}<https://example.test/other> a owl:Ontology .\n<${LINT_IRI}> a owl:Ontology .\nex:A a owl:Class ; rdfs:label "A" .\n`,
            },
        });
        expect(findingsOf(several, 'erden/ontology-iri-mismatch')).toEqual([]);
        const hash = lintTestProject({
            sources: {
                'ontology.ttl': `${PREFIXES}<${LINT_IRI}#> a owl:Ontology .\nex:A a owl:Class ; rdfs:label "A" .\n`,
            },
        });
        expect(findingsOf(hash, 'erden/ontology-iri-mismatch')).toEqual([]);
    });

    it('warns, without failing, when no source declares an ontology', () => {
        const report = lintTestProject({
            sources: { 'ontology.ttl': `${PREFIXES}ex:A a owl:Class ; rdfs:label "A" .\n` },
        });
        expect(report.outcome).toBe('passed');
        expect(findingsOf(report, 'erden/missing-ontology-header')).toEqual([
            ['ontology.ttl', null, 'No source declares an owl:Ontology'],
        ]);
        expect(findingsOf(report, 'erden/ontology-iri-mismatch')).toEqual([]);
    });
});

describe('erden/version-iri-mismatch', () => {
    function versioned(statements: string) {
        return {
            'ontology.ttl': `${PREFIXES}<${LINT_IRI}> a owl:Ontology ; ${statements} .\nex:A a owl:Class ; rdfs:label "A" .\n`,
        };
    }

    it('compares the version IRI and versionInfo with the version being released', () => {
        const sources = versioned(`owl:versionIRI <${LINT_IRI}/0.1.0> ; owl:versionInfo "v0.1.0"`);
        expect(findingsOf(lintTestProject({ sources, releaseVersion: '0.1.0' }), 'erden/version-iri-mismatch')).toEqual(
            [],
        );
        expect(findingsOf(lintTestProject({ sources }), 'erden/version-iri-mismatch')).toEqual([]);
        expect(
            findingsOf(lintTestProject({ sources, releaseVersion: '0.2.0' }), 'erden/version-iri-mismatch').map(
                ([, , message]) => message,
            ),
        ).toEqual([
            `owl:versionIRI <${LINT_IRI}/0.1.0> names version 0.1.0, but this release is 0.2.0`,
            'owl:versionInfo "v0.1.0" is not the version being released, 0.2.0',
        ]);
    });

    it('checks a release with SemVer build metadata as its version without the metadata', () => {
        const sources = versioned(`owl:versionIRI <${LINT_IRI}/3.0.1> ; owl:versionInfo "3.0.1"`);
        expect(
            findingsOf(lintTestProject({ sources, releaseVersion: '3.0.1+erden.1' }), 'erden/version-iri-mismatch'),
        ).toEqual([]);
        expect(
            findingsOf(
                lintTestProject({
                    sources: versioned(`owl:versionIRI <${LINT_IRI}/3.0.1+erden.1> ; owl:versionInfo "3.0.1+erden.1"`),
                    releaseVersion: '3.0.1+erden.1',
                }),
                'erden/version-iri-mismatch',
            ),
        ).toEqual([]);
        expect(
            findingsOf(lintTestProject({ sources, releaseVersion: '3.0.2+erden.1' }), 'erden/version-iri-mismatch').map(
                ([, , message]) => message,
            ),
        ).toEqual([
            `owl:versionIRI <${LINT_IRI}/3.0.1> names version 3.0.1, but this release is 3.0.2`,
            'owl:versionInfo "3.0.1" is not the version being released, 3.0.2',
        ]);
    });

    it('compares the two with each other when no release version is known', () => {
        const report = lintTestProject({
            sources: versioned(`owl:versionIRI <${LINT_IRI}/0.1.0> ; owl:versionInfo "0.3.0"`),
        });
        expect(findingsOf(report, 'erden/version-iri-mismatch').map(([, , message]) => message)).toEqual([
            `owl:versionIRI <${LINT_IRI}/0.1.0> names version 0.1.0, but owl:versionInfo says "0.3.0"`,
        ]);
    });

    it('never reads a dated upstream version IRI or free-text versionInfo as a version', () => {
        const report = lintTestProject({
            sources: versioned(
                'owl:versionIRI <http://www.w3.org/ns/prov-o-20130430> ; owl:versionInfo "Recommendation of 30 April 2013"',
            ),
            releaseVersion: '2013.4.30',
        });
        expect(findingsOf(report, 'erden/version-iri-mismatch')).toEqual([]);
    });

    it('warns about two different version IRIs on one ontology', () => {
        const report = lintTestProject({
            sources: versioned(`owl:versionIRI <${LINT_IRI}/a>, <${LINT_IRI}/b>`),
        });
        expect(findingsOf(report, 'erden/version-iri-mismatch').map(([, , message]) => message)).toEqual([
            `<${LINT_IRI}> has 2 different owl:versionIRI values (<${LINT_IRI}/a>, <${LINT_IRI}/b>)`,
        ]);
    });
});

describe('erden/term-outside-owned-prefix', () => {
    function declaring(statements: string) {
        return {
            'ontology.ttl': `${PREFIXES}@prefix other: <https://example.test/other#> .\n@prefix skos: <http://www.w3.org/2004/02/skos/core#> .\n<${LINT_IRI}> a owl:Ontology .\nex:A a owl:Class ; rdfs:label "A" .\n${statements}\n`,
        };
    }

    it('warns once per namespace about declared terms that neither the project nor a dependency owns', () => {
        const report = lintTestProject({
            sources: declaring(
                'other:B a owl:Class ; rdfs:label "B" .\nother:p a owl:ObjectProperty .\nother:c a skos:Concept .',
            ),
        });
        expect(report.outcome).toBe('passed');
        expect(findingsOf(report, 'erden/term-outside-owned-prefix')).toEqual([
            [
                'ontology.ttl',
                8,
                '3 terms are declared under <https://example.test/other#> (first: <https://example.test/other#B>), which is not under ownedIriPrefixes and which no dependency owns',
            ],
        ]);
    });

    it('accepts a borrowed-term declaration when a package of the closure owns the namespace', () => {
        const report = lintTestProject({
            sources: declaring('other:B a owl:Class .'),
            dependencies: [core({ ownedIriPrefixes: ['https://example.test/other#'] })],
        });
        expect(findingsOf(report, 'erden/term-outside-owned-prefix')).toEqual([]);
    });

    it('does not count individuals, the ontology header, or reserved vocabulary', () => {
        const report = lintTestProject({
            sources: declaring(
                '<https://people.example/alice> a ex:A, owl:NamedIndividual .\nrdfs:label a owl:AnnotationProperty .',
            ),
        });
        expect(findingsOf(report, 'erden/term-outside-owned-prefix')).toEqual([]);
    });

    it('respects outsideProfile: in report mode a bare declaration is not a finding, a described term is', () => {
        const bare = declaring('other:B a owl:Class .');
        expect(findingsOf(lintTestProject({ sources: bare }), 'erden/term-outside-owned-prefix')).toHaveLength(1);
        expect(
            findingsOf(
                lintTestProject({ sources: bare, manifest: { outsideProfile: 'report' } }),
                'erden/term-outside-owned-prefix',
            ),
        ).toEqual([]);
        expect(
            findingsOf(
                lintTestProject({
                    sources: declaring('other:B a owl:Class ; rdfs:label "B" .'),
                    manifest: { outsideProfile: 'report' },
                }),
                'erden/term-outside-owned-prefix',
            ),
        ).toHaveLength(1);
    });
});

describe('prefix hygiene', () => {
    it('warns about IRIs whose scheme is a prefix nobody declared, counted per file and prefix', () => {
        const report = lintTestProject({
            sources: {
                'ontology.ttl': `${PREFIXES}<${LINT_IRI}> a owl:Ontology .\nex:A a owl:Class ; rdfs:subClassOf <cefact:Party> ; rdfs:seeAlso <cefact:Trade>, <urn:isbn:1>, <mailto:a@example.test>, <dtmi:dtdl:class:Component> .\n`,
            },
        });
        expect(report.outcome).toBe('passed');
        expect(findingsOf(report, 'erden/undeclared-prefix')).toEqual([
            [
                'ontology.ttl',
                5,
                '2 IRIs use "cefact:" as a scheme (first: <cefact:Party>); it reads as a prefix that was never declared, so the names were not expanded',
            ],
        ]);
    });

    it('finds an unexpanded prefix in JSON-LD, where an undeclared prefix is not a syntax error', () => {
        const report = lintTestProject({
            sources: {
                'ontology.jsonld': JSON.stringify({
                    '@context': { owl: 'http://www.w3.org/2002/07/owl#' },
                    '@graph': [
                        { '@id': LINT_IRI, '@type': 'owl:Ontology' },
                        { '@id': 'cefact:Party', '@type': 'owl:Class' },
                    ],
                }),
            },
        });
        expect(
            findingsOf(report, 'erden/undeclared-prefix').map(([file, , message]) => [file, message.slice(0, 32)]),
        ).toEqual([['ontology.jsonld', '1 IRI uses "cefact:" as a scheme']]);
    });

    it('warns about a well-known prefix bound to another namespace, at its line', () => {
        const report = lintTestProject({
            sources: {
                'ontology.ttl': `${PREFIXES}@prefix skos: <http://www.w3.org/2004/02/skos/core> .\n<${LINT_IRI}> a owl:Ontology .\nex:A a owl:Class ; skos:prefLabel "A" .\n`,
            },
        });
        expect(findingsOf(report, 'erden/prefix-namespace-mismatch')).toEqual([
            [
                'ontology.ttl',
                4,
                'Prefix "skos:" is bound to <http://www.w3.org/2004/02/skos/core>, not its usual namespace <http://www.w3.org/2004/02/skos/core#>',
            ],
        ]);
    });

    it('warns when one label means two namespaces in two files, but not for the default prefix', () => {
        function file(namespace: string, header: string) {
            return `@prefix : <${LINT_IRI}/${namespace}#> .\n@prefix part: <${LINT_IRI}/${namespace}#> .\n@prefix owl: <http://www.w3.org/2002/07/owl#> .\n${header}:A a owl:Class .\npart:B a owl:Class .\n`;
        }
        const report = lintTestProject({
            sources: { 'a.ttl': file('a', `<${LINT_IRI}> a owl:Ontology .\n`), 'b.ttl': file('b', '') },
            manifest: { ownedIriPrefixes: [`${LINT_IRI}/`] },
        });
        expect(findingsOf(report, 'erden/prefix-namespace-mismatch')).toEqual([
            ['b.ttl', 2, `Prefix "part:" is bound to <${LINT_IRI}/b#> here and to <${LINT_IRI}/a#> in a.ttl`],
        ]);
    });

    it('warns about a declared prefix no name uses, and counts a datatype as a use', () => {
        const report = lintTestProject({
            sources: {
                'ontology.ttl': `${PREFIXES}@prefix xsd: <http://www.w3.org/2001/XMLSchema#> .\n@prefix dcterms: <http://purl.org/dc/terms/> .\n<${LINT_IRI}> a owl:Ontology .\nex:A a owl:Class ; rdfs:label "A"^^xsd:string .\n`,
            },
        });
        expect(findingsOf(report, 'erden/unused-prefix')).toEqual([
            ['ontology.ttl', 5, 'Prefix "dcterms:" is declared but never used'],
        ]);
    });
});

describe('erden/missing-license and erden/missing-notice', () => {
    it('warns about each missing file and accepts the usual spellings', () => {
        const none = lintTestProject({
            sources: { 'ontology.ttl': CLEAN },
            files: ['erden.config.json', 'ontology.ttl'],
        });
        expect(none.outcome).toBe('passed');
        expect(none.findings.map((finding) => [finding.rule, finding.file, finding.message])).toEqual([
            ['erden/missing-license', null, 'The project has no LICENSE file at its root'],
            ['erden/missing-notice', null, 'The project has no NOTICE file at its root'],
        ]);
        for (const files of [
            ['LICENSE', 'NOTICE'],
            ['LICENSE.md', 'NOTICE.md'],
            ['LICENCE.txt', 'notice.txt'],
            ['COPYING', 'NOTICE'],
            ['LICENSES/CC-BY-4.0.txt', 'NOTICE'],
        ]) {
            expect(lintTestProject({ sources: { 'ontology.ttl': CLEAN }, files }).findings, files.join()).toEqual([]);
        }
        const nested = lintTestProject({ sources: { 'ontology.ttl': CLEAN }, files: ['docs/LICENSE', 'docs/NOTICE'] });
        expect(nested.findings).toHaveLength(2);
    });
});
