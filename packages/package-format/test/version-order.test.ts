import { describe, expect, it } from 'vitest';

import {
    compareVersions,
    erdenRevision,
    isPublishableVersion,
    isSupportedRange,
    rcompareVersions,
    satisfiesRange,
    stripBuildMetadata,
} from '../src/index.js';

describe('build-metadata version order', () => {
    it('orders upstream, then +erden.N numerically, then the next upstream version', () => {
        const ascending = [
            '3.0.0',
            '3.0.1-rc.1',
            '3.0.1-rc.1+erden.1',
            '3.0.1',
            '3.0.1+erden.1',
            '3.0.1+erden.2',
            '3.0.1+erden.10',
            '3.0.1+other',
            '3.0.2',
        ];
        const shuffled = [...ascending].reverse();
        expect(shuffled.sort(compareVersions)).toEqual(ascending);
        expect([...ascending].sort(rcompareVersions)).toEqual([...ascending].reverse());
        expect(compareVersions('3.0.1+erden.1', '3.0.1+erden.1')).toBe(0);
        expect(compareVersions('3.0.1', '3.0.1+erden.1')).toBeLessThan(0);
    });

    it('reads the revision and strips build metadata', () => {
        expect(erdenRevision('3.0.1+erden.7')).toBe(7);
        expect(erdenRevision('3.0.1')).toBeNull();
        expect(erdenRevision('3.0.1+erden.07')).toBeNull();
        expect(erdenRevision('3.0.1+erden.1.x')).toBeNull();
        expect(stripBuildMetadata('3.0.1+erden.2')).toBe('3.0.1');
        expect(stripBuildMetadata('3.0.1-rc.1')).toBe('3.0.1-rc.1');
    });

    it('accepts only erden.N build metadata at publish', () => {
        expect(isPublishableVersion('3.0.1')).toBe(true);
        expect(isPublishableVersion('3.0.1+erden.1')).toBe(true);
        expect(isPublishableVersion('3.0.1-rc.1+erden.12')).toBe(true);
        for (const bad of [
            '3.0.1+erden.0',
            '3.0.1+erden.01',
            '3.0.1+build.5',
            '3.0.1+erden',
            'v3.0.1',
            '3.0',
            ' 3.0.1',
        ]) {
            expect(isPublishableVersion(bad)).toBe(false);
        }
    });

    it('matches ranges against the version without build metadata, and pins one revision by its full version', () => {
        for (const range of ['3.0.1', '^3.0.1', '~3.0.1', '>=3.0.1 <3.0.2', '3.x']) {
            expect(satisfiesRange('3.0.1+erden.2', range)).toBe(true);
            expect(satisfiesRange('3.0.1', range)).toBe(true);
        }
        expect(satisfiesRange('3.0.2+erden.1', '3.0.1')).toBe(false);
        expect(satisfiesRange('3.0.1+erden.2', '3.0.1+erden.2')).toBe(true);
        expect(satisfiesRange('3.0.1+erden.1', '3.0.1+erden.2')).toBe(false);
        expect(satisfiesRange('3.0.1', '3.0.1+erden.2')).toBe(false);
        expect(satisfiesRange('3.0.1+erden.2', '>=3.0.1+erden.2')).toBe(false);
    });

    it('refuses ranges that carry build metadata other than one exact version', () => {
        expect(isSupportedRange('3.0.1+erden.2')).toBe(true);
        expect(isSupportedRange('^3.0.1')).toBe(true);
        expect(isSupportedRange('>=3.0.1+erden.2')).toBe(false);
        expect(isSupportedRange('^3.0.1+erden.2')).toBe(false);
        expect(isSupportedRange('3.0.1+erden.2 || 3.0.2')).toBe(false);
        expect(isSupportedRange('not a range')).toBe(false);
    });
});
