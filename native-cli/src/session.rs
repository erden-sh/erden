//! What the CLI does around a command for telemetry and the update notice (apps/cli/src/session.ts `beginSession`
//! and `finishSession`, with telemetry.ts and updates.ts), for the commands the front answers itself. The Node.js CLI
//! keeps doing it for every command it runs. The decisions, files and texts are the Node.js CLI's:
//!
//! - telemetry is on unless DO_NOT_TRACK or ERDEN_TELEMETRY_DISABLED is set, a CI service is detected, it was turned
//!   off (`erden telemetry disable`), the install is not a release (src/installation.rs), or there is no state
//!   directory;
//! - the first run with telemetry on shows the notice on standard error, stores telemetry.json and sends nothing;
//!   a `--json` run never shows it: until a run without `--json` has, a `--json` run writes and sends nothing;
//! - later runs append one event to telemetry-queue.jsonl (not past 64 KiB), with `ERDEN_TELEMETRY_DEBUG` printing it
//!   instead;
//! - on terminals, a release install prints the stored update notice and refreshes update-check.json once a day;
//! - the network part, sending the queue and asking for the latest release, is the Node.js CLI's background job
//!   (`--erden-background-job`, background.ts), started detached at most once a second.
//!
//! Every failure here is swallowed: a session never changes a command's output or exit code.

use std::fs::{self, OpenOptions};
use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

use crate::generated::telemetry::{
    BACKGROUND_JOB_ARGUMENT, BACKGROUND_LOCK_FILE, CI_VARIABLES, MAXIMUM_QUEUE_BYTES,
    RELEASES_ORIGIN, TELEMETRY_COMMANDS, TELEMETRY_EVENT_SCHEMA, TELEMETRY_NOTICE,
    TELEMETRY_ORIGIN, TELEMETRY_QUEUE_FILE, TELEMETRY_STATE_FILE, UPDATE_CHECK_FILE,
    UPDATE_CHECK_INTERVAL_MS,
};
use crate::installation::{self, Method};

const SENDER_INTERVAL_MS: f64 = 1000.0;

fn env(name: &str) -> Option<String> {
    std::env::var_os(name).map(|value| value.to_string_lossy().into_owned())
}

/// `optOutSet`: set to anything but empty, 0, false, no or off.
fn opt_out_set(value: Option<String>) -> bool {
    value.is_some_and(|value| {
        !matches!(
            value.trim().to_lowercase().as_str(),
            "" | "0" | "false" | "no" | "off"
        )
    })
}

fn in_ci() -> bool {
    CI_VARIABLES.iter().any(|name| opt_out_set(env(name)))
}

/// `process.platform` and `process.arch` for the targets the CLI ships.
fn platform() -> &'static str {
    match std::env::consts::OS {
        "windows" => "win32",
        "macos" => "darwin",
        other => other,
    }
}

fn arch() -> &'static str {
    match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        other => other,
    }
}

/// `/^\d+\.\d+\.\d+(?:-rc\.\d+)?$/`, with its parts.
fn release_version(value: &str) -> Option<[f64; 4]> {
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
    let (core, rc) = match value.split_once("-rc.") {
        Some((core, rc)) => (core, Some(rc)),
        None => (value, None),
    };
    let parts: Vec<&str> = core.split('.').collect();
    if parts.len() != 3
        || !parts.iter().all(|part| digits(part))
        || rc.is_some_and(|rc| !digits(rc))
    {
        return None;
    }
    let number = |text: &str| text.parse::<f64>().unwrap_or(f64::NAN);
    Some([
        number(parts[0]),
        number(parts[1]),
        number(parts[2]),
        rc.map_or(9_007_199_254_740_991.0, number),
    ])
}

/// `compareVersions(left, right) > 0`.
fn newer(left: &str, right: &str) -> bool {
    match (release_version(left), release_version(right)) {
        (Some(a), Some(b)) => {
            for index in 0..4 {
                if a[index] != b[index] {
                    return a[index] > b[index];
                }
            }
            false
        }
        _ => false,
    }
}

