//! Resident gate. One process keeps each project's normalized graph, provenance, closure,
//! and shape results in an LRU. File-watch silence is tier 1. Anything doubtful recomputes.
//! Disk is only an optional cold-start seed, written on shutdown, never on the hot path.

use std::collections::{HashMap, VecDeque};
use std::fs;
use std::io::{Read, Write};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::os::unix::io::AsRawFd;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

use crate::codec::{self, SeedFormat, value_bytes};
use crate::gate::{self, Output, REASONER_PIN, Refusal, SHACL_PIN};
use crate::prov;
use crate::store::{self, Mem};
use crate::watch::Watch;

const PROTOCOL: u32 = 1;
const MAGIC: &[u8; 4] = b"ERD1";
const DEFAULT_BUDGET: usize = 256 * 1024 * 1024;

static STOP: AtomicBool = AtomicBool::new(false);

struct PinStamp {
    reasoner_len: u64,
    reasoner_mtime: i64,
    reasoner_mtime_nsec: i64,
    shacl_len: u64,
    shacl_mtime: i64,
    shacl_mtime_nsec: i64,
}

impl PartialEq for PinStamp {
    fn eq(&self, other: &Self) -> bool {
        self.reasoner_len == other.reasoner_len
            && self.reasoner_mtime == other.reasoner_mtime
            && self.reasoner_mtime_nsec == other.reasoner_mtime_nsec
            && self.shacl_len == other.shacl_len
            && self.shacl_mtime == other.shacl_mtime
            && self.shacl_mtime_nsec == other.shacl_mtime_nsec
    }
}

static PINS: Mutex<Option<PinStamp>> = Mutex::new(None);

#[derive(Default)]
struct Stats {
    watch_hits: u64,
    meta_hits: u64,
    recomputes: u64,
    evictions: u64,
}

struct Entry {
    dir: PathBuf,
    mem: Mem,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    code: i32,
    ready: bool,
    confirmed: bool,
    watch: Option<Watch>,
    bytes: usize,
}

pub struct Session {
    entries: HashMap<String, Entry>,
    order: VecDeque<String>,
    budget: usize,
    used: usize,
    placeholder: PathBuf,
    stats: Stats,
    seed_path: Option<PathBuf>,
    seed_format: SeedFormat,
}

pub fn serve(args: &[String]) -> i32 {
    match parse_serve(args) {
        Ok(config) => run(config),
        Err(message) => {
            eprintln!("erden-gate: {message}");
            2
        }
    }
}

struct ServeConfig {
    socket: PathBuf,
    budget: usize,
    seed: Option<PathBuf>,
    format: SeedFormat,
}

fn parse_serve(args: &[String]) -> Result<ServeConfig, String> {
    let mut socket = None;
    let mut budget = DEFAULT_BUDGET;
    let mut seed = None;
    let mut format = SeedFormat::Json;
    let mut index = 0;
    while index < args.len() {
        let arg = args[index].as_str();
        let next = || {
            args.get(index + 1)
                .cloned()
                .ok_or_else(|| format!("missing value for {arg}"))
        };
        match arg {
            "--socket" => {
                socket = Some(PathBuf::from(next()?));
                index += 2;
            }
            "--budget" => {
                budget = next()?
                    .parse::<usize>()
                    .map_err(|_| "budget is not a byte count".to_owned())?;
                index += 2;
            }
            "--seed" => {
                seed = Some(PathBuf::from(next()?));
                index += 2;
            }
            "--seed-format" => {
                format = match next()?.as_str() {
                    "json" => SeedFormat::Json,
                    "bin" | "binary" => SeedFormat::Binary,
                    other => return Err(format!("unknown seed format {other}")),
                };
                index += 2;
            }
            other => return Err(format!("unknown daemon flag {other}")),
        }
    }
    let socket = socket.ok_or_else(|| "daemon needs --socket".to_owned())?;
    Ok(ServeConfig {
        socket,
        budget,
        seed,
        format,
    })
}

