import { compareText, located, OWL_VERSION_INFO } from '../facts.js';
import { defineLintRule, type LintRuleFinding, type LintStatement } from '../model.js';

const EXACT_VERSION = /^\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?$/u;

/** A version without its SemVer build metadata: `3.0.1+erden.1` is checked as `3.0.1`, since build metadata never orders versions. */
function withoutBuildMetadata(version: string): string {
    const plus = version.indexOf('+');
    return plus === -1 ? version : version.slice(0, plus);
}

function versionToken(value: string): string | null {
    const token = value.trim().replace(/^v/iu, '');
    return EXACT_VERSION.test(token) ? withoutBuildMetadata(token) : null;
}

/** The version a version IRI names: its last path or fragment segment, when that is an exact version. */
function versionOfIri(iri: string): string | null {
    const segments = iri.split(/[/#]/u).filter((segment) => segment !== '');
    return versionToken(segments.at(-1) ?? '');
}

/**
 * The versions an ontology states about itself agree with each other and with the version being released. Only
 * exact versions (`1.2.3`) are compared, so an upstream's dated version IRI is never a finding.
 */
export const versionIriMismatch = defineLintRule({
    meta: {
        name: 'erden/version-iri-mismatch',
        defaultSeverity: 'warn',
        summary: 'owl:versionIRI and owl:versionInfo agree with each other and with the version being released.',
        fix: 'source',
        needsDependencies: false,
    },
    check: (input, facts) => {
        const findings: LintRuleFinding[] = [];
        const byOntology = new Map<string, LintStatement[]>();
        for (const statement of facts.versionIris) {
            const list = byOntology.get(statement.quad.subject.value) ?? [];
            list.push(statement);
            byOntology.set(statement.quad.subject.value, list);
        }
        for (const [ontology, statements] of [...byOntology.entries()].sort(([left], [right]) =>
            compareText(left, right),
        )) {
            const distinct = [...new Set(statements.map((item) => item.quad.object.value))];
            if (distinct.length > 1) {
                findings.push({
                    message: `<${ontology}> has ${String(distinct.length)} different owl:versionIRI values (<${distinct.slice(0, 2).join('>, <')}>)`,
                    ...located(statements[0] as LintStatement),
                    hint: 'Keep one owl:versionIRI per ontology.',
                    data: { ontology },
                });
            }
        }
        const canonicalIri = input.manifest.canonicalIri;
        const versionIri = (byOntology.get(canonicalIri) ?? []).find(
            (item) => versionOfIri(item.quad.object.value) !== null,
        );
        const iriVersion = versionIri === undefined ? null : versionOfIri(versionIri.quad.object.value);
        let versionInfo: LintStatement | undefined;
        for (const source of input.sources) {
            versionInfo ??= source.quads
                .filter(
                    (quad) =>
                        quad.predicate.value === OWL_VERSION_INFO &&
                        quad.subject.value === canonicalIri &&
                        quad.object.termType === 'Literal' &&
                        versionToken(quad.object.value) !== null,
                )
                .map((quad) => ({ source, quad }))[0];
        }
        const infoVersion = versionInfo === undefined ? null : versionToken(versionInfo.quad.object.value);
        const release = input.releaseVersion === null ? null : withoutBuildMetadata(input.releaseVersion);
        if (release !== null) {
            if (versionIri !== undefined && iriVersion !== release) {
                findings.push({
                    message: `owl:versionIRI <${versionIri.quad.object.value}> names version ${String(iriVersion)}, but this release is ${release}`,
                    ...located(versionIri),
                    hint: `Update owl:versionIRI to name ${release} before releasing, or release ${String(iriVersion)}.`,
                    data: { stated: String(iriVersion), release },
                });
            }
            if (versionInfo !== undefined && infoVersion !== release) {
                findings.push({
                    message: `owl:versionInfo "${versionInfo.quad.object.value}" is not the version being released, ${release}`,
                    ...located(versionInfo),
                    hint: `Update owl:versionInfo to ${release} before releasing, or release ${String(infoVersion)}.`,
                    data: { stated: String(infoVersion), release },
                });
            }
        } else if (versionIri !== undefined && versionInfo !== undefined && iriVersion !== infoVersion) {
            findings.push({
                message: `owl:versionIRI <${versionIri.quad.object.value}> names version ${String(iriVersion)}, but owl:versionInfo says "${versionInfo.quad.object.value}"`,
                ...located(versionInfo),
                hint: 'Make owl:versionIRI and owl:versionInfo name the same version.',
                data: { versionIri: String(iriVersion), versionInfo: String(infoVersion) },
            });
        }
        return findings;
    },
});
