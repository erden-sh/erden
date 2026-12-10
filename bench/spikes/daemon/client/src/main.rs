//! Native client for the warm `erden check` daemon.
//!
//! The hook runs this binary. It speaks one request per connection on a Unix socket.
//! `--version` does not touch the daemon: the golden floor is the CLI version line.
//! A missing, crashed, or protocol-mismatched daemon is started once; if that fails
//! the process exits 3 and prints no passing report.

use std::env;
use std::fs;
use std::io::{self, ErrorKind, Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

const PROTOCOL: u32 = 1;
const MAGIC: &[u8; 4] = b"ERD1";
const CLI_VERSION: &str = "0.2.2\n";
const READY_WAIT: Duration = Duration::from_secs(30);
const IO_TIMEOUT: Duration = Duration::from_secs(120);

fn main() {
    let code = match run() {
        Ok(code) => code,
        Err(error) => {
            let _ = writeln!(io::stderr(), "erden-check: {error}");
            3
        }
    };
    std::process::exit(code);
}

fn run() -> io::Result<i32> {
    let args: Vec<String> = env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("--version") | Some("-V") | Some("version") => {
            io::stdout().write_all(CLI_VERSION.as_bytes())?;
            Ok(0)
        }
        Some("--daemon-start") => {
            ensure_daemon()?;
            Ok(0)
        }
        Some("--daemon-stop") => {
            stop_daemon();
            Ok(0)
        }
        _ => roundtrip(&args),
    }
}

fn roundtrip(args: &[String]) -> io::Result<i32> {
    let socket = socket_path()?;
    if connect(&socket).is_err() {
        ensure_daemon()?;
    }
    let mut stream = connect(&socket).map_err(|error| {
        io::Error::new(
            ErrorKind::ConnectionRefused,
            format!("daemon not accepting connections ({error})"),
        )
    })?;
    stream.set_read_timeout(Some(IO_TIMEOUT))?;
    stream.set_write_timeout(Some(IO_TIMEOUT))?;
    write_request(&mut stream, args)?;
    let response = read_response(&mut stream)?;
    if response.version != PROTOCOL {
        stop_daemon();
        let _ = fs::remove_file(&socket);
        ensure_daemon()?;
        let mut retry = connect(&socket)?;
        retry.set_read_timeout(Some(IO_TIMEOUT))?;
        retry.set_write_timeout(Some(IO_TIMEOUT))?;
        write_request(&mut retry, args)?;
        let second = read_response(&mut retry)?;
        if second.version != PROTOCOL {
            return Err(io::Error::new(
                ErrorKind::InvalidData,
                format!("daemon protocol {} is not {PROTOCOL}", second.version),
            ));
        }
        return finish(second);
    }
    finish(response)
}

fn finish(response: Response) -> io::Result<i32> {
    io::stdout().write_all(&response.stdout)?;
    io::stderr().write_all(&response.stderr)?;
    if !(0..=255).contains(&response.exit) {
        return Err(io::Error::new(
            ErrorKind::InvalidData,
            format!("daemon exit {} is outside 0..=255", response.exit),
        ));
    }
    Ok(response.exit)
}

