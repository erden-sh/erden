import { describe, expect, it } from 'vitest';

import { scanTurtlePrefixes } from '../src/index.js';

describe('scanTurtlePrefixes', () => {
    it('reads both directive forms with their lines, and the labels names and datatypes use', () => {
        const scan = scanTurtlePrefixes(
            [
                '@prefix ex: <https://example.test/x#> .',
                'PREFIX owl: <http://www.w3.org/2002/07/owl#>',
                '@prefix : <https://example.test/d#> .',
                '@prefix xsd: <http://www.w3.org/2001/XMLSchema#> .',
                '@prefix unused: <https://example.test/unused#> .',
                '# @prefix comment: <https://example.test/comment#> .',
                'ex:A a owl:Class ; ex:p "1"^^xsd:integer, "@prefix text: <x> ." , :B .',
            ].join('\n'),
        );
        expect(scan?.declarations).toEqual([
            { label: 'ex', namespace: 'https://example.test/x#', line: 1 },
            { label: 'owl', namespace: 'http://www.w3.org/2002/07/owl#', line: 2 },
            { label: '', namespace: 'https://example.test/d#', line: 3 },
            { label: 'xsd', namespace: 'http://www.w3.org/2001/XMLSchema#', line: 4 },
            { label: 'unused', namespace: 'https://example.test/unused#', line: 5 },
        ]);
        expect(scan?.usedLabels).toEqual(['', 'ex', 'owl', 'xsd']);
    });

    it('returns no declarations for a text without directives', () => {
        expect(scanTurtlePrefixes('<https://example.test/a> <https://example.test/p> "x" .')).toEqual({
            declarations: [],
            usedLabels: [],
        });
    });
});
