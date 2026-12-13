// The session cases: telemetry and the update notice around the commands the front answers, the front from a release
// layout against bench/cli/session-reference.mjs. `runs`, `env`, `state`, `update`, `queue`, `tty` and `notices` are described in
// bench/cli/diff.mjs.

export const SESSION_CASES = [
    { name: 'session first run (notice)', runs: [['--version']] },
    { name: 'session second run (event, job)', runs: [['--version'], ['help']] },
    { name: 'session check (event, job)', runs: [['--version'], ['check-native', '--json']] },
    // Answered by the native gate on both sides: the queued event names checkPath native, byte for byte.
    { name: 'session check, native path (event with checkPath)', runs: [['--version'], ['check', '--json']] },
    {
        name: 'session --json first runs (nothing)',
        runs: [
            ['check-native', '--json'],
            ['version', '--json'],
        ],
    },
    {
        name: 'session --json first, then notice, then counted',
        runs: [['check-native', '--json'], ['help'], ['check-native', '--json']],
    },
    { name: 'session DO_NOT_TRACK', runs: [['--version'], ['--version']], env: { DO_NOT_TRACK: '1' } },
    { name: 'session ERDEN_TELEMETRY_DISABLED', runs: [['help']], env: { ERDEN_TELEMETRY_DISABLED: 'yes' } },
    { name: 'session opt-out set to 0', runs: [['--version'], ['--version']], env: { DO_NOT_TRACK: '0' } },
    { name: 'session CI', runs: [['--version'], ['--version']], env: { CI: 'true' } },
    { name: 'session debug', runs: [['--version'], ['--version']], env: { ERDEN_TELEMETRY_DEBUG: '1' } },
    {
        name: 'session stored disable',
        runs: [['--version']],
        state: '{\n    "schema": "erden.telemetry/v1",\n    "enabled": false,\n    "installId": "0b0e8c3e-5d0f-4c3e-9a8b-1234567890ab",\n    "noticeShown": true\n}\n',
    },
    {
        name: 'session update notice on a terminal',
        runs: [['--version'], ['--version'], ['help']],
        tty: true,
        notices: [false, true, true],
        update: '{\n    "schema": "erden.update-check/v1",\n    "checkedAt": 1,\n    "channel": "stable",\n    "latest": "0.9.0"\n}\n',
    },
    {
        name: 'session update checked today on a terminal',
        runs: [['--version'], ['--version']],
        tty: true,
        notices: [false, true],
        update: `{\n    "schema": "erden.update-check/v1",\n    "checkedAt": ${String(Date.now())},\n    "channel": "stable",\n    "latest": "0.9.0"\n}\n`,
    },
    {
        name: 'session update notice off on a terminal',
        runs: [['--version'], ['--version']],
        tty: true,
        notices: [false, false],
        env: { ERDEN_NO_UPDATE_NOTIFIER: '1' },
        update: '{\n    "schema": "erden.update-check/v1",\n    "checkedAt": 1,\n    "channel": "stable",\n    "latest": "0.9.0"\n}\n',
    },
    {
        name: 'session full queue',
        runs: [['--version'], ['--version']],
        queue: `${'x'.repeat(65 * 1024)}\n`,
    },
];
