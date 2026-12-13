//! The scripted HTTP server of `parity/targets/requestsclient.py` (`_Server`), in the
//! process of the test: it answers the requests it reads, in the order it reads them,
//! over all connections, with the recorded answers, and notes each request as it read
//! it.

use std::io::{ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use eos_parity::{Error, Value as Golden};

/// How long the server waits for anything (`_SERVER_WAIT`).
const WAIT: Duration = Duration::from_secs(10);
/// How often a waiting server looks whether it is to stop.
const POLL: Duration = Duration::from_millis(5);

/// One answer: pieces with the delay before each, and whether to close afterwards.
#[derive(Clone, Debug)]
pub struct Answer {
    pieces: Vec<(Duration, Vec<u8>)>,
    close: bool,
}

/// A request as the server read it.
#[derive(Clone, Debug)]
pub struct Seen {
    /// The number of the connection, from 1.
    pub connection: i64,
    /// The lines of the head, without line ends.
    pub head: Vec<Vec<u8>>,
    /// The body.
    pub body: Vec<u8>,
}

/// The recorded answers, `{port}` and `{closed}` in their bytes replaced.
///
/// # Errors
///
/// A recording of another form.
pub fn answers(recorded: &Golden, port: u16, closed: u16) -> Result<Vec<Answer>, Error> {
    let mut answers = Vec::new();
    for answer in recorded.as_list()? {
        let mut pieces = Vec::new();
        for piece in answer.get("pieces")?.as_list()? {
            let [delay, bytes] = piece.as_list()? else {
                return Err(Error::Value("a piece is [delay, bytes]".to_owned()));
            };
            let delay = Duration::from_secs_f64(delay.as_f64()?);
            let bytes = replace(bytes.as_bytes()?, b"{port}", port.to_string().as_bytes());
            let bytes = replace(&bytes, b"{closed}", closed.to_string().as_bytes());
            pieces.push((delay, bytes));
        }
        answers.push(Answer {
            pieces,
            close: answer.get("close")?.as_bool()?,
        });
    }
    Ok(answers)
}

/// `bytes.replace(old, new)`.
pub fn replace(bytes: &[u8], old: &[u8], new: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if !old.is_empty() && bytes[i..].starts_with(old) {
            out.extend_from_slice(new);
            i += old.len();
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    out
}

/// A port of 127.0.0.1 that refuses connections (bound once, then closed).
#[must_use]
pub fn closed_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .and_then(|l| l.local_addr())
        .map(|a| a.port())
        .unwrap_or(1)
}

/// A port of 127.0.0.1 that takes no connection (`_Stuck` of the recorder): a listener
/// that never accepts, its accept queue filled with connections of its own, so that Linux
/// drops the SYN of a further connect and the connect waits until its timeout.
///
/// `TcpListener::bind` listens with the backlog of the standard library, not 0 as the
/// recorder does, so the queue takes as many filler connections as that backlog allows.
pub struct Stuck {
    /// Its port.
    pub port: u16,
    _listener: TcpListener,
    _fill: Vec<TcpStream>,
}

impl Stuck {
    /// A full listener, or `None` if the queue did not fill within 100000 connections.
    #[must_use]
    pub fn bind() -> Option<Self> {
        let listener = TcpListener::bind("127.0.0.1:0").ok()?;
        let address = listener.local_addr().ok()?;
        let mut fill = Vec::new();
        while fill.len() < 100_000 {
            match TcpStream::connect_timeout(&address, Duration::from_millis(100)) {
                Ok(stream) => fill.push(stream),
                Err(error) if error.kind() == ErrorKind::TimedOut => {
                    return Some(Stuck {
                        port: address.port(),
                        _listener: listener,
                        _fill: fill,
                    });
                }
                Err(_) => return None,
            }
        }
        None
    }
}

/// The server of one call.
pub struct Server {
    /// Its port.
    pub port: u16,
    stop: Arc<AtomicBool>,
    seen: Arc<Mutex<Vec<Seen>>>,
    thread: Option<JoinHandle<()>>,
    listener: Option<TcpListener>,
}

impl Server {
    /// A listening server without answers yet.
    ///
    /// # Panics
    ///
    /// If 127.0.0.1 has no free port.
    #[must_use]
    pub fn bind() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a port of 127.0.0.1");
        let port = listener.local_addr().expect("the bound address").port();
        Server {
            port,
            stop: Arc::new(AtomicBool::new(false)),
            seen: Arc::new(Mutex::new(Vec::new())),
            thread: None,
            listener: Some(listener),
        }
    }

    /// Starts answering.
    pub fn start(&mut self, answers: Vec<Answer>) {
        let Some(listener) = self.listener.take() else {
            return;
        };
        let stop = Arc::clone(&self.stop);
        let seen = Arc::clone(&self.seen);
        self.thread = Some(std::thread::spawn(move || {
            serve(&listener, answers, &stop, &seen);
        }));
    }

    /// Stops the server and returns what it read.
    #[must_use]
    pub fn finish(mut self) -> Vec<Seen> {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        self.seen.lock().map(|s| s.clone()).unwrap_or_default()
    }
}

