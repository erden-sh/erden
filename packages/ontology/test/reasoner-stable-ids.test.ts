import { describe, expect, it } from 'vitest';

import {
    computeInferredJustificationDigest,
    computeLemmaJustificationDigest,
    computeUnsatisfiableJustificationDigest,
    sha256CanonicalJson,
    type DecidedResult,
} from '@erden/reasoner-protocol';

import { withStableInferenceIds } from '../src/index.js';

const EX = 'https://example.invalid/ids#';
const TYPE = 'http://www.w3.org/1999/02/22-rdf-syntax-ns#type';
const AXIOM_A = `axiom:${'a'.repeat(64)}`;
const AXIOM_B = `axiom:${'b'.repeat(64)}`;
const ZERO = `sha256:${'0'.repeat(64)}`;

function statement(id: string, object: string, premiseIds: string[]) {
    return {
        id,
        subject: `${EX}x`,
        predicate: TYPE,
        object,
        graph: { kind: 'DefaultGraph' },
        provenance: { kind: 'inferred', rule: 'subclass-type', premiseIds, justificationDigest: ZERO },
    };
}

/**
 * A Horn-shaped answer with a lemma, an unsatisfiable class and a diagnostic, its steps numbered by the engine in the
 * order given: `first` names the step that the inference x:C rests on, which itself rests on the lemma.
 */
function answer(numbers: { readonly c: string; readonly b: string; readonly lemma: string }): DecidedResult {
    const lemma = {
        id: numbers.lemma,
        rule: 'conjunct',
        premiseIds: [AXIOM_B],
        conclusion: { kind: 'SubClassOf', subClass: `${EX}B`, superClass: `${EX}C` },
        justificationDigest: ZERO,
    };
    return {
        outcome: 'decided',
        completeness: 'complete',
        consistency: 'consistent',
        asserted: [],
        // Listed by object, not in proof order: x:C comes first and cites x:B, listed after it.
        inferred: [
            statement(numbers.c, `${EX}C`, [numbers.b, numbers.lemma]),
            statement(numbers.b, `${EX}B`, [AXIOM_A]),
        ],
        lemmas: [lemma],
        unsatisfiableClasses: [{ classIri: `${EX}D`, premiseIds: [numbers.c, AXIOM_B], justificationDigest: ZERO }],
        diagnostics: [{ severity: 'warning', code: 'example', message: 'cites', axiomIds: [numbers.c, AXIOM_A] }],
        certificate: {},
    } as unknown as DecidedResult;
}

