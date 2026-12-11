import {
    computeInferredJustificationDigest,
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
 *   subject}`, with its premise ids already renamed, sorted (UTF-16) and unique;
 * - a lemma (Horn answers only; the native gate writes none) is `lemma:` + the SHA-256 of `{conclusion, premiseIds,
 *   rule}` the same way;
 * - each justification digest is then the engine's own formula over the renamed statement, lemma or unsatisfiable
 *   class, and a diagnostic's axiom ids are renamed the same way.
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

    function premises(ids: ReadonlyArray<string>): string[] {
        return [...new Set(ids.map((id) => renamed.get(id) ?? id))].sort();
    }

    function stepPremises(id: string): ReadonlyArray<string> | undefined {
        return inferredById.get(id)?.provenance.premiseIds ?? lemmaById.get(id)?.premiseIds;
    }

    function contentId(id: string): string {
        const inferred = inferredById.get(id);
        if (inferred !== undefined) {
            return `inferred:${hex(
                sha256CanonicalJson({
                    object: inferred.object,
                    predicate: inferred.predicate,
                    premiseIds: premises(inferred.provenance.premiseIds),
                    rule: inferred.provenance.rule,
                    subject: inferred.subject,
                }),
            )}`;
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
        const next: Inferred = { ...statement, id: rename(statement.id), provenance };
        return {
            ...next,
            provenance: { ...provenance, justificationDigest: computeInferredJustificationDigest(next) },
        };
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

function hex(digest: string): string {
    return digest.slice('sha256:'.length);
}