fn run(config: ServeConfig) -> i32 {
    if let Some(parent) = config.socket.parent() {
        if fs::create_dir_all(parent).is_err() {
            eprintln!("erden-gate: cannot create {}", parent.display());
            return 3;
        }
        let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
    }
    let _ = fs::remove_file(&config.socket);
    let listener = match UnixListener::bind(&config.socket) {
        Ok(listener) => listener,
        Err(error) => {
            eprintln!(
                "erden-gate: cannot listen on {}: {error}",
                config.socket.display()
            );
            return 3;
        }
    };
    let _ = fs::set_permissions(&config.socket, fs::Permissions::from_mode(0o600));
    if listener.set_nonblocking(true).is_err() {
        eprintln!("erden-gate: cannot set the socket nonblocking");
        return 3;
    }
    let pid_path = config.socket.with_extension("pid");
    if fs::write(&pid_path, format!("{}\n", std::process::id())).is_err() {
        eprintln!("erden-gate: cannot write {}", pid_path.display());
        return 3;
    }
    let _ = fs::set_permissions(&pid_path, fs::Permissions::from_mode(0o600));

    let mut session = Session::open(config.budget, config.seed.clone(), config.format);
    if let Some(path) = &config.seed {
        match fs::read(path) {
            Ok(bytes) => {
                if session.import_seed(&bytes) {
                    eprintln!(
                        "erden-gate: seed loaded entries={} bytes={}",
                        session.entries.len(),
                        bytes.len()
                    );
                } else {
                    eprintln!("erden-gate: seed rejected, cache empty");
                    session.clear();
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                eprintln!("erden-gate: seed unreadable ({error}), cache empty");
            }
        }
    }

    let fd = listener.as_raw_fd();
    while !STOP.load(Ordering::Relaxed) && config.socket.exists() {
        if !wait_for(fd) {
            continue;
        }
        if STOP.load(Ordering::Relaxed) {
            break;
        }
        match listener.accept() {
            Ok((mut stream, _)) => handle(&mut stream, &mut session),
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {}
            Err(error) => {
                eprintln!("erden-gate: accept failed: {error}");
                break;
            }
        }
    }
    session.write_seed();
    write_summary(&config.socket, &session);
    let _ = fs::remove_file(&config.socket);
    let _ = fs::remove_file(&pid_path);
    0
}

fn wait_for(fd: i32) -> bool {
    #[repr(C)]
    struct PollFd {
        fd: i32,
        events: i16,
        revents: i16,
    }
    unsafe extern "C" {
        fn poll(fds: *mut PollFd, nfds: usize, timeout: i32) -> i32;
    }
    let mut pollfd = PollFd {
        fd,
        events: 1,
        revents: 0,
    };
    let result = unsafe { poll(&mut pollfd, 1, 200) };
    result > 0
}

fn handle(stream: &mut UnixStream, session: &mut Session) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(120)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(120)));
    let request = match read_request(stream) {
        Ok(request) => request,
        Err(error) => {
            let _ = write_frame(
                stream,
                Wire::Binary,
                &refused(&format!("erden-gate: {error}")),
            );
            return;
        }
    };
    if request.version != PROTOCOL {
        let _ = write_frame(
            stream,
            request.wire,
            &refused("erden-gate: protocol mismatch"),
        );
        return;
    }
    if request.args == ["--shutdown"] {
        session.write_seed();
        STOP.store(true, Ordering::Relaxed);
        let _ = write_frame(stream, request.wire, &Output {
            stdout: Vec::new(),
            stderr: Vec::new(),
            code: 0,
        });
        return;
    }
    if std::env::set_current_dir(&request.cwd).is_err() {
        let _ = write_frame(
            stream,
            request.wire,
            &refused("erden-gate: cannot enter the request directory"),
        );
        return;
    }
    let output = match gate::parse_args(&request.args) {
        Ok(gate::Args::Version) => gate::version(),
        Ok(gate::Args::Proto(_)) => Output {
            stdout: Vec::new(),
            stderr: b"erden-gate: the proto bench is not a daemon request\n".to_vec(),
            code: 2,
        },
        Ok(gate::Args::Check(dir)) => match session.check(&dir) {
            Ok(output) => output,
            Err(error) => refused(&error.message),
        },
        Err(error) => Output {
            stdout: Vec::new(),
            stderr: format!("{}\n", error.message).into_bytes(),
            code: error.code,
        },
    };
    if output.code == 3 {
        // A toolchain or protocol failure must not be replayed as a pass.
    }
    let _ = write_frame(stream, request.wire, &output);
}

