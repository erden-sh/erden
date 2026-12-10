// Change detection, cheapest tier first.
//
// Tier 1: a file watcher event, or dev/inode/size/mtime/ctime. Matching metadata
// reads nothing. A stat that moved is a byte hash, and a matching hash still
// does not parse. Unchanged bytes are not a graph.
// Tier 2: only a file whose bytes changed is parsed and RDFC-1.0-canonicalized
// (rdf-canonize, BSD-3-Clause, already in the ontology package). The same
// canonical graph — a comment, whitespace, or triple reorder — reuses the
// stored check. Unchanged files are not canonicalized.
// Tier 3: a non-empty canonical delta is the dependency cone. The reasoner has
// no retract, so a real triple change still runs a full check. A cone this
// module cannot see fails closed the same way.

import { createHash } from 'node:crypto';
import { existsSync, readFileSync, readdirSync, statSync, watch } from 'node:fs';
import { createRequire } from 'node:module';
import { join, relative } from 'node:path';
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
/** @type {Map<string, { dirty: boolean, watcher: import('node:fs').FSWatcher | null }>} */
const signals = new Map();
let canonizeSync;

/**
 * @param {string} projectRoot
 */
export function observeEdit(projectRoot) {
    return classifyChange(projectRoot).report;
}

/**
 * Tier 1, then tier 2, then the cone. `reuse` means the stored check is the answer.
 * @param {string} projectRoot
 */
export function classifyChange(projectRoot) {
    const signal = signalFor(projectRoot);
    const scanned = scan(projectRoot);
    if (scanned.symlink) {
        return finish(projectRoot, null, 'cone', false, false, [], doubtful('the project contains a symlink'));
    }
    const stats = fileStats(scanned.files, projectRoot);
    const previous = snapshots.get(projectRoot);
    const dirty = signal.dirty;
    signal.dirty = false;
    if (
        previous?.cacheable === true &&
        !dirty &&
        !signal.dirty &&
        sameList(previous.paths, stats.paths) &&
        sameStats(previous.stats, stats.ids)
    ) {
        return held(previous, 'metadata', []);
    }
    const readList = filesToRead(previous, stats, dirty || signal.dirty);
    const bytes = new Map(previous?.bytes ?? []);
    for (const path of readList) {
        bytes.set(path, sha256(readFileSync(join(projectRoot, path))));
    }
    if (previous?.cacheable === true && sameMap(previous.bytes, bytes)) {
        previous.stats = stats.ids;
        previous.paths = stats.paths;
        return held(previous, 'bytes', []);
    }
    const changed = changedPaths(previous, bytes);
    const project = readProject(projectRoot);
    if (project === null) {
        return finish(projectRoot, null, 'cone', false, false, [], doubtful('the manifest is not erden.config.json'));
    }
    if (externalPackages(projectRoot, bytes, previous)) {
        return finish(projectRoot, null, 'cone', false, false, [], doubtful('the lock names external packages'));
    }
    const canonicalized = [];
    /** @type {Map<string, string>} */
    const graphs = new Map(previous?.graphs ?? []);
    /** @type {Map<string, Map<string, Triple>>} */
    const ontology = new Map(previous?.ontology ?? []);
    let graphsMatch = previous !== undefined;
    let blanks = false;
    for (const path of changed) {
        if (!isRdf(project, path)) {
            graphsMatch = false;
            continue;
        }
        let text;
        try {
            text = readFileSync(join(projectRoot, path), 'utf8');
        } catch {
            graphsMatch = false;
            graphs.delete(path);
            ontology.delete(path);
            continue;
        }
        const parsed = canonicalizeFile(text, project.base);
        canonicalized.push(path);
        if (parsed === null) {
            graphsMatch = false;
            continue;
        }
        if (project.ontology.includes(path)) {
            blanks = blanks || parsed.blanks;
        }
        if (graphs.get(path) !== parsed.canonical) {
            graphsMatch = false;
            graphs.set(path, parsed.canonical);
            if (project.ontology.includes(path)) {
                ontology.set(path, parsed.triples);
            }
        }
    }
    const next = {
        cacheable: true,
        paths: stats.paths,
        stats: stats.ids,
        bytes,
        graphs,
        ontology,
        shapes: previous?.shapes,
        external: false,
    };
    if (graphsMatch && previous?.shapes !== undefined) {
        snapshots.set(projectRoot, next);
        return held(next, 'graph', canonicalized);
    }
    const shapes = shapeInputsChanged(project, changed)
        ? parseShapes(projectRoot, project.shapes, project.base)
        : (previous?.shapes ?? parseShapes(projectRoot, project.shapes, project.base));
    next.shapes = shapes;
    snapshots.set(projectRoot, next);
    return coneReport(previous, next, project, shapes, blanks, canonicalized);
}