fn channel(version: &str) -> &'static str {
    let canary = version
        .rsplit_once("-rc.")
        .is_some_and(|(_, rc)| !rc.is_empty() && rc.bytes().all(|byte| byte.is_ascii_digit()));
    if canary { "canary" } else { "stable" }
}

/// `cliUserAgent`.
fn user_agent(version: &str) -> String {
    let version = if release_version(version).is_some() {
        version
    } else {
        "0.0.0"
    };
    format!("erden/{version} ({}; {})", platform(), arch())
}

/// `testingOrigin`: the configured origin when it is exactly an https origin, or an http one on this machine.
fn testing_origin(configured: Option<String>, fallback: &str) -> String {
    let Some(configured) = configured else {
        return fallback.to_owned();
    };
    let (secure, rest) = if let Some(rest) = configured.strip_prefix("https://") {
        (true, rest)
    } else if let Some(rest) = configured.strip_prefix("http://") {
        (false, rest)
    } else {
        return fallback.to_owned();
    };
    let (host, port) = if let Some(host) = rest.strip_prefix("[::1]") {
        ("[::1]", host)
    } else {
        match rest.split_once(':') {
            Some((host, port)) => (host, &rest[host.len()..][..port.len() + 1]),
            None => (rest, ""),
        }
    };
    let host_ok = !host.is_empty()
        && (host == "[::1]"
            || host.split('.').all(|label| {
                !label.is_empty()
                    && label.bytes().all(|byte| {
                        byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-'
                    })
            }));
    let port_ok = port.is_empty()
        || port.strip_prefix(':').is_some_and(|digits| {
            !digits.is_empty()
                && !digits.starts_with('0')
                && digits.len() <= 5
                && digits.bytes().all(|byte| byte.is_ascii_digit())
                && digits.parse::<u32>().is_ok_and(|value| value <= 65_535)
                && digits != if secure { "443" } else { "80" }
        });
    let local = matches!(host, "localhost" | "127.0.0.1" | "[::1]");
    if host_ok && port_ok && (secure || local) {
        configured
    } else {
        fallback.to_owned()
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as i64)
}

/// A random UUID v4 (`randomUUID`), from the operating system's random source.
pub(crate) fn random_uuid() -> Option<String> {
    let mut bytes = [0u8; 16];
    #[cfg(unix)]
    {
        use std::io::Read;
        fs::File::open("/dev/urandom")
            .ok()?
            .read_exact(&mut bytes)
            .ok()?;
    }
    #[cfg(not(unix))]
    {
        // No dependency for the system's generator: the standard library's hasher keys come from it, so two
        // outputs of one randomly keyed hasher are 128 unpredictable bits, enough for an install ID.
        use std::hash::{BuildHasher, Hasher};
        let state = std::collections::hash_map::RandomState::new();
        for (index, chunk) in bytes.chunks_mut(8).enumerate() {
            let mut hasher = state.build_hasher();
            hasher.write_usize(index);
            hasher.write_u128(now_ms() as u128);
            chunk.copy_from_slice(&hasher.finish().to_le_bytes());
        }
    }
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex = crate::hex(&bytes);
    Some(format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    ))
}

fn install_id(value: &str) -> bool {
    let bytes = value.as_bytes();
    let hex = |range: std::ops::Range<usize>| {
        bytes[range]
            .iter()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(byte))
    };
    bytes.len() == 36
        && [8, 13, 18, 23].iter().all(|index| bytes[*index] == b'-')
        && hex(0..8)
        && hex(9..13)
        && bytes[14] == b'4'
        && hex(15..18)
        && matches!(bytes[19], b'8' | b'9' | b'a' | b'b')
        && hex(20..23)
        && hex(24..36)
}

