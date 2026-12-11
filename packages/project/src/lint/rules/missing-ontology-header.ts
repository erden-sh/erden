import { defineLintRule } from '../model.js';

export const missingOntologyHeader = defineLintRule({
    meta: {
        name: 'erden/missing-ontology-header',
        defaultSeverity: 'warn',
        summary: 'A source declares the project as an owl:Ontology.',
        fix: 'source',
        needsDependencies: false,
    },
    check: (input, facts) =>
        facts.ontologies.length > 0 || input.sources.length === 0
            ? []
            : [
                  {
                      message: 'No source declares an owl:Ontology',
                      file: input.sources[0]?.file ?? null,
                      line: null,
                      column: null,
                      hint: `Add "<${input.manifest.canonicalIri}> a owl:Ontology ." to a source, so a tool that reads the file alone knows which ontology it is and other ontologies can import it.`,
                  },
              ],
});