fn refused(message: &str) -> Output {
    Output {
        stdout: Vec::new(),
        stderr: format!("{message}\n").into_bytes(),
        code: 3,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Wire {
    Binary,
    Json,
}

struct Request {
    version: u32,
    wire: Wire,
    cwd: PathBuf,
    args: Vec<String>,
}

fn read_request(stream: &mut UnixStream) -> std::io::Result<Request> {
    let mut first = [0u8; 1];
    stream.read_exact(&mut first)?;
    if first[0] == b'{' {
        let mut line = vec![b'{'];
        let mut byte = [0u8; 1];
        loop {
            stream.read_exact(&mut byte)?;
            if byte[0] == b'\n' {
                break;
            }
            if line.len() > 1024 * 1024 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "json request is too large",
                ));
            }
            line.push(byte[0]);
        }
        let value: Value = serde_json::from_slice(&line).map_err(|error| {
            std::io::Error::new(std::io::ErrorKind::InvalidData, error.to_string())
        })?;
        if value["v"] != 1 {
            return Ok(Request {
                version: value["v"].as_u64().unwrap_or(0) as u32,
                wire: Wire::Json,
                cwd: PathBuf::new(),
                args: Vec::new(),
            });
        }
        let cwd = value["cwd"].as_str().unwrap_or("").to_owned();
        let args = value["args"]
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| item.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();
        Ok(Request {
            version: PROTOCOL,
            wire: Wire::Json,
            cwd: PathBuf::from(cwd),
            args,
        })
    } else if first[0] == b'E' {
        let mut header = [0u8; 7];
        stream.read_exact(&mut header)?;
        if &header[0..3] != b"RD1" {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "bad daemon magic",
            ));
        }
        let version = u32::from_le_bytes(header[3..7].try_into().unwrap());
        let cwd = read_blob(stream)?;
        let argc = read_u32(stream)?;
        let mut args = Vec::new();
        for _ in 0..argc {
            args.push(String::from_utf8_lossy(&read_blob(stream)?).into_owned());
        }
        let envc = read_u32(stream)?;
        for _ in 0..envc {
            let _ = read_blob(stream)?;
            let _ = read_blob(stream)?;
        }
        Ok(Request {
            version,
            wire: Wire::Binary,
            cwd: PathBuf::from(String::from_utf8_lossy(&cwd).into_owned()),
            args,
        })
    } else {
        Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "unrecognized request",
        ))
    }
}

fn read_u32(stream: &mut UnixStream) -> std::io::Result<u32> {
    let mut buf = [0u8; 4];
    stream.read_exact(&mut buf)?;
    Ok(u32::from_le_bytes(buf))
}

fn read_blob(stream: &mut UnixStream) -> std::io::Result<Vec<u8>> {
    let len = read_u32(stream)? as usize;
    if len > 32 * 1024 * 1024 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "frame field is too large",
        ));
    }
    let mut buf = vec![0u8; len];
    stream.read_exact(&mut buf)?;
    Ok(buf)
}

fn write_frame(stream: &mut UnixStream, wire: Wire, output: &Output) -> std::io::Result<()> {
    match wire {
        Wire::Binary => {
            stream.write_all(MAGIC)?;
            stream.write_all(&PROTOCOL.to_le_bytes())?;
            stream.write_all(&output.code.to_le_bytes())?;
            stream.write_all(&(output.stdout.len() as u32).to_le_bytes())?;
            stream.write_all(&(output.stderr.len() as u32).to_le_bytes())?;
            stream.write_all(&output.stdout)?;
            stream.write_all(&output.stderr)?;
        }
        Wire::Json => {
            let body = json!({
                "v": PROTOCOL,
                "exit": output.code,
                "stdout": String::from_utf8_lossy(&output.stdout),
                "stderr": String::from_utf8_lossy(&output.stderr),
            });
            stream.write_all(serde_json::to_string(&body).unwrap_or_default().as_bytes())?;
            stream.write_all(b"\n")?;
        }
    }
    stream.flush()
}

