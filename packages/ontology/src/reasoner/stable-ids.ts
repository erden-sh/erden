import { createHash } from 'node:crypto';

import {
    computeLemmaJustificationDigest,
    computeUnsatisfiableJustificationDigest,
    sha256CanonicalJson,
    type DecidedResult,
} from '@erden/reasoner-protocol';

/**
 * Content-addressed ids for a verified decided answer, the id scheme the native gate writes (`native-gate/src/closure.rs`,
 * `id_tail` and `justification_text`), so both paths name the same inference the same way:
 *
 * - an inference is `inferred:` + the SHA-256 of the canonical JSON (plus LF) of `{object, predicate, premiseIds, rule,
 *   subject}`, with its premise ids already renamed, sorted (UTF-16) and unique. As in the gate, that text (the
 *   "tail") is written by hand, its keys already in canonical order, and its justification digest hashes
 *   `{"graph":{"kind":"DefaultGraph"},"id":<id>,` followed by the tail after its `{`: the engine's formula, without
 *   a second canonical write of the statement;
 * - a lemma (Horn answers only; the native gate writes none) is `lemma:` + the SHA-256 of `{conclusion, premiseIds,
 *   rule}` the same way;
 * - a lemma's and an unsatisfiable class's justification digest is the engine's formula over the renamed premises
 *   (an unsatisfiable class none of whose premises was renamed keeps the engine's), and a diagnostic's axiom ids are
 *   renamed the same way.
 *
 * Axiom ids (`axiom:`) and asserted statement ids (`stmt:<axiom id>`) are content ids already and are kept. The engine
 * numbers its inferences in the order it found them, so one unrelated edit renumbered every later one; these ids change
 * only when the inference itself does.
 *
 * Runs after the answer is verified, on a copy: the engine's answer, its certificate and the digests the trust checks
 * read stay as the engine wrote them.
 */