fn serve(listener: &TcpListener, answers: Vec<Answer>, stop: &AtomicBool, seen: &Mutex<Vec<Seen>>) {
    let mut answers = std::collections::VecDeque::from(answers);
    if listener.set_nonblocking(true).is_err() {
        return;
    }
    let mut connection = 0;
    let started = Instant::now();
    while !answers.is_empty() {
        match listener.accept() {
            Ok((conn, _)) => {
                connection += 1;
                let _ = conn.set_nonblocking(false);
                let _ = conn.set_read_timeout(Some(POLL));
                handle(conn, connection, &mut answers, stop, seen);
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock => {
                if stop.load(Ordering::SeqCst) || started.elapsed() > WAIT * 6 {
                    return;
                }
                std::thread::sleep(POLL);
            }
            Err(_) => return,
        }
    }
}

/// `_connection` of the recorder.
fn handle(
    mut conn: TcpStream,
    number: i64,
    answers: &mut std::collections::VecDeque<Answer>,
    stop: &AtomicBool,
    seen: &Mutex<Vec<Seen>>,
) {
    let mut buffer = Vec::new();
    while !answers.is_empty() {
        let Some((head, body)) = read_request(&mut conn, &mut buffer, stop) else {
            return;
        };
        if let Ok(mut seen) = seen.lock() {
            seen.push(Seen {
                connection: number,
                head,
                body,
            });
        }
        let Some(answer) = answers.pop_front() else {
            return;
        };
        for (delay, piece) in &answer.pieces {
            if !delay.is_zero() {
                std::thread::sleep(*delay);
            }
            if conn.write_all(piece).is_err() {
                return;
            }
        }
        if answer.close {
            return;
        }
    }
}

/// Receives more bytes; `false` at the end of the stream, on an error, on a stop or after
/// waiting too long.
fn receive(conn: &mut TcpStream, buffer: &mut Vec<u8>, stop: &AtomicBool) -> bool {
    let started = Instant::now();
    let mut chunk = [0u8; 65536];
    loop {
        match conn.read(&mut chunk) {
            Ok(0) => return false,
            Ok(n) => {
                buffer.extend_from_slice(&chunk[..n]);
                return true;
            }
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                if stop.load(Ordering::SeqCst) || started.elapsed() > WAIT {
                    return false;
                }
            }
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(_) => return false,
        }
    }
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// `_read_request` of the recorder: the head up to the empty line, then the body by
/// `Content-Length` or, without one, by chunks.
fn read_request(
    conn: &mut TcpStream,
    buffer: &mut Vec<u8>,
    stop: &AtomicBool,
) -> Option<(Vec<Vec<u8>>, Vec<u8>)> {
    let end = loop {
        if let Some(end) = find(buffer, b"\r\n\r\n") {
            break end;
        }
        if !receive(conn, buffer, stop) {
            return None;
        }
    };
    let head: Vec<u8> = buffer.drain(..end + 4).take(end).collect();
    let lines: Vec<Vec<u8>> = split(&head, b"\r\n");
    let mut length: Option<usize> = None;
    let mut chunked = false;
    for line in lines.iter().skip(1) {
        let (name, value) = match line.iter().position(|&b| b == b':') {
            Some(colon) => (&line[..colon], &line[colon + 1..]),
            None => (line.as_slice(), &[][..]),
        };
        let name = name.trim_ascii().to_ascii_lowercase();
        if name == b"content-length" {
            length = std::str::from_utf8(value.trim_ascii())
                .ok()
                .and_then(|v| v.parse().ok());
        }
        if name == b"transfer-encoding" && find(&value.to_ascii_lowercase(), b"chunked").is_some() {
            chunked = true;
        }
    }
    let body = if chunked && length.is_none() {
        loop {
            if let Some(at) = find(buffer, b"0\r\n\r\n") {
                let mut body: Vec<u8> = buffer.drain(..at + 5).collect();
                body.truncate(at);
                body.extend_from_slice(b"0\r\n\r\n");
                break body;
            }
            if !receive(conn, buffer, stop) {
                let mut body = std::mem::take(buffer);
                body.extend_from_slice(b"0\r\n\r\n");
                break body;
            }
        }
    } else {
        let length = length.unwrap_or(0);
        while buffer.len() < length {
            if !receive(conn, buffer, stop) {
                break;
            }
        }
        let take = length.min(buffer.len());
        buffer.drain(..take).collect()
    };
    Some((lines, body))
}

/// `bytes.split(separator)`.
fn split(bytes: &[u8], separator: &[u8]) -> Vec<Vec<u8>> {
    let mut parts = Vec::new();
    let mut rest = bytes;
    while let Some(at) = find(rest, separator) {
        parts.push(rest[..at].to_vec());
        rest = &rest[at + separator.len()..];
    }
    parts.push(rest.to_vec());
    parts
}
