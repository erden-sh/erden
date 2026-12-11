import { defineLintRule, type LintRuleFinding } from '../model.js';

/** Prefix labels with one conventional namespace; a different binding is almost always a typo. */
const WELL_KNOWN: Readonly<Record<string, ReadonlyArray<string>>> = Object.freeze({
    rdf: ['http://www.w3.org/1999/02/22-rdf-syntax-ns#'],
    rdfs: ['http://www.w3.org/2000/01/rdf-schema#'],
    owl: ['http://www.w3.org/2002/07/owl#'],
    xsd: ['http://www.w3.org/2001/XMLSchema#'],
    skos: ['http://www.w3.org/2004/02/skos/core#'],
    sh: ['http://www.w3.org/ns/shacl#'],
    prov: ['http://www.w3.org/ns/prov#'],
    dcterms: ['http://purl.org/dc/terms/'],
    foaf: ['http://xmlns.com/foaf/0.1/'],
});
/** Labels a serializer generates per file, and the default prefix, differ between files by design. */
const PER_FILE_LABEL = /^(?:|ns\d+|default\d*|base)$/u;

export const prefixNamespaceMismatch = defineLintRule({
    meta: {
        name: 'erden/prefix-namespace-mismatch',
        defaultSeverity: 'warn',
        summary: 'A well-known prefix has its usual namespace, and one label means one namespace across the project.',
        fix: 'source',
        needsDependencies: false,
    },
    check: (input) => {
        const findings: LintRuleFinding[] = [];
        const first = new Map<string, { readonly namespace: string; readonly file: string }>();
        for (const source of input.sources) {
            for (const declaration of source.prefixes?.declarations ?? []) {
                const usual = Object.hasOwn(WELL_KNOWN, declaration.label) ? WELL_KNOWN[declaration.label] : undefined;
                if (usual !== undefined && !usual.includes(declaration.namespace)) {
                    findings.push({
                        message: `Prefix "${declaration.label}:" is bound to <${declaration.namespace}>, not its usual namespace <${usual[0] as string}>`,
                        file: source.file,
                        line: declaration.line,
                        column: 1,
                        hint: `Bind "${declaration.label}:" to <${usual[0] as string}>, or use another label for <${declaration.namespace}>.`,
                        data: { prefix: declaration.label, namespace: declaration.namespace },
                    });
                    continue;
                }
                if (PER_FILE_LABEL.test(declaration.label)) {
                    continue;
                }
                const known = first.get(declaration.label);
                if (known === undefined) {
                    first.set(declaration.label, { namespace: declaration.namespace, file: source.file });
                } else if (known.namespace !== declaration.namespace && known.file !== source.file) {
                    findings.push({
                        message: `Prefix "${declaration.label}:" is bound to <${declaration.namespace}> here and to <${known.namespace}> in ${known.file}`,
                        file: source.file,
                        line: declaration.line,
                        column: 1,
                        hint: 'Use one label per namespace across the project, so a name reads the same in every file.',
                        data: { prefix: declaration.label, namespace: declaration.namespace },
                    });
                }
            }
        }
        return findings;
    },
});