export function resetEditSnapshots() {
    for (const signal of signals.values()) {
        signal.watcher?.close();
    }
    signals.clear();
    snapshots.clear();
}

function signalFor(projectRoot) {
    const existing = signals.get(projectRoot);
    if (existing !== undefined) {
        return existing;
    }
    const signal = { dirty: false, watcher: null };
    try {
        signal.watcher = watch(projectRoot, { recursive: true }, () => {
            signal.dirty = true;
        });
        signal.watcher.on('error', () => {
            signal.dirty = true;
        });
    } catch {
        signal.dirty = true;
    }
    signals.set(projectRoot, signal);
    return signal;
}

function scan(projectRoot) {
    const files = [];
    let symlink = false;
    const pending = [projectRoot];
    while (pending.length > 0) {
        const directory = pending.pop();
        let entries;
        try {
            entries = readdirSync(directory, { withFileTypes: true });
        } catch {
            return { files, symlink: true };
        }
        for (const entry of entries) {
            if (entry.isSymbolicLink()) {
                symlink = true;
                continue;
            }
            const path = join(directory, entry.name);
            if (entry.isDirectory()) {
                pending.push(path);
            } else if (entry.isFile()) {
                files.push(path);
            }
        }
    }
    files.sort();
    return { files, symlink };
}

function fileStats(files, projectRoot) {
    const ids = new Map();
    const paths = [];
    for (const file of files) {
        const path = relative(projectRoot, file);
        paths.push(path);
        const stat = statSync(file, { bigint: true });
        ids.set(
            path,
            `${String(stat.dev)}:${String(stat.ino)}:${String(stat.size)}:${String(stat.mtimeNs)}:${String(stat.ctimeNs)}`,
        );
    }
    return { ids, paths };
}

function filesToRead(previous, stats, dirty) {
    if (previous === undefined || dirty || !sameList(previous.paths, stats.paths)) {
        return stats.paths;
    }
    const read = [];
    for (const path of stats.paths) {
        if (previous.stats.get(path) !== stats.ids.get(path)) {
            read.push(path);
        }
    }
    return read;
}

function changedPaths(previous, bytes) {
    if (previous === undefined) {
        return [...bytes.keys()];
    }
    const changed = [];
    const seen = new Set();
    for (const [path, hash] of bytes) {
        seen.add(path);
        if (previous.bytes.get(path) !== hash) {
            changed.push(path);
        }
    }
    for (const path of previous.bytes.keys()) {
        if (!seen.has(path)) {
            changed.push(path);
        }
    }
    return changed;
}

function isRdf(project, path) {
    return project.ontology.includes(path) || project.shapes.includes(path);
}

function externalPackages(projectRoot, bytes, previous) {
    const lock = 'erden.lock';
    if (!bytes.has(lock)) {
        return false;
    }
    if (previous !== undefined && previous.bytes.get(lock) === bytes.get(lock)) {
        return previous.external === true;
    }
    const text = readFileSync(join(projectRoot, lock), 'utf8');
    return !/^packages:\s*\[\]\s*$/mu.test(text);
}

function canonicalizeFile(text, baseIri) {
    let quads;
    try {
        quads = new n3.Parser({ format: 'text/turtle', baseIRI: baseIri }).parse(text);
    } catch {
        return null;
    }
    /** @type {Map<string, Triple>} */
    const triples = new Map();
    let blanks = false;
    const lines = [];
    for (const quad of quads) {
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
        lines.push(`${nt(quad.subject)} ${nt(quad.predicate)} ${nt(quad.object)} .`);
    }
    try {
        const canonical = canonize()._canonizeSync(`${lines.join('\n')}\n`, {
            algorithm: 'RDFC-1.0',
            inputFormat: 'application/n-quads',
            format: 'application/n-quads',
        });
        return { canonical, triples, blanks };
    } catch {
        return null;
    }
}