impl Session {
    pub fn open(budget: usize, seed_path: Option<PathBuf>, seed_format: SeedFormat) -> Self {
        let placeholder =
            std::env::temp_dir().join(format!("erden-resident-{}", std::process::id()));
        let _ = fs::create_dir_all(&placeholder);
        Self {
            entries: HashMap::new(),
            order: VecDeque::new(),
            budget,
            used: 0,
            placeholder,
            stats: Stats::default(),
            seed_path,
            seed_format,
        }
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.order.clear();
        self.used = 0;
    }

    pub fn check(&mut self, dir: &Path) -> Result<Output, Refusal> {
        let root = gate::repo_root()?;
        pins_fresh(&root)?;
        let canonical = dir.canonicalize().map_err(|error| {
            Refusal::closed(format!("the project directory cannot be resolved: {error}"))
        })?;
        let key = canonical.to_string_lossy().into_owned();
        self.ensure(&key, &canonical);
        if self.prepare(&key) {
            self.stats.watch_hits += 1;
            if let Some(entry) = self.entries.get_mut(&key) {
                entry.mem.trace = "tier=1 signal=watch".to_owned();
            }
            self.touch(&key);
            return Ok(self.output_of(&key));
        }
        let mem = self.take_mem(&key);
        store::begin(mem);
        let checked = gate::check_in(&canonical, &self.placeholder);
        let mem = store::end();
        match checked {
            Ok(output) if output.code == 0 || output.code == 1 => {
                let trace = mem.trace.clone();
                self.note_success(&key, mem, &output);
                if trace.contains("signal=meta") {
                    self.stats.meta_hits += 1;
                } else {
                    self.stats.recomputes += 1;
                }
                self.evict(&key);
                Ok(output)
            }
            Ok(output) => {
                self.note_failure(&key);
                Ok(output)
            }
            Err(error) => {
                self.note_failure(&key);
                Err(error)
            }
        }
    }

    fn ensure(&mut self, key: &str, dir: &Path) {
        if self.entries.contains_key(key) {
            return;
        }
        let watch = Watch::arm_tree(dir);
        self.entries.insert(key.to_owned(), Entry {
            dir: dir.to_path_buf(),
            mem: Mem::default(),
            stdout: Vec::new(),
            stderr: Vec::new(),
            code: 0,
            ready: false,
            confirmed: false,
            watch,
            bytes: 0,
        });
        self.order.push_back(key.to_owned());
    }

    fn prepare(&mut self, key: &str) -> bool {
        let Some(entry) = self.entries.get_mut(key) else {
            return false;
        };
        let dirty = match &entry.watch {
            Some(watch) => watch.dirty(),
            None => true,
        };
        entry.ready && entry.confirmed && !dirty
    }

    fn take_mem(&mut self, key: &str) -> Mem {
        self.entries
            .get_mut(key)
            .map(|entry| std::mem::take(&mut entry.mem))
            .unwrap_or_default()
    }

    fn note_success(&mut self, key: &str, mem: Mem, output: &Output) {
        let raced = {
            let Some(entry) = self.entries.get_mut(key) else {
                return;
            };
            let raced_before = entry.watch.as_ref().is_none_or(|watch| watch.dirty());
            entry.watch = Watch::arm_tree(&entry.dir);
            let raced = raced_before || entry.watch.as_ref().is_none_or(|watch| watch.dirty());
            self.used -= entry.bytes;
            entry.mem = mem;
            entry.stdout = output.stdout.clone();
            entry.stderr = output.stderr.clone();
            entry.code = output.code;
            entry.ready = true;
            entry.confirmed = !raced;
            entry.bytes = entry_bytes(entry);
            self.used += entry.bytes;
            raced
        };
        let _ = raced;
        self.touch(key);
    }

