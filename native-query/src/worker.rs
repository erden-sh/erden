//! The local query worker as a child process, with the failure semantics of the Node.js CLI's worker thread
//! (packages/ontology/src/local-query/engine.ts, `runLocalQueries`):
//!
//! - One worker loads the dataset once and answers the queries in order; each query has the batch's time budget, the
//!   first one's including the load. A query past its budget is a `time-limit` answer: the worker is stopped and the
//!   rest of the batch runs in a fresh worker, from the same seed.
//! - A trap in the engine is an `unavailable` answer with the trap's message. In WebAssembly a stack overflow traps as
//!   `memory access out of bounds` and a panic as `unreachable`. The worker then exits, and the exit handler answers
//!   the next query `unavailable: the query engine stopped without an answer` (when there is one) before the rest run
//!   in a fresh worker. Natively a stack overflow aborts the process, so the engine runs in a child: its death is
//!   read as the trap it would have been.
//! - A dataset that does not load makes every query of that worker `unavailable` with the loader's message.
//!
//! The child is this same executable: the host binary calls [`serve`] when [`launched_as_worker`] says this process
//! is a worker this module started: [`WORKER_ARGUMENT`] alone, and a per-launch token in [`WORKER_TOKEN_VARIABLE`]
//! that the batch on standard input starts with. Typed by hand, the argument is an unknown command.

use std::ffi::OsString;
use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use crate::engine::{self, Event, Format, Outcome, Query};

/// The argument that starts an executable as a query worker; it reads its batch from standard input.
pub const WORKER_ARGUMENT: &str = "--erden-internal-query-worker";

/// The environment variable that holds a worker launch's token: 32 lowercase hex digits from the operating system's
/// entropy, which the batch on standard input repeats before anything else.
pub const WORKER_TOKEN_VARIABLE: &str = "ERDEN_INTERNAL_QUERY_WORKER_TOKEN";
const TOKEN_LENGTH: usize = 32;

/// Whether this process was started as a query worker by [`run_batch`]: its only argument is [`WORKER_ARGUMENT`] and
/// [`WORKER_TOKEN_VARIABLE`] holds a token. [`serve`] then checks the token against its standard input.
pub fn launched_as_worker(arguments: &[OsString]) -> bool {
    arguments.len() == 1
        && arguments[0] == WORKER_ARGUMENT
        && std::env::var_os(WORKER_TOKEN_VARIABLE)
            .is_some_and(|token| is_token(token.as_encoded_bytes()))
}

