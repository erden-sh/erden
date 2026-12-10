// Dependency cone for an edited project. Content hashes only detect that a file
// changed. Reuse is decided from the added and removed triples.
//
// The reasoner does not accept retract/derive calls, and a SHACL answer is one
// report for every shape. When the cone is empty the entailments and validations
// are unaffected, but the check report still names file digests, so the daemon
// still runs a full check. When the cone is non-empty or doubtful, it also runs
// a full check. This module records the cone; it never returns a stored report.

import { existsSync, readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

const RDF_TYPE = 'http://www.w3.org/1999/02/22-rdf-syntax-ns#type';
const SH_NODE_SHAPE = 'http://www.w3.org/ns/shacl#NodeShape';
const SH_TARGET_CLASS = 'http://www.w3.org/ns/shacl#targetClass';
const SH_PROPERTY = 'http://www.w3.org/ns/shacl#property';
const SH_PATH = 'http://www.w3.org/ns/shacl#path';
const SH_TARGET_NODE = 'http://www.w3.org/ns/shacl#targetNode';
const SH_TARGET_SUBJECTS = 'http://www.w3.org/ns/shacl#targetSubjectsOf';
const SH_TARGET_OBJECTS = 'http://www.w3.org/ns/shacl#targetObjectsOf';
const SH_TARGET = 'http://www.w3.org/ns/shacl#target';
const SH_SPARQL = 'http://www.w3.org/ns/shacl#sparql';
const RDFS_SUBCLASS = 'http://www.w3.org/2000/01/rdf-schema#subClassOf';
const OWL_EQUIVALENT = 'http://www.w3.org/2002/07/owl#equivalentClass';
const OWL_DISJOINT = 'http://www.w3.org/2002/07/owl#disjointWith';

const SCHEMA_PREDICATES = new Set([RDFS_SUBCLASS, OWL_EQUIVALENT, OWL_DISJOINT]);

const repo = fileURLToPath(new URL('../../..', import.meta.url));
const n3 = createRequire(join(repo, 'packages/ontology/package.json'))('n3');

/** @type {Map<string, Snapshot>} */
const snapshots = new Map();

/**
 * @param {string} projectRoot
 */
export function observeEdit(projectRoot) {
    const project = readProject(projectRoot);
    if (project === null) {
        return doubtful('the manifest is not erden.config.json, so file provenance is unknown');
    }
    const parsed = parseListed(projectRoot, project.ontology, project.base);
    const shapes = parseShapes(projectRoot, project.shapes, project.base);
    const previous = snapshots.get(projectRoot);
    snapshots.set(projectRoot, { ontology: parsed.files, shapes });
    if (parsed.blanks) {
        return doubtful('an ontology file uses blank nodes; their labels are not stable across parses');
    }
    if (previous === undefined) {
        return {
            doubtful: false,
            reason: null,
            baseline: true,
            added: 0,
            removed: 0,
            shapes: shapes.shapes.map((shape) => ({
                id: shape.id,
                affected: false,
                doubtful: shape.doubtful,
            })),
            affectedShapes: [],
            entailments: 'baseline',
        };
    }
    const delta = diffMaps(previous.ontology, parsed.files);
    const shapeFileChanged = !sameKeys(previous.shapes.text, shapes.text);
    if (shapes.doubtful || shapeFileChanged) {
        return {
            doubtful: true,
            reason: shapeFileChanged
                ? 'a shapes file changed; shape identity is not carried across edits'
                : 'a shape uses a target or path this cone does not track',
            baseline: false,
            added: delta.added.length,
            removed: delta.removed.length,
            shapes: shapes.shapes.map((shape) => ({ id: shape.id, affected: true, doubtful: true })),
            affectedShapes: shapes.shapes.map((shape) => shape.id),
            entailments: delta.added.length + delta.removed.length === 0 ? 'unchanged' : 'doubtful',
        };
    }
    const schemaChange = [...delta.added, ...delta.removed].some((triple) => SCHEMA_PREDICATES.has(triple.predicate));
    const affected = [];
    for (const shape of shapes.shapes) {
        const hit = schemaChange || shapeTouches(shape, delta);
        if (hit) {
            affected.push(shape.id);
        }
    }
    const tripleDelta = delta.added.length + delta.removed.length > 0;
    return {
        doubtful: schemaChange,
        reason: schemaChange ? 'a schema triple changed; focus nodes can move through entailment' : null,
        baseline: false,
        added: delta.added.length,
        removed: delta.removed.length,
        shapes: shapes.shapes.map((shape) => ({
            id: shape.id,
            affected: affected.includes(shape.id),
            doubtful: false,
        })),
        affectedShapes: affected,
        entailments: tripleDelta ? 'doubtful' : 'unchanged',
    };
}

export function resetEditSnapshots() {
    snapshots.clear();
}

function doubtful(reason) {
    return {
        doubtful: true,
        reason,
        baseline: false,
        added: 0,
        removed: 0,
        shapes: [],
        affectedShapes: [],
        entailments: 'doubtful',
    };
}

function readProject(projectRoot) {
    const manifestPath = join(projectRoot, 'erden.config.json');
    if (!existsSync(manifestPath)) {
        return null;
    }
    const manifest = JSON.parse(readFileSync(manifestPath, 'utf8'));
    const ontology = manifest.sources?.ontology;
    const shapes = manifest.sources?.shapes;
    if (!Array.isArray(ontology) || !Array.isArray(shapes)) {
        return null;
    }
    return {
        base: typeof manifest.canonicalIri === 'string' ? manifest.canonicalIri : undefined,
        ontology,
        shapes,
    };
}

function parseListed(projectRoot, relativePaths, baseIri) {
    /** @type {Map<string, Map<string, Triple>>} */
    const files = new Map();
    let blanks = false;
    for (const relativePath of relativePaths) {
        const text = readFileSync(join(projectRoot, relativePath), 'utf8');
        const parsed = triplesOf(text, baseIri);
        blanks = blanks || parsed.blanks;
        files.set(relativePath, parsed.triples);
    }
    return { files, blanks };
}

function parseShapes(projectRoot, relativePaths, baseIri) {
    /** @type {Map<string, string>} */
    const text = new Map();
    const quads = [];
    let doubtfulShapes = false;
    for (const relativePath of relativePaths) {
        const source = readFileSync(join(projectRoot, relativePath), 'utf8');
        text.set(relativePath, source);
        quads.push(...new n3.Parser({ format: 'text/turtle', baseIRI: baseIri }).parse(source));
    }
    const shapes = [];
    for (const quad of quads) {
        if (quad.predicate.value !== RDF_TYPE || quad.object.value !== SH_NODE_SHAPE) {
            continue;
        }
        const id = termKey(quad.subject);
        const targets = quads
            .filter((item) => item.subject.equals(quad.subject) && item.predicate.value === SH_TARGET_CLASS)
            .map((item) => item.object.value);
        const extraTarget = quads.some(
            (item) =>
                item.subject.equals(quad.subject) &&
                (item.predicate.value === SH_TARGET_NODE ||
                    item.predicate.value === SH_TARGET_SUBJECTS ||
                    item.predicate.value === SH_TARGET_OBJECTS ||
                    item.predicate.value === SH_TARGET ||
                    item.predicate.value === SH_SPARQL),
        );
        const paths = [];
        let complexPath = false;
        for (const property of quads.filter(
            (item) => item.subject.equals(quad.subject) && item.predicate.value === SH_PROPERTY,
        )) {
            const pathQuad = quads.find(
                (item) => item.subject.equals(property.object) && item.predicate.value === SH_PATH,
            );
            if (pathQuad === undefined || pathQuad.object.termType !== 'NamedNode') {
                complexPath = true;
                continue;
            }
            paths.push(pathQuad.object.value);
        }
        if (extraTarget || complexPath || targets.length === 0) {
            doubtfulShapes = true;
        }
        shapes.push({
            id,
            targets,
            paths,
            doubtful: extraTarget || complexPath || targets.length === 0,
        });
    }
    if (shapes.length === 0) {
        doubtfulShapes = true;
    }
    return { text, shapes, doubtful: doubtfulShapes };
}

function triplesOf(text, baseIri) {
    /** @type {Map<string, Triple>} */
    const triples = new Map();
    let blanks = false;
    for (const quad of new n3.Parser({ format: 'text/turtle', baseIRI: baseIri }).parse(text)) {
        if (quad.graph.termType !== 'DefaultGraph') {
            continue;
        }
        if (
            quad.subject.termType === 'BlankNode' ||
            quad.predicate.termType === 'BlankNode' ||
            quad.object.termType === 'BlankNode'
        ) {
            blanks = true;
        }
        const triple = {
            subject: termKey(quad.subject),
            predicate: quad.predicate.value,
            object: termKey(quad.object),
        };
        triples.set(`${triple.subject}\n${triple.predicate}\n${triple.object}`, triple);
    }
    return { triples, blanks };
}

function termKey(term) {
    if (term.termType === 'NamedNode') {
        return `I ${term.value}`;
    }
    if (term.termType === 'BlankNode') {
        return `B ${term.value}`;
    }
    if (term.termType === 'Literal') {
        return `L ${term.value}\n${term.language}\n${term.datatype?.value ?? ''}`;
    }
    return `O ${term.value}`;
}

function diffMaps(before, after) {
    const added = [];
    const removed = [];
    const files = new Set([...before.keys(), ...after.keys()]);
    for (const file of files) {
        const left = before.get(file) ?? new Map();
        const right = after.get(file) ?? new Map();
        for (const [key, triple] of right) {
            if (!left.has(key)) {
                added.push(triple);
            }
        }
        for (const [key, triple] of left) {
            if (!right.has(key)) {
                removed.push(triple);
            }
        }
    }
    return { added, removed };
}

function shapeTouches(shape, delta) {
    const triples = [...delta.added, ...delta.removed];
    for (const triple of triples) {
        const objectIri = triple.object.startsWith('I ') ? triple.object.slice(2) : '';
        if (triple.predicate === RDF_TYPE && shape.targets.includes(objectIri)) {
            return true;
        }
        if (shape.paths.includes(triple.predicate)) {
            return true;
        }
    }
    return false;
}

function sameKeys(left, right) {
    if (left.size !== right.size) {
        return false;
    }
    for (const [key, value] of left) {
        if (right.get(key) !== value) {
            return false;
        }
    }
    return true;
}