/// `writeStateFile`: the JSON text (as `JSON.stringify(value, null, 4)` writes it) and a newline, readable by this
/// user only, replaced in one rename.
fn write_state_file(path: &Path, text: &str) -> Option<()> {
    create_private_directory(path.parent()?)?;
    let stage = PathBuf::from(format!("{}.{}.tmp", path.display(), random_uuid()?));
    let mut file = private_file(&stage, false)?;
    file.write_all(format!("{text}\n").as_bytes()).ok()?;
    drop(file);
    fs::rename(&stage, path).ok()
}

pub(crate) fn create_private_directory(directory: &Path) -> Option<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(directory).ok()
}

fn private_file(path: &Path, append: bool) -> Option<fs::File> {
    let mut options = OpenOptions::new();
    if append {
        options.append(true).create(true);
    } else {
        options.write(true).create(true).truncate(true);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path).ok()
}

struct TelemetryState {
    enabled: bool,
    install_id: String,
    notice_shown: bool,
}

fn read_telemetry_state(path: &Path) -> Option<TelemetryState> {
    let value: Value = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
    let install_id = value["installId"].as_str()?;
    (value["schema"] == "erden.telemetry/v1" && install_id_ok(install_id)).then_some(())?;
    Some(TelemetryState {
        enabled: value["enabled"].as_bool()?,
        install_id: install_id.to_owned(),
        notice_shown: value["noticeShown"].as_bool()?,
    })
}

fn install_id_ok(value: &str) -> bool {
    install_id(value)
}

struct UpdateCheck {
    checked_at: f64,
    channel: String,
    latest: Option<String>,
}

fn read_update_check(path: &Path) -> Option<UpdateCheck> {
    let value: Value = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
    let checked_at = value["checkedAt"].as_f64()?;
    let channel = value["channel"].as_str()?;
    let latest = match &value["latest"] {
        Value::Null => None,
        Value::String(latest) if release_version(latest).is_some() => Some(latest.clone()),
        _ => return None,
    };
    let safe = checked_at.fract() == 0.0 && checked_at.abs() <= 9_007_199_254_740_991.0;
    (value["schema"] == "erden.update-check/v1" && safe && matches!(channel, "stable" | "canary"))
        .then_some(())?;
    Some(UpdateCheck {
        checked_at,
        channel: channel.to_owned(),
        latest,
    })
}

/// `telemetryCommandName`.
pub fn command_name(arguments: &[String]) -> &'static str {
    let command = arguments.first().map(String::as_str);
    let subcommand = arguments.get(1).map_or("", String::as_str);
    match command {
        None | Some("help" | "--help" | "-h") => "help",
        Some("--version" | "-V" | "version") => "version",
        Some("telemetry") => "telemetry",
        Some("store") => {
            let name = format!("store {subcommand}");
            TELEMETRY_COMMANDS
                .iter()
                .find(|known| **known == name)
                .copied()
                .unwrap_or("store")
        }
        Some(other) => TELEMETRY_COMMANDS
            .iter()
            .find(|known| **known == other && !other.contains(' '))
            .copied()
            .unwrap_or("unknown"),
    }
}

/// `telemetryOutcome`.
fn outcome(code: i32) -> &'static str {
    match code {
        0 | 4 => "success",
        1 => "failure",
        2 => "usage-error",
        3 => "operational-error",
        _ => "crash",
    }
}

/// Where the session stands after `begin`.
pub struct Session {
    command: &'static str,
    directory: Option<PathBuf>,
    method: Method,
    install_id: Option<String>,
    telemetry_on: bool,
    notice_run: bool,
    version: &'static str,
}

/// How the front at `executable` was installed, from its real path. The path a front was started through can be a
/// link to it: install.sh's `~/.local/bin/erden` or Homebrew's `<prefix>/bin/erden`, which macOS reports as the
/// executable's path. Classified as it stands, such a link names no release root and the install would count as
/// `source`, so it is resolved first, as the Node.js CLI's execPath is.
fn install_method(executable: &Path, version: &str) -> Method {
    let Ok(resolved) = fs::canonicalize(executable) else {
        return Method::Source;
    };
    installation::describe(&installation::Probe {
        executable: &resolved,
        windows: cfg!(windows),
        case_insensitive: cfg!(any(windows, target_os = "macos")),
        environment: &env,
        version,
    })
    .0
}