    fn note_failure(&mut self, key: &str) {
        let Some(entry) = self.entries.get_mut(key) else {
            return;
        };
        self.used -= entry.bytes;
        entry.mem = Mem::default();
        entry.stdout.clear();
        entry.stderr.clear();
        entry.ready = false;
        entry.confirmed = false;
        entry.bytes = 0;
    }

    fn output_of(&self, key: &str) -> Output {
        let entry = &self.entries[key];
        Output {
            stdout: entry.stdout.clone(),
            stderr: entry.stderr.clone(),
            code: entry.code,
        }
    }

    fn touch(&mut self, key: &str) {
        self.order.retain(|item| item != key);
        self.order.push_back(key.to_owned());
    }

    fn evict(&mut self, protect: &str) {
        while self.used > self.budget {
            let victim = if self.order.len() <= 1 {
                self.order.front().cloned()
            } else if self.order.front().map(String::as_str) == Some(protect) {
                self.order.get(1).cloned()
            } else {
                self.order.front().cloned()
            };
            let Some(victim) = victim else {
                break;
            };
            self.remove(&victim);
            if victim == protect {
                break;
            }
        }
    }

    fn remove(&mut self, key: &str) {
        if let Some(entry) = self.entries.remove(key) {
            self.used = self.used.saturating_sub(entry.bytes);
            self.stats.evictions += 1;
        }
        self.order.retain(|item| item != key);
    }

    pub fn import_seed(&mut self, bytes: &[u8]) -> bool {
        let Some(value) = codec::decode_seed(bytes) else {
            return false;
        };
        if value["v"] != 1 {
            return false;
        }
        let Some(entries) = value["entries"].as_array() else {
            return false;
        };
        let mut loaded = Vec::new();
        for item in entries {
            let Some(dir) = item["dir"].as_str() else {
                return false;
            };
            let path = PathBuf::from(dir);
            if !path.is_dir() {
                continue;
            }
            let Some(prov_value) = item.get("prov").cloned() else {
                return false;
            };
            let Some(stamp) = item.get("stamp").cloned() else {
                return false;
            };
            let Some(iri) = prov_value["canonicalIri"].as_str() else {
                return false;
            };
            if !prov::acceptable(&prov_value, iri, REASONER_PIN, SHACL_PIN) {
                return false;
            }
            if stamp["v"] != 1 || !stamp["stdout"].is_string() || !stamp["code"].is_i64() {
                return false;
            }
            if stamp["reasonerPin"] != REASONER_PIN || stamp["shaclPin"] != SHACL_PIN {
                return false;
            }
            let stdout = stamp["stdout"].as_str().unwrap_or("").as_bytes().to_vec();
            let stderr = stamp["stderr"].as_str().unwrap_or("").as_bytes().to_vec();
            let Some(code) = stamp["code"]
                .as_i64()
                .and_then(|code| i32::try_from(code).ok())
            else {
                return false;
            };
            loaded.push((path, prov_value, stamp, stdout, stderr, code));
        }
        self.clear();
        for (path, prov_value, stamp, stdout, stderr, code) in loaded {
            let key = path.to_string_lossy().into_owned();
            let watch = Watch::arm_tree(&path);
            let mut entry = Entry {
                dir: path,
                mem: Mem {
                    stamp: Some(stamp),
                    prov: Some(prov_value),
                    prov_trusted: false,
                    trace: String::new(),
                },
                stdout,
                stderr,
                code,
                ready: true,
                confirmed: false,
                watch,
                bytes: 0,
            };
            entry.bytes = entry_bytes(&entry);
            self.used += entry.bytes;
            self.entries.insert(key.clone(), entry);
            self.order.push_back(key);
        }
        self.evict("");
        true
    }

    fn seed_value(&self) -> Value {
        let mut entries = Vec::new();
        for key in &self.order {
            let Some(entry) = self.entries.get(key) else {
                continue;
            };
            let (Some(prov_value), Some(stamp)) = (entry.mem.prov.clone(), entry.mem.stamp.clone())
            else {
                continue;
            };
            entries.push(json!({
                "dir": key,
                "prov": prov_value,
                "stamp": stamp,
            }));
        }
        json!({
            "v": 1,
            "entries": entries,
        })
    }

