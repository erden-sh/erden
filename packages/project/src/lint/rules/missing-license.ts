import { defineLintRule, type LintInput } from '../model.js';

const LICENSE_FILE = /^(?:licen[sc]e|copying|unlicense)(?:[.-][^/]*)?$/iu;
const NOTICE_FILE = /^notice(?:[.-][^/]*)?$/iu;

function hasRootFile(input: LintInput, pattern: RegExp): boolean {
    return input.files.some((file) => pattern.test(file));
}

export const missingLicense = defineLintRule({
    meta: {
        name: 'erden/missing-license',
        defaultSeverity: 'warn',
        summary: 'The project root has a LICENSE file (or a REUSE LICENSES/ folder).',
        fix: 'file',
        needsDependencies: false,
    },
    check: (input) =>
        hasRootFile(input, LICENSE_FILE) || input.files.some((file) => file.startsWith('LICENSES/'))
            ? []
            : [
                  {
                      message: 'The project has no LICENSE file at its root',
                      file: null,
                      line: null,
                      column: null,
                      hint: 'Add a LICENSE file with the terms the layer is published under; for a mirror, the upstream license.',
                  },
              ],
});

export const missingNotice = defineLintRule({
    meta: {
        name: 'erden/missing-notice',
        defaultSeverity: 'warn',
        summary: 'The project root has a NOTICE file naming who to attribute and where the content comes from.',
        fix: 'file',
        needsDependencies: false,
    },
    check: (input) =>
        hasRootFile(input, NOTICE_FILE)
            ? []
            : [
                  {
                      message: 'The project has no NOTICE file at its root',
                      file: null,
                      line: null,
                      column: null,
                      hint: 'Add a NOTICE (or NOTICE.md) naming the copyright holder, the attribution the license asks for and, for a mirror, the upstream source and what was changed.',
                  },
              ],
});
