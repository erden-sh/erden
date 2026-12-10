//! Std-only client for the resident gate.
//!
//! A hook runs this binary. `--version` does not touch the daemon. One request per
//! connection on a mode-0600 Unix socket. The default frame is binary (`ERD1`). `--wire json`
//! sends one JSON line instead, so the two frames can be timed against each other.
//! A missing daemon is started once. A protocol mismatch restarts the daemon once.
//! If that fails, the process exits 3 and writes no passing report.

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
            let _ = writeln!(io::stderr(), "erden-gatec: {error}");
            3
        }
    };
    std::process::exit(code);
}

fn run() -> io::Result<i32> {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("--bench-wire") {
        return bench_wire();
    }
    let (wire, args) = split_wire(&args)?;
    match args.first().map(String::as_str) {
        Some("--version") | Some("-V") | Some("version") => {
            io::stdout().write_all(CLI_VERSION.as_bytes())?;
            Ok(0)
        }
        Some("--daemon-start") => {
            ensure_daemon(&args[1..])?;
            Ok(0)
        }
        Some("--daemon-stop") => {
            stop_daemon();
            Ok(0)
        }
        _ => roundtrip(wire, &args),
    }
}

fn split_wire(args: &[String]) -> io::Result<(Wire, Vec<String>)> {
    let mut wire = Wire::Binary;
    let mut rest = Vec::new();
    let mut index = 0;
    while index < args.len() {
        if args[index] == "--wire" {
            let name = args.get(index + 1).ok_or_else(|| {
                io::Error::new(ErrorKind::InvalidInput, "--wire needs bin or json")
            })?;
            wire = match name.as_str() {
                "bin" | "binary" => Wire::Binary,
                "json" => Wire::Json,
                other => {
                    return Err(io::Error::new(
                        ErrorKind::InvalidInput,
                        format!("unknown wire {other}"),
                    ));
                }
            };
            index += 2;
        } else {
            rest.push(args[index].clone());
            index += 1;
        }
    }
    Ok((wire, rest))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Wire {
    Binary,
    Json,
}

fn roundtrip(wire: Wire, args: &[String]) -> io::Result<i32> {
    let socket = socket_path()?;
    if connect(&socket).is_err() {
        ensure_daemon(&[])?;
    }
    let response = exchange(&socket, wire, args)?;
    if response.version != PROTOCOL {
        stop_daemon();
        let _ = fs::remove_file(&socket);
        ensure_daemon(&[])?;
        let second = exchange(&socket, wire, args)?;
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

fn exchange(socket: &Path, wire: Wire, args: &[String]) -> io::Result<Response> {
    let mut stream = connect(socket).map_err(|error| {
        io::Error::new(
            ErrorKind::ConnectionRefused,
            format!("daemon not accepting connections ({error})"),
        )
    })?;
    stream.set_read_timeout(Some(IO_TIMEOUT))?;
    stream.set_write_timeout(Some(IO_TIMEOUT))?;
    write_request(&mut stream, wire, args)?;
    read_response(&mut stream, wire)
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

fn write_request(stream: &mut UnixStream, wire: Wire, args: &[String]) -> io::Result<()> {
    let cwd = env::current_dir()?;
    let cwd = cwd.to_string_lossy();
    match wire {
        Wire::Binary => {
            stream.write_all(MAGIC)?;
            stream.write_all(&PROTOCOL.to_le_bytes())?;
            write_blob(stream, cwd.as_bytes())?;
            write_u32(stream, args.len() as u32)?;
            for arg in args {
                write_blob(stream, arg.as_bytes())?;
            }
            write_u32(stream, 0)?;
        }
        Wire::Json => {
            let mut body = String::from("{\"v\":1,\"cwd\":");
            body.push_str(&json_string(&cwd));
            body.push_str(",\"args\":[");
            for (index, arg) in args.iter().enumerate() {
                if index > 0 {
                    body.push(',');
                }
                body.push_str(&json_string(arg));
            }
            body.push_str("]}\n");
            stream.write_all(body.as_bytes())?;
        }
    }
    stream.flush()
}

fn read_response(stream: &mut UnixStream, wire: Wire) -> io::Result<Response> {
    match wire {
        Wire::Binary => read_binary(stream),
        Wire::Json => read_json(stream),
    }
}

fn read_binary(stream: &mut UnixStream) -> io::Result<Response> {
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
        return Err(io::Error::new(
            ErrorKind::InvalidData,
            "daemon frame is too large",
        ));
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

fn read_json(stream: &mut UnixStream) -> io::Result<Response> {
    let mut line = Vec::new();
    let mut byte = [0u8; 1];
    loop {
        stream.read_exact(&mut byte)?;
        if byte[0] == b'\n' {
            break;
        }
        if line.len() > 32 * 1024 * 1024 {
            return Err(io::Error::new(
                ErrorKind::InvalidData,
                "json response is too large",
            ));
        }
        line.push(byte[0]);
    }
    let text = std::str::from_utf8(&line)
        .map_err(|_| io::Error::new(ErrorKind::InvalidData, "json response is not utf-8"))?;
    parse_json_response(text)
        .ok_or_else(|| io::Error::new(ErrorKind::InvalidData, "json response is not a gate frame"))
}

fn parse_json_response(text: &str) -> Option<Response> {
    let mut scan = Scan {
        bytes: text.as_bytes(),
        index: 0,
    };
    scan.skip();
    scan.eat(b'{')?;
    let mut version = None;
    let mut exit = None;
    let mut stdout = None;
    let mut stderr = None;
    loop {
        scan.skip();
        if scan.peek() == Some(b'}') {
            scan.index += 1;
            break;
        }
        let key = scan.string()?;
        scan.skip();
        scan.eat(b':')?;
        scan.skip();
        match key.as_str() {
            "v" => version = Some(scan.u32()?),
            "exit" => exit = Some(scan.i32()?),
            "stdout" => stdout = Some(scan.string_bytes()?),
            "stderr" => stderr = Some(scan.string_bytes()?),
            _ => return None,
        }
        scan.skip();
        if scan.peek() == Some(b',') {
            scan.index += 1;
            continue;
        }
    }
    scan.skip();
    if scan.index != scan.bytes.len() {
        return None;
    }
    Some(Response {
        version: version?,
        exit: exit?,
        stdout: stdout?,
        stderr: stderr?,
    })
}

struct Scan<'a> {
    bytes: &'a [u8],
    index: usize,
}

impl Scan<'_> {
    fn skip(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\r')) {
            self.index += 1;
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.index).copied()
    }

    fn eat(&mut self, expected: u8) -> Option<()> {
        if self.peek() == Some(expected) {
            self.index += 1;
            Some(())
        } else {
            None
        }
    }

    fn u32(&mut self) -> Option<u32> {
        let number = self.i64()?;
        u32::try_from(number).ok()
    }

    fn i32(&mut self) -> Option<i32> {
        let number = self.i64()?;
        i32::try_from(number).ok()
    }

    fn i64(&mut self) -> Option<i64> {
        let start = self.index;
        if self.peek() == Some(b'-') {
            self.index += 1;
        }
        let digits = self.index;
        while matches!(self.peek(), Some(b'0'..=b'9')) {
            self.index += 1;
        }
        if self.index == digits {
            return None;
        }
        std::str::from_utf8(&self.bytes[start..self.index])
            .ok()?
            .parse()
            .ok()
    }

    fn string(&mut self) -> Option<String> {
        String::from_utf8(self.string_bytes()?).ok()
    }

    fn string_bytes(&mut self) -> Option<Vec<u8>> {
        self.eat(b'"')?;
        let mut out = Vec::new();
        loop {
            let byte = self.bytes.get(self.index).copied()?;
            self.index += 1;
            match byte {
                b'"' => return Some(out),
                b'\\' => {
                    let escaped = self.bytes.get(self.index).copied()?;
                    self.index += 1;
                    match escaped {
                        b'"' => out.push(b'"'),
                        b'\\' => out.push(b'\\'),
                        b'/' => out.push(b'/'),
                        b'n' => out.push(b'\n'),
                        b'r' => out.push(b'\r'),
                        b't' => out.push(b'\t'),
                        b'u' => {
                            let hex = self.bytes.get(self.index..self.index + 4)?;
                            self.index += 4;
                            let text = std::str::from_utf8(hex).ok()?;
                            let code = u32::from_str_radix(text, 16).ok()?;
                            let ch = char::from_u32(code)?;
                            let mut buf = [0u8; 4];
                            out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
                        }
                        _ => return None,
                    }
                }
                other => out.push(other),
            }
        }
    }
}

fn json_string(text: &str) -> String {
    let mut out = String::from("\"");
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            ch if (ch as u32) < 0x20 => out.push_str(&format!("\\u{code:04x}", code = ch as u32)),
            ch => out.push(ch),
        }
    }
    out.push('"');
    out
}