    pub fn write_seed(&self) {
        let Some(path) = &self.seed_path else {
            return;
        };
        if self.entries.is_empty() {
            return;
        }
        let bytes = codec::encode_seed(&self.seed_value(), self.seed_format);
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let tmp = path.with_extension("seed.tmp");
        if fs::write(&tmp, &bytes).is_err() {
            eprintln!("erden-gate: seed write failed");
            return;
        }
        let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
        if fs::rename(&tmp, path).is_err() {
            let _ = fs::remove_file(&tmp);
            eprintln!("erden-gate: seed rename failed");
        }
    }

    #[cfg(test)]
    fn insert_bytes(&mut self, key: &str, bytes: usize) {
        self.entries.insert(key.to_owned(), Entry {
            dir: PathBuf::from(key),
            mem: Mem::default(),
            stdout: Vec::new(),
            stderr: Vec::new(),
            code: 0,
            ready: true,
            confirmed: true,
            watch: None,
            bytes,
        });
        self.used += bytes;
        self.order.push_back(key.to_owned());
        self.evict(key);
    }
}

fn entry_bytes(entry: &Entry) -> usize {
    let stamp = entry.mem.stamp.as_ref().map(value_bytes).unwrap_or(0);
    let prov_bytes = entry.mem.prov.as_ref().map(value_bytes).unwrap_or(0);
    stamp + prov_bytes + entry.stdout.len() + entry.stderr.len() + entry.mem.trace.len()
}

fn pins_fresh(root: &Path) -> Result<(), Refusal> {
    let reasoner = root.join("reasoner/linux-x64-gnu/bin/erden-reasoner");
    let shacl = root.join("shacl/linux-x64-gnu/bin/erden-shacl");
    let stamp = pin_stamp(&reasoner, &shacl)?;
    let mut guard = PINS.lock().unwrap_or_else(|poison| poison.into_inner());
    if guard.as_ref() == Some(&stamp) {
        return Ok(());
    }
    gate::pins_ok(root)?;
    *guard = Some(stamp);
    Ok(())
}

fn pin_stamp(reasoner: &Path, shacl: &Path) -> Result<PinStamp, Refusal> {
    let reasoner_meta = fs::metadata(reasoner).map_err(|_| {
        Refusal::closed(format!(
            "qualified engine is missing at {}",
            reasoner.display()
        ))
    })?;
    let shacl_meta = fs::metadata(shacl).map_err(|_| {
        Refusal::closed(format!(
            "qualified engine is missing at {}",
            shacl.display()
        ))
    })?;
    Ok(PinStamp {
        reasoner_len: reasoner_meta.len(),
        reasoner_mtime: reasoner_meta.mtime(),
        reasoner_mtime_nsec: reasoner_meta.mtime_nsec(),
        shacl_len: shacl_meta.len(),
        shacl_mtime: shacl_meta.mtime(),
        shacl_mtime_nsec: shacl_meta.mtime_nsec(),
    })
}

fn write_summary(socket: &Path, session: &Session) {
    let rss = rss_kb();
    let text = format!(
        "watch_hits={}\tmeta_hits={}\trecomputes={}\tevictions={}\tused={}\tbudget={}\trss_kb={}\thwm_kb={}\tentries={}\n",
        session.stats.watch_hits,
        session.stats.meta_hits,
        session.stats.recomputes,
        session.stats.evictions,
        session.used,
        session.budget,
        rss,
        hwm_kb(),
        session.entries.len(),
    );
    let _ = fs::write(socket.with_extension("summary"), &text);
    let _ = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open("/tmp/erden-resident-last.txt")
        .and_then(|mut file| file.write_all(text.as_bytes()));
    eprint!("{text}");
}

fn rss_kb() -> u64 {
    status_kb("VmRSS:")
}

fn hwm_kb() -> u64 {
    status_kb("VmHWM:")
}

