#!/usr/bin/env node
// Deterministic multi-layer project. Erden does not fetch owl:imports; check loads installed,
// locked dependency layers. This generator materializes those layers as directories inside the
// project (vendor, then domain) and names them in erden.lock under `localLayers`. The app
// ontology is the manifest's own source list. Nothing here is committed as data.

import { createHash } from 'node:crypto';
import { mkdirSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';

const IRI = 'https://example.invalid/erden/latency-gate/layers';
const PREFIX = `${IRI}#`;
const ALIAS = '@example/latency-gate-layers';

const VENDOR_FILES = 8;
const VENDOR_PER = 32;
const DOMAIN_FILES = 4;
const DOMAIN_PER = 16;
const INDIVIDUALS = 64;

function sha256(text) {
    return createHash('sha256').update(text).digest('hex');
}

function header() {
    return `@prefix g: <${PREFIX}> .
@prefix owl: <http://www.w3.org/2002/07/owl#> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
@prefix xsd: <http://www.w3.org/2001/XMLSchema#> .

`;
}

function writeVendor(dir) {
    const names = [];
    mkdirSync(join(dir, 'vendor'), { recursive: true });
    for (let file = 0; file < VENDOR_FILES; file += 1) {
        const name = `part-${String(file).padStart(2, '0')}.ttl`;
        names.push(`vendor/${name}`);
        let body = header();
        if (file === 0) {
            body += `<${IRI}> a owl:Ontology .
g:Standard a owl:Class .
g:Marker a owl:Class .
g:Item a owl:Class ;
    rdfs:subClassOf g:Standard .
g:label a owl:DatatypeProperty ;
    rdfs:domain g:Item ;
    rdfs:range xsd:string .
g:link a owl:ObjectProperty ;
    rdfs:domain g:Item ;
    rdfs:range g:Item .
`;
        }
        for (let offset = 0; offset < VENDOR_PER; offset += 1) {
            const index = file * VENDOR_PER + offset;
            const parent = index === 0 ? 'Standard' : 'Item';
            body += `g:V${String(index).padStart(4, '0')} a owl:Class ;\n    rdfs:subClassOf g:${parent} .\n`;
        }
        writeFileSync(join(dir, 'vendor', name), body);
    }
    return names;
}

function writeDomain(dir) {
    mkdirSync(join(dir, 'domain'), { recursive: true });
    const names = [];
    const vendorClasses = VENDOR_FILES * VENDOR_PER;
    for (let file = 0; file < DOMAIN_FILES; file += 1) {
        const name = `part-${String(file).padStart(2, '0')}.ttl`;
        names.push(`domain/${name}`);
        let body = header();
        for (let offset = 0; offset < DOMAIN_PER; offset += 1) {
            const index = file * DOMAIN_PER + offset;
            const parent = `V${String(index % vendorClasses).padStart(4, '0')}`;
            body += `g:D${String(index).padStart(4, '0')} a owl:Class ;\n    rdfs:subClassOf g:${parent} .\n`;
        }
        writeFileSync(join(dir, 'domain', name), body);
    }
    return names;
}

function writeApp(dir) {
    mkdirSync(join(dir, 'ontology'), { recursive: true });
    const domainClasses = DOMAIN_FILES * DOMAIN_PER;
    let body = header();
    for (let index = 0; index < INDIVIDUALS; index += 1) {
        const type = `D${String(index % domainClasses).padStart(4, '0')}`;
        const next = (index + 1) % INDIVIDUALS;
        body += `g:n${String(index).padStart(4, '0')} a g:Item, g:${type} ;\n`;
        body += `    g:label "item-${String(index)}" ;\n`;
        body += `    g:link g:n${String(next).padStart(4, '0')} .\n`;
    }
    writeFileSync(join(dir, 'ontology', 'app.ttl'), body);
    return ['ontology/app.ttl'];
}

function writeShapes(dir) {
    mkdirSync(join(dir, 'shapes'), { recursive: true });
    const headerText = `@prefix g: <${PREFIX}> .
@prefix sh: <http://www.w3.org/ns/shacl#> .
@prefix xsd: <http://www.w3.org/2001/XMLSchema#> .

`;
    let body = headerText;
    for (let index = 0; index < 8; index += 1) {
        body += `g:Shape${String(index)} a sh:NodeShape ;
    sh:targetClass g:D${String(index).padStart(4, '0')} ;
    sh:property [
        sh:path g:label ;
        sh:datatype xsd:string ;
        sh:minCount 1 ;
        sh:maxCount 1 ;
        sh:message "needs a label"
    ] .
`;
    }
    writeFileSync(join(dir, 'shapes', 'app.ttl'), body);
    return ['shapes/app.ttl'];
}

function writeProject(dir) {
    const vendor = writeVendor(dir);
    const domain = writeDomain(dir);
    const ontology = writeApp(dir);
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
        title: 'Latency gate, layered graph',
        description: 'Vendored standard, domain layer, app layer. localLayers names the installed layers.',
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
localLayers:
  - dir: vendor
  - dir: domain
`;
    writeFileSync(join(dir, 'erden.lock'), lock);
    return {
        iri: IRI,
        vendorFiles: vendor.length,
        domainFiles: domain.length,
        vendorClasses: VENDOR_FILES * VENDOR_PER,
        domainClasses: DOMAIN_FILES * DOMAIN_PER,
        individuals: INDIVIDUALS,
        shapes: 8,
    };
}

const dir = process.argv[2];
if (dir === undefined || dir.trim() === '') {
    process.stderr.write('usage: generate-layers.mjs <directory>\n');
    process.exit(2);
}
process.stdout.write(`${JSON.stringify(writeProject(dir))}\n`);