function canonize() {
    if (canonizeSync === undefined) {
        canonizeSync = createRequire(join(repo, 'packages/ontology/package.json'))('rdf-canonize');
    }
    return canonizeSync;
}

function nt(term) {
    if (term.termType === 'NamedNode') {
        return `<${term.value}>`;
    }
    if (term.termType === 'BlankNode') {
        return `_:${term.value}`;
    }
    const lexical = String(term.value).replaceAll('\\', '\\\\').replaceAll('"', '\\"').replaceAll('\n', '\\n');
    if (term.language) {
        return `"${lexical}"@${term.language}`;
    }
    const datatype = term.datatype?.value ?? 'http://www.w3.org/2001/XMLSchema#string';
    if (datatype === 'http://www.w3.org/2001/XMLSchema#string') {
        return `"${lexical}"`;
    }
    return `"${lexical}"^^<${datatype}>`;
}

function sha256(bytes) {
    return createHash('sha256').update(bytes).digest('hex');
}

function shapeInputsChanged(project, changed) {
    return changed.some((path) => project.shapes.includes(path));
}

function coneReport(previous, next, project, shapes, blanks, canonicalized) {
    if (blanks) {
        return finish(null, next, 'cone', false, true, canonicalized, {
            ...doubtful('an ontology file uses blank nodes; their labels are not stable across parses'),
            tier: 'cone',
            canonicalized,
        });
    }
    if (previous === undefined) {
        return finish(null, next, 'baseline', false, true, canonicalized, {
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
            tier: 'baseline',
            canonicalized,
        });
    }
    const delta = diffMaps(previous.ontology, next.ontology);
    const shapeFileChanged = shapeInputsChanged(project, canonicalized) && !sameGraph(previous, next, project.shapes);
    if (shapes.doubtful || shapeFileChanged) {
        return finish(null, next, 'cone', false, true, canonicalized, {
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
            tier: 'cone',
            canonicalized,
        });
    }
    const schemaChange = [...delta.added, ...delta.removed].some((triple) => SCHEMA_PREDICATES.has(triple.predicate));
    const affected = [];
    for (const shape of shapes.shapes) {
        if (schemaChange || shapeTouches(shape, delta)) {
            affected.push(shape.id);
        }
    }
    const tripleDelta = delta.added.length + delta.removed.length > 0;
    return finish(null, next, 'cone', false, true, canonicalized, {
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
        tier: 'cone',
        canonicalized,
    });
}

function sameGraph(previous, next, paths) {
    for (const path of paths) {
        if (previous.graphs.get(path) !== next.graphs.get(path)) {
            return false;
        }
    }
    return true;
}

function held(snapshot, tier, canonicalized) {
    const report = {
        doubtful: false,
        reason: null,
        baseline: false,
        added: 0,
        removed: 0,
        shapes: (snapshot.shapes?.shapes ?? []).map((shape) => ({
            id: shape.id,
            affected: false,
            doubtful: false,
        })),
        affectedShapes: [],
        entailments: 'unchanged',
        tier,
        canonicalized,
    };
    return { reuse: true, cacheable: true, tier, canonicalized, report };
}

function finish(projectRoot, snapshot, tier, reuse, cacheable, canonicalized, report) {
    if (snapshot !== null && projectRoot !== null) {
        snapshots.set(projectRoot, snapshot);
    }
    return { reuse, cacheable, tier, canonicalized, report: { ...report, tier, canonicalized } };
}

function sameList(left, right) {
    if (left.length !== right.length) {
        return false;
    }
    for (let index = 0; index < left.length; index += 1) {
        if (left[index] !== right[index]) {
            return false;
        }
    }
    return true;
}

function sameStats(left, right) {
    if (left.size !== right.size) {
        return false;
    }
    for (const [path, id] of left) {
        if (right.get(path) !== id) {
            return false;
        }
    }
    return true;
}

function sameMap(left, right) {
    if (left.size !== right.size) {
        return false;
    }
    for (const [path, hash] of left) {
        if (right.get(path) !== hash) {
            return false;
        }
    }
    return true;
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
