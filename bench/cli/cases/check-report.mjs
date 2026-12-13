// A report the native gate replays from its state that the Node.js CLI's decoder would reject: the CLI refuses it
// (CHECK_NATIVE_GATE_REFUSED, `runNativeGate` in packages/project/src/check/native-gate.ts), so the front, which
// holds the report to the same decoder (native-cli/src/commands/check/report.rs), leaves it to the CLI, which runs the
// gate again and refuses the same stored report. Each case checks once, then edits the stored report under a valid
// digest (`restamp` in diff.mjs), then checks again, with and without --json. A report the decoder accepts, edited or
// not, is still the front's to answer, in the bytes the CLI writes for it.

/** A `restamp` edit of the stored report as JSON. */
function report(edit) {
    return (stored) => {
        const value = JSON.parse(stored.stdout);
        edit(value);
        stored.stdout = `${JSON.stringify(value)}\n`;
    };
}

/** The edits, by name: [name, fixture, restamp, expect]. */
const EDITS = [
    ['a schema id from elsewhere', 'pass', report((value) => (value.schema = 'erden.check-report/v2')), 'node'],
    ['no schema id', 'pass', report((value) => delete value.schema), 'node'],
    ['a missing field', 'pass', report((value) => delete value.reasoning.requestId), 'node'],
    ['a field of the wrong type', 'pass', report((value) => (value.stages.sources.ontologyFiles = '1')), 'node'],
    ['an excess field', 'pass', report((value) => (value.extra = true)), 'node'],
    [
        'a failed stage in a passed report',
        'pass',
        report((value) => {
            value.stages.shacl.status = 'failed';
            value.stages.shacl.failureCodes = ['shacl-conformance'];
            value.stages.shacl.details.conforms = false;
        }),
        'node',
    ],
    ['a passed report of a failed stage', 'fail', report((value) => (value.outcome = 'passed')), 'node'],
    ['a SHACL count off', 'fail', report((value) => (value.stages.shacl.details.counts.violation = 2)), 'node'],
    ['unsorted sources', 'pass', report((value) => value.sources.files.reverse()), 'node'],
    [
        'a pass under exit code 1',
        'pass',
        (stored) => {
            stored.code = 1;
        },
        'node',
    ],
    [
        'a failure under exit code 0',
        'fail',
        (stored) => {
            stored.code = 0;
        },
        'node',
    ],
    ['not JSON', 'pass', (stored) => (stored.stdout = stored.stdout.slice(0, -10)), 'node'],
    [
        'indented',
        'pass',
        (stored) => (stored.stdout = `${JSON.stringify(JSON.parse(stored.stdout), null, 2)}\n`),
        'node',
    ],
    [
        'a count written 26.0',
        'pass',
        (stored) => (stored.stdout = stored.stdout.replace('"inputAxiomCount":26', '"inputAxiomCount":26.0')),
        'node',
    ],
    // The decoder accepts these: the front answers from them as the CLI does.
    ['a title', 'pass', report((value) => (value.manifest.title = 'Edited after the check')), 'native'],
    ['a failure with a title', 'fail', report((value) => (value.manifest.title = 'Edited after the check')), 'native'],
];

export const CASES = EDITS.flatMap(([name, fixture, restamp, expect]) => [
    { name: `stored report, ${name}`, fixture, args: ['check'], restamp, expect },
    { name: `stored report, ${name}, --json`, fixture, args: ['check', '--json'], restamp, expect },
]);