/// The session of this run, once [`begin_once`] has started it.
static STARTED: std::sync::Mutex<Option<Session>> = std::sync::Mutex::new(None);

/// Starts the session of a run the front answers, once: the CLI's `runCommand` begins it before the command runs, so
/// its first-run notice comes before anything the command writes. A command calls it (through
/// `commands::install::common::commit`) where it decides to answer, before it writes to standard error; `main` calls
/// it for every other answer, before writing the answer. The arguments are the process's, UTF-8 here (dispatch hands
/// any other run to the Node.js CLI).
pub fn begin_once() {
    let mut started = STARTED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if started.is_none() {
        let arguments: Vec<String> = std::env::args_os()
            .skip(1)
            .map(|argument| argument.to_string_lossy().into_owned())
            .collect();
        *started = Some(begin(&arguments, crate::CLI_VERSION));
    }
}

/// The session [`begin_once`] started, starting it now if nothing has yet.
pub fn started() -> Session {
    begin_once();
    STARTED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take()
        .expect("begin_once starts the session")
}

/// `beginSession`: decides telemetry for this run and shows the first-run notice.
fn begin(arguments: &[String], version: &'static str) -> Session {
    let command = command_name(arguments);
    let directory = crate::dirs::state_directory();
    let method = std::env::current_exe()
        .map(|executable| install_method(&executable, version))
        .unwrap_or(Method::Source);
    let mut session = Session {
        command,
        directory: directory.clone(),
        method,
        install_id: None,
        telemetry_on: false,
        notice_run: false,
        version,
    };
    // `interactiveRun`: telemetry is for runs a person is watching. A script, an agent or a pipe neither sends
    // anything nor uses up the first-run notice, and nothing is read or written.
    if !(std::io::stdout().is_terminal() && std::io::stderr().is_terminal() && !in_ci()) {
        session.notice_run = true;
        return session;
    }
    let state_path = directory
        .as_ref()
        .map(|directory| directory.join(TELEMETRY_STATE_FILE));
    let state = state_path.as_deref().and_then(read_telemetry_state);
    let enabled = !opt_out_set(env("DO_NOT_TRACK"))
        && !opt_out_set(env("ERDEN_TELEMETRY_DISABLED"))
        && !in_ci()
        && state.as_ref().is_none_or(|state| state.enabled)
        && method != Method::Source
        && directory.is_some();
    match (&state_path, enabled) {
        (Some(path), true) if state.as_ref().is_none_or(|state| !state.notice_shown) => {
            session.telemetry_on = true;
            session.notice_run = true;
            // A `--json` run waits for a run without it, which shows the notice; until then it keeps nothing either.
            if command != "telemetry" && !arguments.iter().any(|argument| argument == "--json") {
                let mut stderr = std::io::stderr().lock();
                let _ = stderr.write_all(TELEMETRY_NOTICE.as_bytes());
                let _ = stderr.flush();
                let install_id = state
                    .as_ref()
                    .map(|state| state.install_id.clone())
                    .or_else(random_uuid);
                if let Some(install_id) = install_id {
                    let _ = write_state_file(
                        path,
                        &format!(
                            "{{\n    \"schema\": \"erden.telemetry/v1\",\n    \"enabled\": true,\n    \"installId\": \"{install_id}\",\n    \"noticeShown\": true\n}}"
                        ),
                    );
                }
            }
        }
        _ => {
            session.telemetry_on = enabled;
            session.install_id = if enabled {
                state.map(|state| state.install_id)
            } else {
                None
            };
        }
    }
    session
}

/// `queueEvent`.
fn queue_event(path: &Path, body: &str) -> Option<()> {
    let size = fs::metadata(path).map_or(0, |meta| meta.len());
    if size > MAXIMUM_QUEUE_BYTES {
        return None;
    }
    create_private_directory(path.parent()?)?;
    private_file(path, true)?
        .write_all(format!("{body}\n").as_bytes())
        .ok()
}

