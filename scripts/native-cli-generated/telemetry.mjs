// native-cli/src/generated/telemetry.rs: what the session around a command decides with (src/session.rs).
export async function render({ load, rustRaw, HEADER }) {
    const telemetry = await load('apps/cli/dist/telemetry.js');
    const updates = await load('apps/cli/dist/updates.js');
    const session = await load('apps/cli/dist/session.js');
    return {
        'native-cli/src/generated/telemetry.rs': `${HEADER}
//! What apps/cli/src/telemetry.ts, updates.ts and session.ts decide a session with.

pub const TELEMETRY_NOTICE: &str = ${rustRaw(telemetry.TELEMETRY_NOTICE)};
pub const TELEMETRY_ORIGIN: &str = ${rustRaw(telemetry.TELEMETRY_ORIGIN)};
pub const TELEMETRY_STATE_FILE: &str = ${rustRaw(telemetry.TELEMETRY_STATE_FILE)};
pub const TELEMETRY_EVENT_SCHEMA: &str = ${rustRaw(telemetry.TELEMETRY_EVENT_SCHEMA)};
pub const TELEMETRY_COMMANDS: &[&str] = &[${telemetry.TELEMETRY_COMMANDS.map(rustRaw).join(', ')}];
pub const CI_VARIABLES: &[&str] = &[${telemetry.CI_VARIABLES.map(rustRaw).join(', ')}];
pub const RELEASES_ORIGIN: &str = ${rustRaw(updates.RELEASES_ORIGIN)};
pub const UPDATE_CHECK_FILE: &str = ${rustRaw(updates.UPDATE_CHECK_FILE)};
pub const UPDATE_CHECK_INTERVAL_MS: i64 = ${String(updates.UPDATE_CHECK_INTERVAL_MS)};
pub const TELEMETRY_QUEUE_FILE: &str = ${rustRaw(session.TELEMETRY_QUEUE_FILE)};
pub const BACKGROUND_LOCK_FILE: &str = ${rustRaw(session.BACKGROUND_LOCK_FILE)};
pub const MAXIMUM_QUEUE_BYTES: u64 = ${String(session.MAXIMUM_QUEUE_BYTES)};
pub const BACKGROUND_JOB_ARGUMENT: &str = ${rustRaw(session.BACKGROUND_JOB_ARGUMENT)};
`,
    };
}
