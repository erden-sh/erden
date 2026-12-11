#!/usr/bin/env node
// Deterministic scale project for the latency harness. Writes Turtle into a directory.
// Nothing here is committed as data: the harness generates a fresh copy per run.

import { createHash } from 'node:crypto';
import { mkdirSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';

const IRI = 'https://example.invalid/erden/latency-gate/scale';
const PREFIX = `${IRI}#`;
const ALIAS = '@example/latency-gate-scale';

const ONTOLOGY_FILES = 32;
const CLASSES_PER_FILE = 48;
const CHAINS = 8;
const CHAIN_LENGTH = 6;
const INDIVIDUALS = 128;
const SHAPE_FILES = 8;
const SHAPES_PER_FILE = 5;

const CLASSES = ONTOLOGY_FILES * CLASSES_PER_FILE;

function sha256(text) {
    return createHash('sha256').update(text).digest('hex');
}

function className(index) {
    return `C${String(index).padStart(4, '0')}`;
}

function writeOntology(dir) {
    const names = [];
    const header = `@prefix g: <${PREFIX}> .
@prefix owl: <http://www.w3.org/2002/07/owl#> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
@prefix xsd: <http://www.w3.org/2001/XMLSchema#> .

`;
    for (let file = 0; file < ONTOLOGY_FILES; file += 1) {
        const name = `ontology/part-${String(file).padStart(2, '0')}.ttl`;
        names.push(name);
        let body = header;
        if (file === 0) {
            body += `<${IRI}> a owl:Ontology .
g:Entity a owl:Class .
g:Item a owl:Class ;
    rdfs:subClassOf g:Entity .
g:label a owl:DatatypeProperty ;
    rdfs:domain g:Entity ;
    rdfs:range xsd:string .
g:link a owl:ObjectProperty ;
    rdfs:domain g:Entity ;
    rdfs:range g:Entity .
`;
        }
        const start = file * CLASSES_PER_FILE;
        for (let offset = 0; offset < CLASSES_PER_FILE; offset += 1) {
            const index = start + offset;
            const name = className(index);
            // Direct subclasses of Entity. A long chain would infer a quadratic subclass
            // closure; depth lives in the short K chains below.
            body += `g:${name} a owl:Class ;\n    rdfs:subClassOf g:Entity .\n`;
        }
        if (file < CHAINS) {
            let parent = 'Item';
            for (let step = 0; step < CHAIN_LENGTH; step += 1) {
                const chain = `K${String(file).padStart(2, '0')}${String(step)}`;
                body += `g:${chain} a owl:Class ;\n    rdfs:subClassOf g:${parent} .\n`;
                parent = chain;
            }
        }
        const perFile = Math.floor(INDIVIDUALS / ONTOLOGY_FILES);
        for (let n = 0; n < perFile; n += 1) {
            const id = file * perFile + n;
            const type = className(start + (n % CLASSES_PER_FILE));
            const next = (id + 1) % INDIVIDUALS;
            body += `g:n${String(id).padStart(4, '0')} a g:Item, g:${type} ;\n`;
            body += `    g:label "item-${String(id)}" ;\n`;
            body += `    g:link g:n${String(next).padStart(4, '0')} .\n`;
        }
        mkdirSync(join(dir, 'ontology'), { recursive: true });
        writeFileSync(join(dir, name), body);
    }
    return names;
}

function writeShapes(dir) {
    const names = [];
    const header = `@prefix g: <${PREFIX}> .
@prefix sh: <http://www.w3.org/ns/shacl#> .
@prefix xsd: <http://www.w3.org/2001/XMLSchema#> .

`;
    const total = SHAPE_FILES * SHAPES_PER_FILE;
    for (let file = 0; file < SHAPE_FILES; file += 1) {
        const name = `shapes/part-${String(file).padStart(2, '0')}.ttl`;
        names.push(name);
        let body = header;
        for (let offset = 0; offset < SHAPES_PER_FILE; offset += 1) {
            const index = file * SHAPES_PER_FILE + offset;
            const target = className(Math.floor((index * CLASSES) / total) % CLASSES);
            body += `g:Shape${String(index).padStart(2, '0')} a sh:NodeShape ;
    sh:targetClass g:${target} ;
    sh:property [
        sh:path g:label ;
        sh:datatype xsd:string ;
        sh:minCount 1 ;
        sh:maxCount 1 ;
        sh:message "needs a label"
    ] .
`;
        }
        mkdirSync(join(dir, 'shapes'), { recursive: true });
        writeFileSync(join(dir, name), body);
    }
    return names;
}

function writeProject(dir) {
    const ontology = writeOntology(dir);
    const shapes = writeShapes(dir);
    const individuals = Math.floor(INDIVIDUALS / ONTOLOGY_FILES) * ONTOLOGY_FILES;
    const question = `# @ask     Which items does this graph assert?
# @expect  rows == ${String(individuals)}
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
        title: 'Latency gate, scale graph',
        description: `${String(CLASSES)} classes, ${String(ontology.length)} ontology files, ${String(shapes.length)} shape files.`,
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
        classes: CLASSES,
        ontologyFiles: ontology.length,
        shapeFiles: shapes.length,
        shapes: SHAPE_FILES * SHAPES_PER_FILE,
        individuals,
    };
}

const dir = process.argv[2];
if (dir === undefined || dir.trim() === '') {
    process.stderr.write('usage: generate-scale.mjs <directory>\n');
    process.exit(2);
}
const summary = writeProject(dir);
process.stdout.write(`${JSON.stringify(summary)}\n`);