struct Response {
    version: u32,
    exit: i32,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

fn write_request(stream: &mut UnixStream, args: &[String]) -> io::Result<()> {
    let cwd = env::current_dir()?;
    let cwd = cwd.to_string_lossy();
    let env_pairs = forwarded_env();
    stream.write_all(MAGIC)?;
    stream.write_all(&PROTOCOL.to_le_bytes())?;
    write_blob(stream, cwd.as_bytes())?;
    write_u32(stream, args.len() as u32)?;
    for arg in args {
        write_blob(stream, arg.as_bytes())?;
    }
    write_u32(stream, env_pairs.len() as u32)?;
    for (key, value) in env_pairs {
        write_blob(stream, key.as_bytes())?;
        write_blob(stream, value.as_bytes())?;
    }
    stream.flush()
}

fn forwarded_env() -> Vec<(String, String)> {
    let mut pairs = Vec::new();
    for (key, value) in env::vars() {
        if key.starts_with("ERDEN_")
            && !key.starts_with("ERDEN_BENCH_")
            && !key.starts_with("ERDEN_CHECKD")
            && key != "ERDEN_NODE"
        {
            pairs.push((key, value));
        }
    }
    pairs.sort();
    pairs
}

fn read_response(stream: &mut UnixStream) -> io::Result<Response> {
    let mut header = [0u8; 20];
    stream.read_exact(&mut header)?;
    if &header[0..4] != MAGIC {
        return Err(io::Error::new(ErrorKind::InvalidData, "bad daemon magic"));
    }
    let version = u32::from_le_bytes(header[4..8].try_into().unwrap());
    let exit = i32::from_le_bytes(header[8..12].try_into().unwrap());
    let stdout_len = u32::from_le_bytes(header[12..16].try_into().unwrap());
    let stderr_len = u32::from_le_bytes(header[16..20].try_into().unwrap());
    if stdout_len > 32 * 1024 * 1024 || stderr_len > 32 * 1024 * 1024 {
        return Err(io::Error::new(ErrorKind::InvalidData, "daemon frame is too large"));
    }
    let mut stdout = vec![0u8; stdout_len as usize];
    let mut stderr = vec![0u8; stderr_len as usize];
    stream.read_exact(&mut stdout)?;
    stream.read_exact(&mut stderr)?;
    Ok(Response {
        version,
        exit,
        stdout,
        stderr,
    })
}

fn write_u32(stream: &mut UnixStream, value: u32) -> io::Result<()> {
    stream.write_all(&value.to_le_bytes())
}

fn write_blob(stream: &mut UnixStream, bytes: &[u8]) -> io::Result<()> {
    if bytes.len() > 1024 * 1024 {
        return Err(io::Error::new(ErrorKind::InvalidInput, "frame field exceeds 1 MiB"));
    }
    write_u32(stream, bytes.len() as u32)?;
    stream.write_all(bytes)
}

fn connect(path: &Path) -> io::Result<UnixStream> {
    UnixStream::connect(path)
}

fn ensure_daemon() -> io::Result<()> {
    let socket = socket_path()?;
    if connect(&socket).is_ok() {
        return Ok(());
    }
    let _ = fs::remove_file(&socket);
    if let Some(parent) = socket.parent() {
        fs::create_dir_all(parent)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
        }
    }
    let repo = repo_root()?;
    let script = repo.join("bench/spikes/daemon/checkd.mjs");
    let node = find_node()?;
    let log_path = socket.with_extension("log");
    let log = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(&log_path)?;
    let mut command = Command::new(&node);
    command
        .arg(&script)
        .env("ERDEN_CHECKD_SOCKET", &socket)
        .env("ERDEN_CHECKD_REPO", &repo)
        .stdin(Stdio::null())
        .stdout(Stdio::from(log.try_clone()?))
        .stderr(Stdio::from(log))
        .process_group(0);
    let child = command.spawn()?;
    // The child is its own process group so the setup command's exit does not
    // deliver SIGHUP to it. Its pid is whatever the daemon writes; this pid is
    // the node process we just spawned.
    let _ = child.id();
    let started = Instant::now();
    loop {
        if connect(&socket).is_ok() {
            return Ok(());
        }
        if started.elapsed() > READY_WAIT {
            stop_daemon();
            return Err(io::Error::new(
                ErrorKind::TimedOut,
                format!("daemon did not listen on {} within 30s; see {}", socket.display(), log_path.display()),
            ));
        }
        thread::sleep(Duration::from_millis(1));
    }
}

fn stop_daemon() {
    let Ok(socket) = socket_path() else {
        return;
    };
    let pid_path = socket.with_extension("pid");
    if let Ok(text) = fs::read_to_string(&pid_path) {
        if let Ok(pid) = text.trim().parse::<i32>() {
            if pid_is_checkd(pid) {
                let _ = signal(pid, "TERM");
                let started = Instant::now();
                while started.elapsed() < Duration::from_secs(2) && pid_is_alive(pid) {
                    thread::sleep(Duration::from_millis(10));
                }
                if pid_is_alive(pid) {
                    let _ = signal(pid, "KILL");
                }
            }
        }
    }
    let _ = fs::remove_file(&socket);
    let _ = fs::remove_file(pid_path);
}

fn pid_is_checkd(pid: i32) -> bool {
    fs::read(format!("/proc/{pid}/cmdline"))
        .map(|bytes| String::from_utf8_lossy(&bytes).contains("checkd.mjs"))
        .unwrap_or(false)
}

fn pid_is_alive(pid: i32) -> bool {
    Path::new(&format!("/proc/{pid}")).exists()
}

fn signal(pid: i32, name: &str) -> bool {
    Command::new("kill")
        .arg(format!("-{name}"))
        .arg(pid.to_string())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

fn socket_path() -> io::Result<PathBuf> {
    if let Some(dir) = env::var_os("ERDEN_BENCH_RUN_DIR") {
        return Ok(PathBuf::from(dir).join("checkd.sock"));
    }
    if let Some(dir) = env::var_os("XDG_RUNTIME_DIR") {
        return Ok(PathBuf::from(dir).join("erden").join("checkd.sock"));
    }
    let home = env::var_os("HOME").ok_or_else(|| io::Error::new(ErrorKind::NotFound, "HOME is unset"))?;
    Ok(PathBuf::from(home).join(".erden").join("run").join("checkd.sock"))
}

fn repo_root() -> io::Result<PathBuf> {
    if let Some(root) = env::var_os("ERDEN_CHECKD_REPO") {
        return Ok(PathBuf::from(root));
    }
    let mut dir = env::current_exe()?;
    loop {
        if dir.join("apps/cli/dist/bin.js").is_file() && dir.join("bench/spikes/daemon/checkd.mjs").is_file() {
            return Ok(dir);
        }
        if !dir.pop() {
            break;
        }
    }
    Err(io::Error::new(
        ErrorKind::NotFound,
        "cannot find the erden checkout from the client binary",
    ))
}

fn find_node() -> io::Result<PathBuf> {
    if let Some(node) = env::var_os("ERDEN_NODE") {
        return Ok(PathBuf::from(node));
    }
    let path = env::var_os("PATH").unwrap_or_default();
    for dir in env::split_paths(&path) {
        let candidate = dir.join("node");
        if candidate.is_file() {
            return Ok(candidate);
        }
    }
    Err(io::Error::new(ErrorKind::NotFound, "node is not on PATH"))
}