/// `senderRecentlyStarted`: whether a sender started less than a second ago; records this start when not.
fn sender_recently_started(directory: &Path, now: i64) -> Option<bool> {
    let lock = directory.join(BACKGROUND_LOCK_FILE);
    if let Ok(text) = fs::read_to_string(&lock) {
        let trimmed = text.trim();
        let started = if trimmed.is_empty() {
            0.0
        } else {
            trimmed.parse::<f64>().unwrap_or(f64::NAN)
        };
        let elapsed = now as f64 - started;
        if (0.0..SENDER_INTERVAL_MS).contains(&elapsed) {
            return Some(true);
        }
    }
    private_file(&lock, false)?
        .write_all(now.to_string().as_bytes())
        .ok()?;
    Some(false)
}

impl Session {
    /// `finishSession`, after the command's output: queue the event, print the update notice, start the background
    /// job. `check_path` is the path that answered `erden check` (`native` for the front's own answers), sent only on
    /// a `check` event. Never fails.
    pub fn finish(self, code: i32, duration_ms: f64, check_path: Option<&'static str>) {
        let _ = self.finish_inner(code, duration_ms, check_path);
    }

    fn finish_inner(
        self,
        code: i32,
        duration_ms: f64,
        check_path: Option<&'static str>,
    ) -> Option<()> {
        let directory = self.directory.clone()?;
        if self.notice_run {
            return None;
        }
        let channel = channel(self.version);
        let mut events = None;
        if let (Some(install_id), true) = (&self.install_id, self.command != "telemetry") {
            let mut body = json!({
                "schema": TELEMETRY_EVENT_SCHEMA,
                "installId": install_id,
                "version": self.version,
                "channel": channel,
                "os": platform(),
                "arch": arch(),
                "command": self.command,
                "outcome": outcome(code),
                "durationMs": duration_ms.clamp(0.0, 86_400_000.0).round() as i64,
            });
            if let (Some(path), "check") = (check_path, self.command) {
                body["checkPath"] = json!(path);
            }
            // serde_json keeps insertion order only with a feature this crate does not use: write the event in the
            // order JSON.stringify gives it.
            let body = ordered_event(&body);
            let queue = directory.join(TELEMETRY_QUEUE_FILE);
            if opt_out_set(env("ERDEN_TELEMETRY_DEBUG")) {
                let mut stderr = std::io::stderr().lock();
                let _ = writeln!(stderr, "Erden telemetry (debug, not sent): {body}");
            } else if queue_event(&queue, &body).is_some() {
                let origin = testing_origin(env("ERDEN_TELEMETRY_ORIGIN"), TELEMETRY_ORIGIN);
                events = Some((format!("{origin}/v1/events"), queue));
            }
        }
        let mut update = None;
        let allowed = std::io::stdout().is_terminal()
            && std::io::stderr().is_terminal()
            && !in_ci()
            && !opt_out_set(env("ERDEN_NO_UPDATE_NOTIFIER"))
            && !opt_out_set(env("NO_UPDATE_NOTIFIER"))
            && !opt_out_set(env("DO_NOT_TRACK"));
        if self.method != Method::Source
            && self.command != "upgrade"
            && self.command != "telemetry"
            && allowed
        {
            let path = directory.join(UPDATE_CHECK_FILE);
            let check = read_update_check(&path);
            if let Some(check) = &check
                && let Some(latest) = &check.latest
                && check.channel == channel
                && release_version(self.version).is_some()
                && newer(latest, self.version)
            {
                let mut stderr = std::io::stderr().lock();
                let _ = writeln!(
                    stderr,
                    "Erden {latest} is available (you have {}). Update: {}. Hide this: ERDEN_NO_UPDATE_NOTIFIER=1",
                    self.version,
                    self.method.upgrade_hint()
                );
            }
            let now = now_ms();
            let due = check.as_ref().is_none_or(|check| {
                check.channel != channel
                    || now as f64 - check.checked_at >= UPDATE_CHECK_INTERVAL_MS as f64
            });
            if due {
                let latest = check
                    .as_ref()
                    .filter(|check| check.channel == channel)
                    .and_then(|check| check.latest.clone());
                write_state_file(&path, &update_check_text(now, channel, latest.as_deref()))?;
                let origin = testing_origin(env("ERDEN_RELEASES_ORIGIN"), RELEASES_ORIGIN);
                let url = if self.telemetry_on {
                    format!(
                        "{origin}/updates/{channel}/{}/{}/{}",
                        platform(),
                        arch(),
                        self.version
                    )
                } else {
                    format!("{origin}/updates/{channel}")
                };
                update = Some((url, path, channel));
            }
        }
        if events.is_none() && update.is_none() {
            return None;
        }
        let recent = sender_recently_started(&directory, now_ms())?;
        if update.is_none() && recent {
            return None;
        }
        let mut job = format!(
            "{{\"schema\":\"erden.background-job/v2\",\"userAgent\":{}",
            serde_json::to_string(&user_agent(self.version)).ok()?
        );
        if let Some((url, path)) = &events {
            job.push_str(&format!(
                ",\"events\":{{\"url\":{},\"path\":{}}}",
                serde_json::to_string(url).ok()?,
                serde_json::to_string(path.to_str()?).ok()?
            ));
        }
        if let Some((url, path, channel)) = &update {
            job.push_str(&format!(
                ",\"updateCheck\":{{\"url\":{},\"path\":{},\"channel\":\"{channel}\"}}",
                serde_json::to_string(url).ok()?,
                serde_json::to_string(path.to_str()?).ok()?
            ));
        }
        job.push('}');
        crate::node::spawn_background(BACKGROUND_JOB_ARGUMENT, &base64url(job.as_bytes()))
    }
}