describe('withStableInferenceIds', () => {
    it('names each step by its content, as the native gate does, and renames every reference to it', () => {
        const result = withStableInferenceIds(answer({ c: 'inferred:1', b: 'inferred:2', lemma: 'lemma:1' }));
        const [c, b] = result.inferred;
        const [lemma] = result.lemmas ?? [];
        // The native gate's formula (native-gate/src/closure.rs, stable_id): the canonical JSON of the conclusion,
        // the rule and the sorted premise ids.
        const bId = `inferred:${sha256CanonicalJson({
            object: `${EX}B`,
            predicate: TYPE,
            premiseIds: [AXIOM_A],
            rule: 'subclass-type',
            subject: `${EX}x`,
        }).slice('sha256:'.length)}`;
        expect(b?.id).toBe(bId);
        const lemmaId = `lemma:${sha256CanonicalJson({
            conclusion: { kind: 'SubClassOf', subClass: `${EX}B`, superClass: `${EX}C` },
            premiseIds: [AXIOM_B],
            rule: 'conjunct',
        }).slice('sha256:'.length)}`;
        expect(lemma?.id).toBe(lemmaId);
        expect(c?.provenance.premiseIds).toEqual([bId, lemmaId].sort());
        expect(c?.id).toMatch(/^inferred:[0-9a-f]{64}$/u);
        expect(result.unsatisfiableClasses[0]?.premiseIds).toEqual([AXIOM_B, c?.id].sort());
        expect(result.diagnostics[0]?.axiomIds).toEqual([AXIOM_A, c?.id].sort());
        // Each justification digest is the engine's formula over the renamed step.
        for (const item of result.inferred) {
            expect(item.provenance.justificationDigest).toBe(computeInferredJustificationDigest(item));
        }
        expect(lemma?.justificationDigest).toBe(computeLemmaJustificationDigest(lemma as NonNullable<typeof lemma>));
        const unsatisfiable = result.unsatisfiableClasses[0] as DecidedResult['unsatisfiableClasses'][number];
        expect(unsatisfiable.justificationDigest).toBe(computeUnsatisfiableJustificationDigest(unsatisfiable));
    });

    it('gives the same ids whatever the engine numbered the steps', () => {
        const one = withStableInferenceIds(answer({ c: 'inferred:1', b: 'inferred:2', lemma: 'lemma:1' }));
        const other = withStableInferenceIds(answer({ c: 'inferred:7', b: 'inferred:3', lemma: 'lemma:9' }));
        expect(other).toEqual(one);
    });

    it('leaves the answer it was given as the engine wrote it', () => {
        const given = answer({ c: 'inferred:1', b: 'inferred:2', lemma: 'lemma:1' });
        const before = JSON.stringify(given);
        withStableInferenceIds(given);
        expect(JSON.stringify(given)).toBe(before);
    });

    it('names a proof chain deeper than the call stack', () => {
        const depth = 50_000;
        // Listed from the conclusion down, so every step cites one listed after it.
        const inferred = Array.from({ length: depth }, (_, index) =>
            statement(`inferred:${String(index)}`, `${EX}C${String(index)}`, [
                index === depth - 1 ? AXIOM_A : `inferred:${String(index + 1)}`,
            ]),
        );
        const result = withStableInferenceIds({
            ...answer({ c: 'inferred:a', b: 'inferred:b', lemma: 'lemma:a' }),
            inferred,
            lemmas: undefined,
            unsatisfiableClasses: [],
            diagnostics: [],
        } as unknown as DecidedResult);
        expect(new Set(result.inferred.map((item) => item.id)).size).toBe(depth);
        expect(result.inferred.every((item) => /^inferred:[0-9a-f]{64}$/u.test(item.id))).toBe(true);
    });

    it('writes the id text by hand exactly as the canonical writer would, literals and escapes included', () => {
        const literal = {
            kind: 'Literal',
            lexicalForm: 'quote " backslash \\ tab \t é \u{1F600}',
            datatype: 'http://www.w3.org/2001/XMLSchema#string',
            language: null,
        };
        const tagged = {
            ...literal,
            datatype: 'http://www.w3.org/1999/02/22-rdf-syntax-ns#langString',
            language: 'en',
        };
        for (const object of [literal, tagged, `${EX}é`]) {
            const given = {
                ...answer({ c: 'inferred:1', b: 'inferred:2', lemma: 'lemma:1' }),
                inferred: [{ ...statement('inferred:1', `${EX}C`, [AXIOM_A]), object }],
                lemmas: undefined,
                unsatisfiableClasses: [],
                diagnostics: [],
            } as unknown as DecidedResult;
            const [item] = withStableInferenceIds(given).inferred;
            const id = `inferred:${sha256CanonicalJson({
                object,
                predicate: TYPE,
                premiseIds: [AXIOM_A],
                rule: 'subclass-type',
                subject: `${EX}x`,
            }).slice('sha256:'.length)}`;
            expect(item?.id).toBe(id);
            expect(item?.provenance.justificationDigest).toBe(
                computeInferredJustificationDigest(item as DecidedResult['inferred'][number]),
            );
        }
    });

    it('refuses a proof that cites itself', () => {
        const cyclic = {
            ...answer({ c: 'inferred:1', b: 'inferred:2', lemma: 'lemma:1' }),
            inferred: [
                statement('inferred:1', `${EX}C`, ['inferred:2']),
                statement('inferred:2', `${EX}B`, ['inferred:1']),
            ],
        } as unknown as DecidedResult;
        expect(() => withStableInferenceIds(cyclic)).toThrow(/cites itself/u);
    });
});