fn write_u32(stream: &mut UnixStream, value: u32) -> io::Result<()> {
    stream.write_all(&value.to_le_bytes())
}

fn write_blob(stream: &mut UnixStream, bytes: &[u8]) -> io::Result<()> {
    if bytes.len() > 1024 * 1024 {
        return Err(io::Error::new(
            ErrorKind::InvalidInput,
            "frame field exceeds 1 MiB",
        ));
    }
    write_u32(stream, bytes.len() as u32)?;
    stream.write_all(bytes)
}

fn connect(path: &Path) -> io::Result<UnixStream> {
    UnixStream::connect(path)
}

fn ensure_daemon(extra: &[String]) -> io::Result<()> {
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
    let gate = gate_bin()?;
    let log_path = socket.with_extension("log");
    let log = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(&log_path)?;
    let mut command = Command::new(&gate);
    command
        .arg("daemon")
        .arg("--socket")
        .arg(&socket)
        .args(extra)
        .stdin(Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log)
        .process_group(0);
    command.spawn()?;
    let started = Instant::now();
    loop {
        if connect(&socket).is_ok() {
            return Ok(());
        }
        if started.elapsed() > READY_WAIT {
            stop_daemon();
            return Err(io::Error::new(
                ErrorKind::TimedOut,
                format!(
                    "daemon did not listen on {} within 30s; see {}",
                    socket.display(),
                    log_path.display()
                ),
            ));
        }
        thread::sleep(Duration::from_millis(1));
    }
}