export function withStableInferenceIds(result: DecidedResult): DecidedResult {
    const inferredById = new Map(result.inferred.map((item) => [item.id, item]));
    const lemmaById = new Map((result.lemmas ?? []).map((item) => [item.id, item]));
    const renamed = new Map<string, string>();
    const tails = new Map<string, string>();

    function premises(ids: ReadonlyArray<string>): string[] {
        return [...new Set(ids.map((id) => renamed.get(id) ?? id))].sort();
    }

    function stepPremises(id: string): ReadonlyArray<string> | undefined {
        return inferredById.get(id)?.provenance.premiseIds ?? lemmaById.get(id)?.premiseIds;
    }

    function contentId(id: string): string {
        const inferred = inferredById.get(id);
        if (inferred !== undefined) {
            const tail = idTail(
                termText(inferred.object),
                inferred.predicate,
                premises(inferred.provenance.premiseIds),
                inferred.provenance.rule,
                inferred.subject,
            );
            tails.set(id, tail);
            return `inferred:${sha256Hex(tail)}`;
        }
        const lemma = lemmaById.get(id) as NonNullable<ReturnType<typeof lemmaById.get>>;
        return `lemma:${hex(
            sha256CanonicalJson({
                conclusion: lemma.conclusion,
                premiseIds: premises(lemma.premiseIds),
                rule: lemma.rule,
            }),
        )}`;
    }

    // Names every proof step after its premises, depth first with an explicit stack: answers list statements by
    // subject, predicate and object, not in proof order, and a proof chain can be longer than the call stack is deep.
    // A step on the current path (`open`) that is reached again is a cycle, which a verified answer never has.
    const open = new Set<string>();
    for (const root of [...inferredById.keys(), ...lemmaById.keys()]) {
        const stack: Array<readonly [string, boolean]> = [[root, false]];
        while (stack.length > 0) {
            const [id, expanded] = stack.pop() as readonly [string, boolean];
            if (renamed.has(id)) {
                continue;
            }
            if (expanded) {
                renamed.set(id, contentId(id));
                open.delete(id);
                continue;
            }
            if (open.has(id)) {
                throw new TypeError(`The proof of ${id} cites itself`);
            }
            open.add(id);
            stack.push([id, true]);
            for (const premise of stepPremises(id) ?? []) {
                if (stepPremises(premise) !== undefined && !renamed.has(premise)) {
                    stack.push([premise, false]);
                }
            }
        }
    }
    function rename(id: string): string {
        return renamed.get(id) ?? id;
    }

    type Inferred = DecidedResult['inferred'][number];
    type Lemma = NonNullable<DecidedResult['lemmas']>[number];
    type Unsatisfiable = DecidedResult['unsatisfiableClasses'][number];
    // Renaming keeps every list's length, so a non-empty premise list stays non-empty.
    const inferred = result.inferred.map((statement): Inferred => {
        const provenance = {
            ...statement.provenance,
            premiseIds: premises(statement.provenance.premiseIds) as unknown as typeof statement.provenance.premiseIds,
        };
        if (statement.graph.kind !== 'DefaultGraph') {
            throw new TypeError(`Inferred statement ${statement.id} is not in the default graph`);
        }
        const id = rename(statement.id);
        const justificationDigest = `sha256:${sha256Hex(
            `{"graph":{"kind":"DefaultGraph"},"id":${JSON.stringify(id)},${(tails.get(statement.id) as string).slice(1)}`,
        )}`;
        return { ...statement, id, provenance: { ...provenance, justificationDigest } };
    });
    const lemmas = result.lemmas?.map((lemma): Lemma => {
        const next: Lemma = {
            ...lemma,
            id: rename(lemma.id),
            premiseIds: premises(lemma.premiseIds) as unknown as typeof lemma.premiseIds,
        };
        return { ...next, justificationDigest: computeLemmaJustificationDigest(next) };
    });
    const unsatisfiableClasses = result.unsatisfiableClasses.map((item): Unsatisfiable => {
        if (!item.premiseIds.some((premise) => renamed.has(premise))) {
            return item;
        }
        const next: Unsatisfiable = {
            ...item,
            premiseIds: premises(item.premiseIds) as unknown as typeof item.premiseIds,
        };
        return { ...next, justificationDigest: computeUnsatisfiableJustificationDigest(next) };
    });
    const diagnostics = result.diagnostics.map((item) => ({
        ...item,
        axiomIds: [...new Set(item.axiomIds.map(rename))].sort(),
    }));
    const ids = [...inferred.map((item) => item.id), ...(lemmas ?? []).map((item) => item.id)];
    if (new Set(ids).size !== ids.length) {
        throw new TypeError('Two proof steps of one answer have the same content id');
    }
    return {
        ...result,
        inferred,
        ...(lemmas === undefined ? {} : { lemmas: lemmas as unknown as NonNullable<DecidedResult['lemmas']> }),
        unsatisfiableClasses,
        diagnostics: diagnostics as unknown as DecidedResult['diagnostics'],
    };
}

/**
 * The canonical JSON of an inference id's document, with its trailing LF:
 * `{"object":…,"predicate":…,"premiseIds":[…],"rule":…,"subject":…}`, the keys in canonical (UTF-16) order
 * (`id_tail` in `native-gate/src/closure.rs`).
 */
function idTail(object: string, predicate: string, premiseIds: ReadonlyArray<string>, rule: string, subject: string) {
    return `{"object":${object},"predicate":${JSON.stringify(predicate)},"premiseIds":[${premiseIds
        .map((premise) => JSON.stringify(premise))
        .join(',')}],"rule":${JSON.stringify(rule)},"subject":${JSON.stringify(subject)}}\n`;
}

/** A term's canonical JSON: an IRI is a string; a literal's keys are in canonical order. */
function termText(term: DecidedResult['inferred'][number]['object']): string {
    if (typeof term === 'string') {
        return JSON.stringify(term);
    }
    return `{"datatype":${JSON.stringify(term.datatype)},"kind":${JSON.stringify(term.kind)},"language":${JSON.stringify(
        term.language,
    )},"lexicalForm":${JSON.stringify(term.lexicalForm)}}`;
}

function sha256Hex(text: string): string {
    return createHash('sha256').update(text).digest('hex');
}

function hex(digest: string): string {
    return digest.slice('sha256:'.length);
}