fn status_kb(label: &str) -> u64 {
    let Ok(text) = fs::read_to_string("/proc/self/status") else {
        return 0;
    };
    text.lines()
        .find_map(|line| {
            let rest = line.strip_prefix(label)?.trim();
            rest.split_whitespace().next()?.parse().ok()
        })
        .unwrap_or(0)
}

pub fn bench_codec(args: &[String]) -> i32 {
    let counts = if args.is_empty() {
        vec![1_000usize, 10_000]
    } else {
        match args[0].parse::<usize>() {
            Ok(count) => vec![count],
            Err(_) => {
                eprintln!("usage: erden-gate bench-codec [triples]");
                return 2;
            }
        }
    };
    for count in counts {
        let value = synthetic(count);
        if report_codec(&format!("synthetic_triples={count}"), &value).is_err() {
            return 3;
        }
    }
    0
}

pub fn bench_seed(args: &[String]) -> i32 {
    let Some(dir) = args.first() else {
        eprintln!("usage: erden-gate bench-seed <project>");
        return 2;
    };
    let root = match gate::repo_root() {
        Ok(root) => root,
        Err(error) => {
            eprintln!("{}", error.message);
            return 3;
        }
    };
    if let Err(error) = gate::pins_ok(&root) {
        eprintln!("{}", error.message);
        return 3;
    }
    let scratch = std::env::temp_dir().join(format!(
        "erden-seed-bench-{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0)
    ));
    let _ = fs::create_dir_all(&scratch);
    let checked = gate::check_in(Path::new(dir), &scratch);
    if let Err(error) = checked {
        eprintln!("{}", error.message);
        let _ = fs::remove_dir_all(&scratch);
        return 3;
    }
    let value = match read_prov(&scratch) {
        Some(value) => value,
        None => {
            eprintln!("erden-gate: the check left no provenance");
            let _ = fs::remove_dir_all(&scratch);
            return 3;
        }
    };
    let result = report_codec("project", &value);
    let _ = fs::remove_dir_all(&scratch);
    if result.is_err() { 3 } else { 0 }
}

fn read_prov(dir: &Path) -> Option<Value> {
    for item in fs::read_dir(dir).ok()? {
        let path = item.ok()?.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("prov") {
            continue;
        }
        let text = fs::read_to_string(path).ok()?;
        let (_, body) = text.split_once('\n')?;
        return serde_json::from_str(body).ok();
    }
    None
}

fn synthetic(count: usize) -> Value {
    let mut asserted = Vec::with_capacity(count);
    for index in 0..count {
        asserted.push(json!({
            "file": "ontology.ttl",
            "triple": {
                "s": format!("https://example.invalid/n/{index}"),
                "p": "http://www.w3.org/1999/02/22-rdf-syntax-ns#type",
                "o": {"iri": "https://example.invalid/Class"},
            }
        }));
    }
    json!({
        "v": 1,
        "asserted": asserted,
    })
}

