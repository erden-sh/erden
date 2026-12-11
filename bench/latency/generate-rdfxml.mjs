#!/usr/bin/env node
// The same generated graph as Turtle or RDF/XML. RDF/XML is what redistributed OWL often ships.
// The documents are synthetic, so no upstream license is involved. Comments and attribute order
// are the tier-2 probes: they must not change the triple set.

import { createHash } from 'node:crypto';
import { mkdirSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';

const IRI = 'https://example.invalid/erden/latency-gate/rdfxml';
const PREFIX = `${IRI}#`;
const ALIAS = '@example/latency-gate-rdfxml';
const FILES = 8;
const PER = 40;
const INDIVIDUALS = 32;
const OWL = 'http://www.w3.org/2002/07/owl#';
const RDFS = 'http://www.w3.org/2000/01/rdf-schema#';
const RDF = 'http://www.w3.org/1999/02/22-rdf-syntax-ns#';
const XSD = 'http://www.w3.org/2001/XMLSchema#';

function sha256(text) {
    return createHash('sha256').update(text).digest('hex');
}

function buildTriples() {
    const triples = [];
    function add(subject, predicate, object, literal) {
        triples.push({ subject, predicate, object, literal: literal === true });
    }
    add(IRI, `${RDF}type`, `${OWL}Ontology`, false);
    add(`${PREFIX}Entity`, `${RDF}type`, `${OWL}Class`, false);
    add(`${PREFIX}Item`, `${RDF}type`, `${OWL}Class`, false);
    add(`${PREFIX}Item`, `${RDFS}subClassOf`, `${PREFIX}Entity`, false);
    add(`${PREFIX}label`, `${RDF}type`, `${OWL}DatatypeProperty`, false);
    add(`${PREFIX}label`, `${RDFS}domain`, `${PREFIX}Item`, false);
    add(`${PREFIX}label`, `${RDFS}range`, `${XSD}string`, false);
    add(`${PREFIX}link`, `${RDF}type`, `${OWL}ObjectProperty`, false);
    add(`${PREFIX}link`, `${RDFS}domain`, `${PREFIX}Item`, false);
    add(`${PREFIX}link`, `${RDFS}range`, `${PREFIX}Item`, false);
    const classes = FILES * PER;
    for (let index = 0; index < classes; index += 1) {
        const subject = `${PREFIX}C${String(index).padStart(4, '0')}`;
        add(subject, `${RDF}type`, `${OWL}Class`, false);
        add(subject, `${RDFS}subClassOf`, `${PREFIX}Entity`, false);
    }
    for (let index = 0; index < INDIVIDUALS; index += 1) {
        const subject = `${PREFIX}n${String(index).padStart(4, '0')}`;
        const type = `${PREFIX}C${String(index % classes).padStart(4, '0')}`;
        const next = `${PREFIX}n${String((index + 1) % INDIVIDUALS).padStart(4, '0')}`;
        add(subject, `${RDF}type`, `${PREFIX}Item`, false);
        add(subject, `${RDF}type`, type, false);
        add(subject, `${PREFIX}label`, `item-${String(index)}`, true);
        add(subject, `${PREFIX}link`, next, false);
    }
    return triples;
}

function qname(iri) {
    if (iri.startsWith(PREFIX)) {
        return `g:${iri.slice(PREFIX.length)}`;
    }
    if (iri.startsWith(OWL)) {
        return `owl:${iri.slice(OWL.length)}`;
    }
    if (iri.startsWith(RDFS)) {
        return `rdfs:${iri.slice(RDFS.length)}`;
    }
    if (iri.startsWith(RDF)) {
        return `rdf:${iri.slice(RDF.length)}`;
    }
    if (iri.startsWith(XSD)) {
        return `xsd:${iri.slice(XSD.length)}`;
    }
    return null;
}

function writeTurtle(dir, triples) {
    const bySubject = new Map();
    for (const triple of triples) {
        const list = bySubject.get(triple.subject) ?? [];
        list.push(triple);
        bySubject.set(triple.subject, list);
    }
    const subjects = [...bySubject.keys()];
    const chunks = Array.from({ length: FILES }, () => []);
    for (let index = 0; index < subjects.length; index += 1) {
        const slot = subjects[index].endsWith('#n0000') ? 0 : index % FILES;
        chunks[slot].push(subjects[index]);
    }
    const names = [];
    mkdirSync(join(dir, 'ontology'), { recursive: true });
    const preamble = `@prefix g: <${PREFIX}> .
@prefix owl: <${OWL}> .
@prefix rdfs: <${RDFS}> .
@prefix rdf: <${RDF}> .
@prefix xsd: <${XSD}> .

`;
    for (let file = 0; file < FILES; file += 1) {
        const name = `ontology/part-${String(file).padStart(2, '0')}.ttl`;
        names.push(name);
        let body = preamble;
        for (const subject of chunks[file]) {
            const term = qname(subject) ?? `<${subject}>`;
            const lines = bySubject.get(subject) ?? [];
            const parts = lines.map((triple) => {
                const predicate = qname(triple.predicate) ?? `<${triple.predicate}>`;
                const object = triple.literal
                    ? JSON.stringify(triple.object)
                    : (qname(triple.object) ?? `<${triple.object}>`);
                return `${predicate} ${object}`;
            });
            body += `${term} ${parts.join(' ;\n    ')} .\n`;
        }
        writeFileSync(join(dir, name), body);
    }
    return names;
}

function writeRdf(dir, triples) {
    const bySubject = new Map();
    for (const triple of triples) {
        const list = bySubject.get(triple.subject) ?? [];
        list.push(triple);
        bySubject.set(triple.subject, list);
    }
    const subjects = [...bySubject.keys()];
    const chunks = Array.from({ length: FILES }, () => []);
    for (let index = 0; index < subjects.length; index += 1) {
        const slot = subjects[index].endsWith('#n0000') ? 0 : index % FILES;
        chunks[slot].push(subjects[index]);
    }
    const names = [];
    mkdirSync(join(dir, 'ontology'), { recursive: true });
    const open = `<?xml version="1.0" encoding="UTF-8"?>
<rdf:RDF xmlns:rdf="${RDF}" xmlns:owl="${OWL}" xmlns:rdfs="${RDFS}" xmlns:xsd="${XSD}" xmlns:g="${PREFIX}">
`;
    const close = `</rdf:RDF>
`;
    for (let file = 0; file < FILES; file += 1) {
        const name = `ontology/part-${String(file).padStart(2, '0')}.rdf`;
        names.push(name);
        let body = open;
        for (const subject of chunks[file]) {
            const list = bySubject.get(subject) ?? [];
            const label = list.find((triple) => triple.literal && triple.predicate === `${PREFIX}label`);
            const rest = list.filter((triple) => triple !== label);
            const labelAttr = label === undefined ? '' : ` g:label=${JSON.stringify(label.object)}`;
            // The first individual keeps rdf:about before g:label so the harness can swap them.
            const attrs =
                subject.endsWith('#n0000') && label !== undefined
                    ? `rdf:about=${JSON.stringify(subject)}${labelAttr}`
                    : `rdf:about=${JSON.stringify(subject)}${labelAttr}`;
            body += `  <rdf:Description ${attrs}>\n`;
            for (const triple of rest) {
                const predicate = qname(triple.predicate);
                if (predicate === null) {
                    continue;
                }
                if (triple.literal) {
                    body += `    <${predicate}>${triple.object}</${predicate}>\n`;
                } else {
                    body += `    <${predicate} rdf:resource=${JSON.stringify(triple.object)}/>\n`;
                }
            }
            body += `  </rdf:Description>\n`;
        }
        body += close;
        writeFileSync(join(dir, name), body);
    }
    return names;
}

function writeShapes(dir) {
    mkdirSync(join(dir, 'shapes'), { recursive: true });
    const body = `@prefix g: <${PREFIX}> .
@prefix sh: <http://www.w3.org/ns/shacl#> .
@prefix xsd: <http://www.w3.org/2001/XMLSchema#> .

g:Shape a sh:NodeShape ;
    sh:targetClass g:Item ;
    sh:property [
        sh:path g:label ;
        sh:datatype xsd:string ;
        sh:minCount 1 ;
        sh:maxCount 1 ;
        sh:message "needs a label"
    ] .
`;
    writeFileSync(join(dir, 'shapes', 'item.ttl'), body);
    return ['shapes/item.ttl'];
}

function writeProject(dir, format) {
    const triples = buildTriples();
    const ontology = format === 'rdf' ? writeRdf(dir, triples) : writeTurtle(dir, triples);
    const shapes = writeShapes(dir);
    const question = `# @ask     Which items does this graph assert?
# @expect  rows == ${String(INDIVIDUALS)}
# @from    ontology asserts each item.
# @regime  asserted
SELECT ?item WHERE {
  ?item a <${PREFIX}Item>
}
`;
    writeFileSync(join(dir, 'question.rq'), question);
    const manifest = {
        schemaVersion: 1,
        canonicalIri: IRI,
        alias: ALIAS,
        ownedIriPrefixes: [PREFIX],
        title: `Latency gate, ${format} graph`,
        description: 'Same synthetic graph in Turtle or RDF/XML.',
        sources: {
            ontology,
            shapes,
            competencyQuestions: ['question.rq'],
        },
    };
    writeFileSync(join(dir, 'erden.config.json'), `${JSON.stringify(manifest, null, 4)}\n`);
    const projection = `{"canonicalIri":${JSON.stringify(IRI)},"alias":${JSON.stringify(ALIAS)},"registryOrigin":null,"dependencies":[]}\n`;
    const lock = `lockfileVersion: 1
registryOrigin: null
manifestDependencySha256: "${sha256(projection)}"
root:
  canonicalIri: "${IRI}"
  alias: "${ALIAS}"
directDependencies: []
aliasMappings: []
packages: []
toolchain:
  validator:
    version: "1.0.0"
    sha256: "6b7bf9de052e8bef68025cc0c6102bb5b4bc04dad929d4278aa1d96ee2584519"
  reasoner:
    version: "0.3.0+purrdf.0.12.0.dfb1df7"
    sha256: "fc444990f8c8c180df359a6beca8811fa3f4f2382f590fcb2f2a56957c19529c"
counts:
  directDependencies: 0
  aliasMappings: 0
  packages: 0
  edges: 0
`;
    writeFileSync(join(dir, 'erden.lock'), lock);
    return {
        iri: IRI,
        format,
        triples: triples.length,
        classes: FILES * PER,
        individuals: INDIVIDUALS,
        ontologyFiles: ontology.length,
        shapes: 1,
    };
}

const dir = process.argv[2];
const format = process.argv[3];
if (dir === undefined || (format !== 'ttl' && format !== 'rdf')) {
    process.stderr.write('usage: generate-rdfxml.mjs <directory> ttl|rdf\n');
    process.exit(2);
}
process.stdout.write(`${JSON.stringify(writeProject(dir, format))}\n`);