fn is_token(bytes: &[u8]) -> bool {
    bytes.len() == TOKEN_LENGTH
        && bytes
            .iter()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

/// A launch token, or None when the operating system gives no entropy.
fn new_token() -> Option<String> {
    let mut bytes = [0u8; TOKEN_LENGTH / 2];
    getrandom::fill(&mut bytes).ok()?;
    Some(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// The engine thread's stack. WebAssembly's 1 MiB shadow stack traps at a few hundred to a few thousand levels of
/// nesting, depending on the query's shape; this stack is larger, so every query the WebAssembly build answers is
/// answered, and nesting a little deeper than its limit is answered natively too (native-query/DIVERGENCES.md).
pub const WORKER_STACK_BYTES: usize = 64 * 1024 * 1024;

const MAGIC: &[u8; 4] = b"EQW1";
const STOPPED: &str = "the query engine stopped without an answer";
const STACK_OVERFLOW_TRAP: &str = "memory access out of bounds";
const PANIC_TRAP: &str = "unreachable";

const FRAME_COMPLETE: u8 = 0;
const FRAME_QUERY_ERROR: u8 = 1;
const FRAME_LOAD_FAILED: u8 = 2;
const FRAME_TRAP: u8 = 3;

/// How to start a worker: an executable whose `main` calls [`serve`] when its arguments are `args`.
#[derive(Clone, Debug)]
pub struct WorkerCommand {
    pub program: PathBuf,
    pub args: Vec<OsString>,
}

impl WorkerCommand {
    /// The running executable, started with [`WORKER_ARGUMENT`].
    pub fn current_exe() -> io::Result<Self> {
        Ok(WorkerCommand {
            program: std::env::current_exe()?,
            args: vec![WORKER_ARGUMENT.into()],
        })
    }
}

/// `runLocalQueries`: answers `queries` over `nquads`, each within `milliseconds`, in as many workers as it takes.
pub fn run_batch(
    command: &WorkerCommand,
    nquads: &str,
    queries: &[Query],
    milliseconds: u64,
) -> Vec<Outcome> {
    let seed = engine::seed_hex(nquads);
    let input = encode_batch(&seed, nquads, queries);
    let mut results: Vec<Outcome> = Vec::with_capacity(queries.len());
    while results.len() < queries.len() {
        let remaining = queries.len() - results.len();
        let input = if results.is_empty() {
            input.clone()
        } else {
            encode_batch(&seed, nquads, &queries[results.len()..])
        };
        let answered = run_worker(command, &input, remaining, milliseconds);
        results.extend(answered);
    }
    results.truncate(queries.len());
    results
}

enum Message {
    Frame(u8, Vec<u8>),
    End,
}

fn run_worker(
    command: &WorkerCommand,
    input: &[u8],
    count: usize,
    milliseconds: u64,
) -> Vec<Outcome> {
    let mut process = Command::new(&command.program);
    process
        .args(&command.args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    process.env_clear();
    let Some(token) = new_token() else {
        return vec![Outcome::Unavailable(
            "no entropy for the query worker's launch token".into(),
        )];
    };
    process.env(WORKER_TOKEN_VARIABLE, &token);
    let mut child = match process.spawn() {
        Ok(child) => child,
        Err(error) => return vec![Outcome::Unavailable(error.to_string())],
    };
    let stdin = child.stdin.take();
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let input = [token.as_bytes(), input].concat();
    let writer = std::thread::spawn(move || {
        if let Some(mut stdin) = stdin {
            // A worker that dies before it reads everything closes the pipe; its death is reported below.
            let _ = stdin.write_all(&input);
        }
    });
    let error_reader = std::thread::spawn(move || {
        let mut text = Vec::new();
        if let Some(mut stderr) = stderr {
            // guarded-reader: not a file (a pipe of the worker process).
            let _ = stderr.read_to_end(&mut text);
        }
        text
    });
    let (sender, receiver) = mpsc::channel();
    let reader = std::thread::spawn(move || {
        if let Some(mut stdout) = stdout {
            while let Some((tag, payload)) = read_frame(&mut stdout) {
                if sender.send(Message::Frame(tag, payload)).is_err() {
                    return;
                }
            }
        }
        let _ = sender.send(Message::End);
    });

    let budget = Duration::from_millis(milliseconds.max(1));
    let mut deadline = Instant::now() + budget;
    let mut answers: Vec<Outcome> = Vec::new();
    let mut ended = false;
    let finish_with = loop {
        let wait = deadline.saturating_duration_since(Instant::now());
        match receiver.recv_timeout(wait) {
            Err(mpsc::RecvTimeoutError::Timeout) => break Some(Outcome::TimeLimit),
            Err(mpsc::RecvTimeoutError::Disconnected) | Ok(Message::End) => {
                ended = true;
                break None;
            }
            Ok(Message::Frame(tag, payload)) => match decode_answer(tag, &payload) {
                Some(Decoded::LoadFailed(message)) if answers.is_empty() => {
                    stop(&mut child);
                    join_all(writer, reader, error_reader);
                    return (0..count)
                        .map(|_| Outcome::Unavailable(message.clone()))
                        .collect();
                }
                Some(Decoded::Trap(message)) => {
                    answers.push(Outcome::Unavailable(message));
                    deadline = Instant::now() + budget;
                }
                Some(Decoded::Answer(outcome)) => {
                    answers.push(outcome);
                    if answers.len() == count {
                        break None;
                    }
                    deadline = Instant::now() + budget;
                }
                Some(Decoded::LoadFailed(message)) | Some(Decoded::Malformed(message)) => {
                    answers.push(Outcome::Unavailable(message));
                    deadline = Instant::now() + budget;
                }
                None => {
                    answers.push(Outcome::Unavailable(
                        "the query engine answered in an unknown form".into(),
                    ));
                    deadline = Instant::now() + budget;
                }
            },
        }
    };
    if let Some(last) = finish_with {
        stop(&mut child);
        answers.push(last);
        join_all(writer, reader, error_reader);
        return answers;
    }
    if !ended {
        // Every query answered: the worker is terminated, as the Node.js CLI terminates its worker.
        stop(&mut child);
        join_all(writer, reader, error_reader);
        return answers;
    }
    // The worker exited (or died) with queries left.
    let status = child.wait().ok();
    let _ = writer.join();
    let _ = reader.join();
    let error_text = error_reader.join().unwrap_or_default();
    if answers.len() < count && overflowed(status, &error_text) {
        answers.push(Outcome::Unavailable(STACK_OVERFLOW_TRAP.into()));
    }
    if answers.len() < count {
        answers.push(Outcome::Unavailable(STOPPED.into()));
    }
    answers
}

/// Whether a dead worker died of a stack overflow: Rust's handler reports it before it aborts.
fn overflowed(status: Option<std::process::ExitStatus>, error_text: &[u8]) -> bool {
    const NEEDLE: &[u8] = b"has overflowed its stack";
    if error_text
        .windows(NEEDLE.len())
        .any(|window| window == NEEDLE)
    {
        return true;
    }
    // STATUS_STACK_OVERFLOW on Windows.
    status.and_then(|status| status.code()) == Some(0xC00000FD_u32 as i32)
}

fn stop(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

fn join_all(
    writer: std::thread::JoinHandle<()>,
    reader: std::thread::JoinHandle<()>,
    error_reader: std::thread::JoinHandle<Vec<u8>>,
) {
    let _ = writer.join();
    let _ = reader.join();
    let _ = error_reader.join();
}

enum Decoded {
    Answer(Outcome),
    LoadFailed(String),
    Trap(String),
    Malformed(String),
}

fn decode_answer(tag: u8, payload: &[u8]) -> Option<Decoded> {
    let mut cursor = payload;
    let text = take_string(&mut cursor)?;
    Some(match tag {
        FRAME_COMPLETE => {
            let load = f64::from_le_bytes(take(&mut cursor, 8)?.try_into().ok()?);
            let query = f64::from_le_bytes(take(&mut cursor, 8)?.try_into().ok()?);
            Decoded::Answer(Outcome::Complete {
                text,
                load_milliseconds: load,
                query_milliseconds: query,
            })
        }
        FRAME_QUERY_ERROR => Decoded::Answer(Outcome::QueryError(text)),
        FRAME_LOAD_FAILED => Decoded::LoadFailed(text),
        FRAME_TRAP => Decoded::Trap(text),
        _ => Decoded::Malformed("the query engine answered in an unknown form".into()),
    })
}

fn take<'a>(cursor: &mut &'a [u8], length: usize) -> Option<&'a [u8]> {
    if cursor.len() < length {
        return None;
    }
    let (head, tail) = cursor.split_at(length);
    *cursor = tail;
    Some(head)
}

fn take_u64(cursor: &mut &[u8]) -> Option<u64> {
    Some(u64::from_le_bytes(take(cursor, 8)?.try_into().ok()?))
}

fn take_string(cursor: &mut &[u8]) -> Option<String> {
    let length = usize::try_from(take_u64(cursor)?).ok()?;
    String::from_utf8(take(cursor, length)?.to_vec()).ok()
}

fn put_string(output: &mut Vec<u8>, text: &str) {
    output.extend_from_slice(&(text.len() as u64).to_le_bytes());
    output.extend_from_slice(text.as_bytes());
}

fn read_frame(input: &mut impl Read) -> Option<(u8, Vec<u8>)> {
    let mut header = [0u8; 9];
    input.read_exact(&mut header).ok()?;
    let length = usize::try_from(u64::from_le_bytes(header[1..].try_into().ok()?)).ok()?;
    let mut payload = vec![0u8; length];
    input.read_exact(&mut payload).ok()?;
    Some((header[0], payload))
}

fn write_frame(output: &mut impl Write, tag: u8, payload: &[u8]) -> io::Result<()> {
    let mut header = [0u8; 9];
    header[0] = tag;
    header[1..].copy_from_slice(&(payload.len() as u64).to_le_bytes());
    output.write_all(&header)?;
    output.write_all(payload)?;
    output.flush()
}

fn encode_batch(seed: &str, nquads: &str, queries: &[Query]) -> Vec<u8> {
    let mut output = Vec::with_capacity(nquads.len() + 256);
    output.extend_from_slice(MAGIC);
    put_string(&mut output, seed);
    put_string(&mut output, nquads);
    output.extend_from_slice(&(queries.len() as u64).to_le_bytes());
    for query in queries {
        put_string(&mut output, query.format.name());
        put_string(&mut output, &query.text);
        for graphs in [&query.default_graph, &query.named_graphs] {
            output.extend_from_slice(&(graphs.len() as u64).to_le_bytes());
            for graph in graphs {
                put_string(&mut output, graph);
            }
        }
    }
    output
}

struct Batch {
    seed: String,
    nquads: String,
    queries: Vec<Query>,
}

fn decode_batch(input: &[u8]) -> Option<Batch> {
    let mut cursor = input;
    if take(&mut cursor, 4)? != MAGIC {
        return None;
    }
    let seed = take_string(&mut cursor)?;
    let nquads = take_string(&mut cursor)?;
    let count = take_u64(&mut cursor)?;
    let mut queries = Vec::new();
    for _ in 0..count {
        let format = Format::from_name(&take_string(&mut cursor)?)?;
        let text = take_string(&mut cursor)?;
        let mut lists = [Vec::new(), Vec::new()];
        for list in &mut lists {
            for _ in 0..take_u64(&mut cursor)? {
                list.push(take_string(&mut cursor)?);
            }
        }
        let [default_graph, named_graphs] = lists;
        queries.push(Query {
            text,
            default_graph,
            named_graphs,
            format,
        });
    }
    cursor.is_empty().then_some(Batch {
        seed,
        nquads,
        queries,
    })
}

/// The worker's side: reads one batch from standard input, answers it on standard output, and returns the exit code.
/// A panic in the engine is reported as the WebAssembly build's `unreachable` trap, then the worker aborts.
pub fn serve() -> i32 {
    let mut input = Vec::new();
    // guarded-reader: not a file (a pipe of the worker process).
    if io::stdin().lock().read_to_end(&mut input).is_err() {
        return 2;
    }
    // The launch token: the environment's, repeated first on standard input.
    let token = std::env::var_os(WORKER_TOKEN_VARIABLE);
    let Some(token) = token
        .as_ref()
        .map(|token| token.as_encoded_bytes())
        .filter(|token| is_token(token))
    else {
        return 2;
    };
    if !input.starts_with(token) {
        return 2;
    }
    let Some(batch) = decode_batch(&input[TOKEN_LENGTH..]) else {
        return 2;
    };
    drop(input);
    std::panic::set_hook(Box::new(|_| {
        let mut payload = Vec::new();
        put_string(&mut payload, PANIC_TRAP);
        let _ = write_frame(&mut io::stdout().lock(), FRAME_TRAP, &payload);
        std::process::abort();
    }));
    let thread = std::thread::Builder::new()
        .name("erden-query".into())
        .stack_size(WORKER_STACK_BYTES)
        .spawn(move || {
            let mut stdout = io::stdout().lock();
            engine::evaluate(&batch.seed, &batch.nquads, &batch.queries, |event| {
                let mut payload = Vec::new();
                let tag = match event {
                    Event::LoadFailed(message) => {
                        put_string(&mut payload, &message);
                        FRAME_LOAD_FAILED
                    }
                    Event::Answer(Outcome::Complete {
                        text,
                        load_milliseconds,
                        query_milliseconds,
                    }) => {
                        put_string(&mut payload, &text);
                        payload.extend_from_slice(&load_milliseconds.to_le_bytes());
                        payload.extend_from_slice(&query_milliseconds.to_le_bytes());
                        FRAME_COMPLETE
                    }
                    Event::Answer(Outcome::QueryError(message)) => {
                        put_string(&mut payload, &message);
                        FRAME_QUERY_ERROR
                    }
                    Event::Answer(Outcome::TimeLimit | Outcome::Unavailable(_)) => unreachable!(),
                };
                if write_frame(&mut stdout, tag, &payload).is_err() {
                    std::process::exit(3);
                }
            });
        });
    match thread.map(std::thread::JoinHandle::join) {
        Ok(Ok(())) => 0,
        _ => 1,
    }
}