fn stop_daemon() {
    let Ok(socket) = socket_path() else {
        return;
    };
    if let Ok(mut stream) = connect(&socket) {
        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
        let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
        let _ = write_request(&mut stream, Wire::Binary, &["--shutdown".to_owned()]);
        let _ = read_binary(&mut stream);
    }
    let pid_path = socket.with_extension("pid");
    if let Ok(text) = fs::read_to_string(&pid_path) {
        if let Ok(pid) = text.trim().parse::<i32>() {
            let started = Instant::now();
            while started.elapsed() < Duration::from_secs(2) && pid_alive(pid) {
                thread::sleep(Duration::from_millis(10));
            }
            if pid_alive(pid) && pid_is_gate(pid) {
                signal(pid, 15);
                let started = Instant::now();
                while started.elapsed() < Duration::from_secs(1) && pid_alive(pid) {
                    thread::sleep(Duration::from_millis(10));
                }
                if pid_alive(pid) {
                    signal(pid, 9);
                }
            }
        }
    }
    let _ = fs::remove_file(&socket);
    let _ = fs::remove_file(pid_path);
}

fn pid_is_gate(pid: i32) -> bool {
    fs::read(format!("/proc/{pid}/cmdline"))
        .map(|bytes| {
            let text = String::from_utf8_lossy(&bytes);
            text.contains("erden-gate") && text.contains("daemon")
        })
        .unwrap_or(false)
}

fn pid_alive(pid: i32) -> bool {
    Path::new(&format!("/proc/{pid}")).exists()
}

fn signal(pid: i32, sig: i32) {
    unsafe extern "C" {
        fn kill(pid: i32, sig: i32) -> i32;
    }
    unsafe { kill(pid, sig) };
}

