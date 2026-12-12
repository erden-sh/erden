import type { LintRule } from '../model.js';

import { importWithoutDependency } from './import-without-dependency.js';
import { missingLicense, missingNotice } from './missing-license.js';
import { missingOntologyHeader } from './missing-ontology-header.js';
import { ontologyIriMismatch } from './ontology-iri-mismatch.js';
import { prefixNamespaceMismatch } from './prefix-namespace-mismatch.js';
import { termOutsideOwnedPrefix } from './term-outside-owned-prefix.js';
import { transitiveDependencyUse } from './transitive-dependency-use.js';
import { undeclaredPrefix } from './undeclared-prefix.js';
import { unknownFutureFlag } from './unknown-future-flag.js';
import { unknownRule } from './unknown-rule.js';
import { unusedDependency } from './unused-dependency.js';
import { unusedPrefix } from './unused-prefix.js';
import { versionIriMismatch } from './version-iri-mismatch.js';

/** Every rule, in the order `erden lint` lists them. */
export const LINT_RULES: ReadonlyArray<LintRule> = Object.freeze([
    importWithoutDependency,
    transitiveDependencyUse,
    unusedDependency,
    ontologyIriMismatch,
    missingOntologyHeader,
    versionIriMismatch,
    termOutsideOwnedPrefix,
    undeclaredPrefix,
    prefixNamespaceMismatch,
    unusedPrefix,
    missingLicense,
    missingNotice,
    unknownRule,
    unknownFutureFlag,
]);