/// The event as `JSON.stringify` writes it: its fields in the order session.ts builds it.
fn ordered_event(body: &Value) -> String {
    let mut out = String::from("{");
    for (index, key) in [
        "schema",
        "installId",
        "version",
        "channel",
        "os",
        "arch",
        "command",
        "outcome",
        "durationMs",
        "checkPath",
    ]
    .iter()
    .enumerate()
    {
        // checkPath is last and only on some events, as session.ts adds it.
        if body.get(key).is_none() {
            continue;
        }
        if index > 0 {
            out.push(',');
        }
        out.push_str(&format!("\"{key}\":{}", body[key]));
    }
    out.push('}');
    out
}

/// update-check.json as updates.ts writes it.
fn update_check_text(now: i64, channel: &str, latest: Option<&str>) -> String {
    let latest = latest.map_or("null".to_owned(), |latest| format!("\"{latest}\""));
    format!(
        "{{\n    \"schema\": \"erden.update-check/v1\",\n    \"checkedAt\": {now},\n    \"channel\": \"{channel}\",\n    \"latest\": {latest}\n}}"
    )
}

fn base64url(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let value = (u32::from(chunk[0]) << 16)
            | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
            | u32::from(*chunk.get(2).unwrap_or(&0));
        let count = chunk.len() + 1;
        for index in 0..count {
            out.push(ALPHABET[((value >> (18 - 6 * index)) & 63) as usize] as char);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{
        base64url, channel, command_name, install_id, newer, ordered_event, testing_origin,
    };

    /// The queued line, as `JSON.stringify` writes session.ts's event: checkPath last, and only when present.
    #[test]
    fn events_are_written_in_the_cli_order() {
        let mut body = serde_json::json!({
            "durationMs": 12,
            "outcome": "success",
            "command": "check",
            "arch": "x64",
            "os": "linux",
            "channel": "stable",
            "version": "0.3.0",
            "installId": "0b0e8c3e-5d0f-4c3e-9a8b-1234567890ab",
            "schema": "erden.telemetry-event/v1",
        });
        let plain = "{\"schema\":\"erden.telemetry-event/v1\",\"installId\":\"0b0e8c3e-5d0f-4c3e-9a8b-1234567890ab\",\"version\":\"0.3.0\",\"channel\":\"stable\",\"os\":\"linux\",\"arch\":\"x64\",\"command\":\"check\",\"outcome\":\"success\",\"durationMs\":12";
        assert_eq!(ordered_event(&body), format!("{plain}}}"));
        body["checkPath"] = serde_json::json!("native");
        assert_eq!(
            ordered_event(&body),
            format!("{plain},\"checkPath\":\"native\"}}")
        );
    }

    #[test]
    fn helpers_match_the_cli() {
        assert_eq!(base64url(b"ab?"), "YWI_");
        assert_eq!(base64url(b"a"), "YQ");
        assert_eq!(channel("0.3.0"), "stable");
        assert_eq!(channel("0.4.0-rc.2"), "canary");
        assert!(newer("0.3.1", "0.3.0"));
        assert!(newer("0.4.0", "0.4.0-rc.3"));
        assert!(!newer("0.4.0-rc.3", "0.4.0"));
        assert!(!newer("0.3.0", "0.3.0"));
        assert!(install_id("0b0e8c3e-5d0f-4c3e-9a8b-1234567890ab"));
        assert!(!install_id("0b0e8c3e-5d0f-3c3e-9a8b-1234567890ab"));
        let fallback = "https://telemetry.erden.sh";
        assert_eq!(
            testing_origin(Some("http://127.0.0.1:8787".into()), fallback),
            "http://127.0.0.1:8787"
        );
        assert_eq!(
            testing_origin(Some("https://t.example".into()), fallback),
            "https://t.example"
        );
        for bad in [
            "http://t.example",
            "https://t.example/",
            "https://T.example",
            "https://t.example:443",
            "x",
        ] {
            assert_eq!(
                testing_origin(Some(bad.into()), fallback),
                fallback,
                "{bad}"
            );
        }
        let arguments = |items: &[&str]| {
            items
                .iter()
                .map(|item| (*item).to_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(command_name(&arguments(&[])), "help");
        assert_eq!(command_name(&arguments(&["-V"])), "version");
        assert_eq!(command_name(&arguments(&["check", "--json"])), "check");
        assert_eq!(command_name(&arguments(&["check-native"])), "unknown");
        assert_eq!(
            command_name(&arguments(&["store", "status"])),
            "store status"
        );
        assert_eq!(command_name(&arguments(&["store", "x"])), "store");
    }

    /// A front started through a link to it (install.sh's `~/.local/bin/erden`) classifies as the release it links to.
    #[cfg(unix)]
    #[test]
    fn a_linked_front_classifies_as_its_release() {
        use std::fs;
        use std::os::unix::fs::symlink;

        use super::install_method;
        use crate::installation::{Method, Probe, describe};

        let base = std::env::temp_dir().join(format!("erden-front-link-{}", std::process::id()));
        let root = base.join("unpacked/erden-0.3.0");
        fs::create_dir_all(root.join("bin")).unwrap();
        fs::create_dir_all(root.join("lib")).unwrap();
        fs::write(root.join("bin/erden"), b"").unwrap();
        fs::write(root.join("lib/erden-node"), b"").unwrap();
        fs::create_dir_all(base.join("local/bin")).unwrap();
        let link = base.join("local/bin/erden");
        symlink(root.join("bin/erden"), &link).unwrap();

        // The link as it stands names no release root: `<base>/local/lib/erden-node` does not exist.
        let unresolved = describe(&Probe {
            executable: &link,
            windows: false,
            case_insensitive: false,
            environment: &|_| None,
            version: "0.3.0",
        })
        .0;
        assert_eq!(unresolved, Method::Source);
        assert_eq!(install_method(&link, "0.3.0"), Method::Archive);
        assert_eq!(
            install_method(&root.join("bin/erden"), "0.3.0"),
            Method::Archive
        );
        assert_eq!(
            install_method(&base.join("local/bin/missing"), "0.3.0"),
            Method::Source
        );
        fs::remove_dir_all(base).unwrap();
    }
}
