import { defineLintRule, type LintRuleFinding } from '../model.js';

export const unusedPrefix = defineLintRule({
    meta: {
        name: 'erden/unused-prefix',
        defaultSeverity: 'warn',
        summary: 'Every prefix a Turtle source declares is used in it.',
        fix: 'source',
        needsDependencies: false,
    },
    check: (input) => {
        const findings: LintRuleFinding[] = [];
        for (const source of input.sources) {
            if (source.prefixes === null) {
                continue;
            }
            const used = new Set(source.prefixes.usedLabels);
            const reported = new Set<string>();
            for (const declaration of source.prefixes.declarations) {
                if (used.has(declaration.label) || reported.has(declaration.label)) {
                    continue;
                }
                reported.add(declaration.label);
                findings.push({
                    message: `Prefix "${declaration.label}:" is declared but never used`,
                    file: source.file,
                    line: declaration.line,
                    column: 1,
                    hint: 'Remove the prefix declaration.',
                    data: { prefix: declaration.label, namespace: declaration.namespace },
                });
            }
        }
        return findings;
    },
});