fn report_codec(label: &str, value: &Value) -> Result<(), ()> {
    for format in [SeedFormat::Json, SeedFormat::Binary] {
        let bytes = codec::encode_seed(value, format);
        if codec::decode_seed(&bytes).as_ref() != Some(value) {
            eprintln!("erden-gate: {label} {:?} roundtrip failed", format);
            return Err(());
        }
        let mut encode = Vec::new();
        let mut decode = Vec::new();
        for _ in 0..21 {
            let started = Instant::now();
            let encoded = codec::encode_seed(value, format);
            encode.push(started.elapsed().as_micros());
            let started = Instant::now();
            let decoded = codec::decode_seed(&encoded);
            decode.push(started.elapsed().as_micros());
            if decoded.as_ref() != Some(value) {
                return Err(());
            }
        }
        encode.sort_unstable();
        decode.sort_unstable();
        let name = match format {
            SeedFormat::Json => "json",
            SeedFormat::Binary => "bin",
        };
        println!(
            "codec\t{label}\t{name}\tbytes={}\tencode_p50_us={}\tdecode_p50_us={}",
            bytes.len(),
            encode[encode.len() / 2],
            decode[decode.len() / 2],
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn lru_drops_the_oldest_and_a_single_over_budget_entry() {
        let mut session = Session::open(100, None, SeedFormat::Binary);
        session.insert_bytes("a", 80);
        assert_eq!(session.entries.len(), 1);
        session.insert_bytes("b", 80);
        assert!(session.entries.contains_key("b"));
        assert!(!session.entries.contains_key("a"));
        assert!(session.used <= 100);
        session.insert_bytes("c", 200);
        assert!(
            session.entries.is_empty(),
            "an entry over the budget is not kept"
        );
        assert_eq!(session.used, 0);
    }

    #[test]
    fn corrupt_seed_is_not_imported() {
        let mut session = Session::open(1024, None, SeedFormat::Binary);
        assert!(!session.import_seed(b"ERDSnot-a-seed"));
        assert!(session.entries.is_empty());
        let value = json!({"v": 1, "entries": []});
        let mut bytes = codec::encode_seed(&value, SeedFormat::Json);
        let last = bytes.len() - 1;
        bytes[last] ^= 0xff;
        assert!(!session.import_seed(&bytes));
    }

    #[test]
    fn resident_edit_sequence_matches_a_full_recompute() {
        let root = gate::repo_root().expect("qualified engines");
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let scratch = std::env::temp_dir().join(format!("erden-resident-delta-{stamp}"));
        let pass = scratch.join("pass");
        copy_fixture(&root.join("bench/latency/fixtures/pass"), &pass);
        let mut session = Session::open(64 * 1024 * 1024, None, SeedFormat::Binary);

        let first = session.check(&pass).expect("cold");
        assert_eq!(first.code, 0);
        assert_eq!(
            first.stdout,
            fs::read(root.join("bench/latency/golden/pass.stdout.json")).unwrap()
        );
        let second = session.check(&pass).expect("unchanged");
        assert_eq!(second.stdout, first.stdout);
        assert_eq!(second.stderr, first.stderr);
        assert_eq!(second.code, first.code);
        let trace = session
            .entries
            .values()
            .next()
            .map(|entry| entry.mem.trace.clone())
            .unwrap_or_default();
        assert!(
            trace.contains("signal=watch") || trace.contains("signal=meta"),
            "{trace}"
        );

        replace_once(&pass.join("ontology.ttl"), "\"login\"", "\"logon\"");
        let edited = session.check(&pass).expect("edit");
        assert_same(&edited, &cold(&pass, &scratch, "edit"));
        let trace = session.entries.values().next().unwrap().mem.trace.clone();
        assert!(trace.contains("tier=3"), "{trace}");

        let ontology = fs::read_to_string(pass.join("ontology.ttl")).unwrap();
        fs::write(
            pass.join("ontology.ttl"),
            format!("{ontology}\n# comment\n"),
        )
        .unwrap();
        let commented = session.check(&pass).expect("comment");
        assert_same(&commented, &cold(&pass, &scratch, "comment"));
        let trace = session.entries.values().next().unwrap().mem.trace.clone();
        assert!(trace.contains("tier=2"), "{trace}");

        let _ = fs::remove_dir_all(&scratch);
    }

    fn cold(project: &Path, scratch: &Path, label: &str) -> Output {
        gate::check_in(project, &scratch.join(format!("cold-{label}"))).expect(label)
    }

    fn copy_fixture(from: &Path, to: &Path) {
        fs::create_dir_all(to).unwrap();
        for name in [
            "erden.config.json",
            "erden.lock",
            "ontology.ttl",
            "shapes.ttl",
            "question.rq",
        ] {
            fs::copy(from.join(name), to.join(name)).unwrap();
        }
    }

    fn replace_once(path: &Path, from: &str, to: &str) {
        let text = fs::read_to_string(path).unwrap();
        let index = text.find(from).unwrap_or_else(|| panic!("missing {from}"));
        let mut next = text;
        next.replace_range(index..index + from.len(), to);
        fs::write(path, next).unwrap();
    }

    fn assert_same(left: &Output, right: &Output) {
        assert_eq!(left.code, right.code, "exit");
        assert_eq!(left.stderr, right.stderr, "stderr");
        assert_eq!(left.stdout, right.stdout, "stdout");
    }
}