fn socket_path() -> io::Result<PathBuf> {
    if let Some(dir) = env::var_os("ERDEN_BENCH_RUN_DIR") {
        return Ok(PathBuf::from(dir).join("resident.sock"));
    }
    if let Some(dir) = env::var_os("XDG_RUNTIME_DIR") {
        return Ok(PathBuf::from(dir).join("erden").join("resident.sock"));
    }
    let home =
        env::var_os("HOME").ok_or_else(|| io::Error::new(ErrorKind::NotFound, "HOME is unset"))?;
    Ok(PathBuf::from(home)
        .join(".erden")
        .join("run")
        .join("resident.sock"))
}

fn gate_bin() -> io::Result<PathBuf> {
    if let Some(path) = env::var_os("ERDEN_GATE_BIN") {
        return Ok(PathBuf::from(path));
    }
    let exe = env::current_exe()?;
    let profile = if exe.to_string_lossy().contains("/release/") {
        "release"
    } else {
        "debug"
    };
    let mut dir = exe.parent().map(Path::to_path_buf);
    while let Some(current) = dir {
        for candidate in [
            current.join(format!("target/{profile}/erden-gate")),
            current.join(format!("native-gate/target/{profile}/erden-gate")),
        ] {
            if candidate.is_file() {
                return Ok(candidate);
            }
        }
        dir = current.parent().map(Path::to_path_buf);
    }
    Err(io::Error::new(
        ErrorKind::NotFound,
        "cannot find erden-gate beside the client",
    ))
}

fn bench_wire() -> io::Result<i32> {
    let mut payload = Vec::new();
    while payload.len() < 32 * 1024 {
        payload.extend_from_slice(b"{\"name\":\"a\\\"b\"}\n");
    }
    let response = Response {
        version: PROTOCOL,
        exit: 0,
        stdout: payload,
        stderr: b"note\n".to_vec(),
    };
    for (name, wire) in [("bin", Wire::Binary), ("json", Wire::Json)] {
        let mut samples = Vec::new();
        for _ in 0..51 {
            let started = Instant::now();
            let (mut left, mut right) = UnixStream::pair()?;
            write_frame(&mut left, wire, &response)?;
            let got = read_response(&mut right, wire)?;
            if got.stdout != response.stdout || got.stderr != response.stderr || got.exit != 0 {
                return Err(io::Error::new(
                    ErrorKind::InvalidData,
                    "wire roundtrip mismatch",
                ));
            }
            samples.push(started.elapsed().as_micros());
        }
        samples.sort_unstable();
        println!(
            "wire\t{name}\tbytes={}\tp50_us={}",
            response.stdout.len() + response.stderr.len(),
            samples[samples.len() / 2]
        );
    }
    Ok(0)
}

fn write_frame(stream: &mut UnixStream, wire: Wire, response: &Response) -> io::Result<()> {
    match wire {
        Wire::Binary => {
            stream.write_all(MAGIC)?;
            stream.write_all(&response.version.to_le_bytes())?;
            stream.write_all(&response.exit.to_le_bytes())?;
            stream.write_all(&(response.stdout.len() as u32).to_le_bytes())?;
            stream.write_all(&(response.stderr.len() as u32).to_le_bytes())?;
            stream.write_all(&response.stdout)?;
            stream.write_all(&response.stderr)?;
        }
        Wire::Json => {
            let mut body = String::from("{\"v\":");
            body.push_str(&response.version.to_string());
            body.push_str(",\"exit\":");
            body.push_str(&response.exit.to_string());
            body.push_str(",\"stdout\":");
            body.push_str(&json_string(&String::from_utf8_lossy(&response.stdout)));
            body.push_str(",\"stderr\":");
            body.push_str(&json_string(&String::from_utf8_lossy(&response.stderr)));
            body.push_str("}\n");
            stream.write_all(body.as_bytes())?;
        }
    }
    stream.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_response_roundtrip_keeps_quotes_and_newlines() {
        let text =
            "{\"v\":1,\"exit\":1,\"stdout\":\"{\\\"k\\\":\\\"v\\\"}\\n\",\"stderr\":\"no\\n\"}";
        let parsed = parse_json_response(text).expect("parse");
        assert_eq!(parsed.version, 1);
        assert_eq!(parsed.exit, 1);
        assert_eq!(parsed.stdout, b"{\"k\":\"v\"}\n");
        assert_eq!(parsed.stderr, b"no\n");
    }
}
