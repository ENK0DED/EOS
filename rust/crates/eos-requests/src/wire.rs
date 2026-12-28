//! One request on a connection, as `HTTPAdapter.send` of requests runs it through
//! urllib3 2.8.0 (`connectionpool.py`, `connection.py`, `response.py`) and `http.client`
//! of CPython 3.13: the pool of connections of a session, the request as written to the
//! socket, the status line and the headers as parsed (with the `email` parser of
//! `http.client`), the body as read and decoded, and every failure with the class and
//! text requests gives it.
//!
//! The socket is a blocking `std::net::TcpStream` with the timeouts of Python's
//! `socket.settimeout` (every receive waits at most the read timeout).

use std::collections::VecDeque;
use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rustls::{ClientConfig, ClientConnection};

use eos_time::pystr;

use crate::decoders::{CONTENT_DECODERS, ContentDecoder};
use crate::error::{Class, Error, Result, encode_below};
use crate::headers::Headers;
use crate::prepare::PreparedRequest;
use crate::tls;
use crate::url::{encode_target, parse_url, urlsplit};

/// A timeout in seconds as the caller wrote it: Python prints `10` and `10.0` apart.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Seconds {
    /// An `int`.
    Int(i64),
    /// A `float`.
    Float(f64),
}

impl Seconds {
    /// `str(value)`.
    pub fn repr(self) -> String {
        match self {
            Seconds::Int(n) => n.to_string(),
            Seconds::Float(f) => pystr::float_repr(f),
        }
    }

    pub(crate) fn duration(self) -> Result<Duration> {
        let secs = match self {
            Seconds::Int(n) => n as f64,
            Seconds::Float(f) => f,
        };
        // Validated before: positive and finite.
        Duration::try_from_secs_f64(secs)
            .map_err(|_| Error::unported(format!("a timeout of {} seconds", self.repr())))
    }

    fn positive(self) -> bool {
        match self {
            Seconds::Int(n) => n > 0,
            Seconds::Float(f) => f > 0.0,
        }
    }
}

/// `timeout=` of a call: one value for both, or `(connect, read)`; `None` waits forever.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Timeout {
    /// The timeout of the connect.
    pub connect: Option<Seconds>,
    /// The timeout of every receive.
    pub read: Option<Seconds>,
    /// Whether the caller passed a `(connect, read)` tuple: requests words an invalid
    /// value of a tuple differently.
    pub pair: bool,
}

impl Timeout {
    /// `timeout=value`.
    pub fn both(value: Seconds) -> Self {
        Timeout {
            connect: Some(value),
            read: Some(value),
            pair: false,
        }
    }

    /// `timeout=(connect, read)`.
    pub fn pair(connect: Option<Seconds>, read: Option<Seconds>) -> Self {
        Timeout {
            connect,
            read,
            pair: true,
        }
    }

    /// `urllib3.Timeout._validate_timeout` of both values; for a tuple, requests'
    /// `HTTPAdapter.send` replaces the `ValueError` by its own text.
    fn validate(&self) -> Result<()> {
        let checked = self.validate_values();
        match checked {
            Err(error) if self.pair && error.class() == Class::ValueError => {
                let text = |value: Option<Seconds>| value.map_or("None".to_owned(), Seconds::repr);
                Err(Error::new(
                    Class::ValueError,
                    format!(
                        "Invalid timeout ({}, {}). Pass a (connect, read) timeout tuple, or a \
                         single float to set both timeouts to the same value.",
                        text(self.connect),
                        text(self.read)
                    ),
                ))
            }
            other => other,
        }
    }

    fn validate_values(&self) -> Result<()> {
        for (name, value) in [("connect", self.connect), ("read", self.read)] {
            if let Some(value) = value {
                if let Seconds::Float(f) = value
                    && !f.is_finite()
                {
                    return Err(Error::unported(format!(
                        "a {name} timeout of {}",
                        value.repr()
                    )));
                }
                if !value.positive() {
                    return Err(Error::new(
                        Class::ValueError,
                        format!(
                            "Attempted to set {name} timeout to {}, but the timeout cannot be \
                             set to a value less than or equal to 0.",
                            value.repr()
                        ),
                    ));
                }
            }
        }
        Ok(())
    }
}

/// `repr(bytes)`.
pub fn bytes_repr(bytes: &[u8]) -> String {
    let quote = if bytes.contains(&b'\'') && !bytes.contains(&b'"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::from("b");
    out.push(quote);
    for &b in bytes {
        match b {
            b'\\' => out.push_str("\\\\"),
            b'\t' => out.push_str("\\t"),
            b'\n' => out.push_str("\\n"),
            b'\r' => out.push_str("\\r"),
            _ if char::from(b) == quote => {
                out.push('\\');
                out.push(quote);
            }
            0x20..=0x7e => out.push(char::from(b)),
            _ => out.push_str(&format!("\\x{b:02x}")),
        }
    }
    out.push(quote);
    out
}

/// The `OSError` subclass CPython raises for an errno (Linux numbers).
fn os_error_class(errno: i32) -> &'static str {
    match errno {
        11 | 114 | 115 => "BlockingIOError",
        32 | 108 => "BrokenPipeError",
        103 => "ConnectionAbortedError",
        111 => "ConnectionRefusedError",
        104 => "ConnectionResetError",
        110 => "TimeoutError",
        4 => "InterruptedError",
        1 | 13 => "PermissionError",
        _ => "OSError",
    }
}

/// `os.strerror(errno)`: glibc's text, which `std::io::Error` shows too.
fn strerror(errno: i32) -> String {
    let text = io::Error::from_raw_os_error(errno).to_string();
    match text.rfind(" (os error ") {
        Some(at) => text[..at].to_owned(),
        None => text,
    }
}

/// A failed socket operation as Python sees it.
#[derive(Clone, Debug)]
pub(crate) enum SockError {
    /// `TimeoutError('timed out')` of a socket timeout.
    Timeout,
    /// `OSError(errno, strerror)`.
    Os(i32),
    /// An error without an errno that the port cannot name.
    Other(String),
    /// A limit of the port that Python does not have: the text of its `ConnectionError`.
    Limit(String),
    /// A failure of TLS (requests' `SSLError`): the text of the port.
    Tls(String),
}

impl SockError {
    pub(crate) fn from_io(error: &io::Error) -> SockError {
        if let Some(tls) = error
            .get_ref()
            .and_then(|inner| inner.downcast_ref::<rustls::Error>())
        {
            return SockError::Tls(format!("EOS TLS: {tls}"));
        }
        if matches!(
            error.kind(),
            io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
        ) {
            return SockError::Timeout;
        }
        match error.raw_os_error() {
            Some(errno) => SockError::Os(errno),
            None => SockError::Other(error.to_string()),
        }
    }

    /// `repr(error)`.
    fn repr(&self) -> Result<String> {
        match self {
            SockError::Timeout => Ok("TimeoutError('timed out')".to_owned()),
            SockError::Os(errno) => Ok(format!(
                "{}({errno}, {})",
                os_error_class(*errno),
                pystr::repr(&strerror(*errno))
            )),
            SockError::Other(text) => Err(Error::unported(format!("a socket error: {text}"))),
            SockError::Limit(text) => Err(Error::new(Class::ConnectionError, text.clone())),
            SockError::Tls(text) => Err(Error::new(Class::SslError, text.clone())),
        }
    }

    /// `str(error)`.
    pub(crate) fn text(&self) -> Result<String> {
        match self {
            SockError::Timeout => Ok("timed out".to_owned()),
            SockError::Os(errno) => Ok(format!("[Errno {errno}] {}", strerror(*errno))),
            SockError::Other(text) => Err(Error::unported(format!("a socket error: {text}"))),
            SockError::Limit(text) => Err(Error::new(Class::ConnectionError, text.clone())),
            SockError::Tls(text) => Err(Error::new(Class::SslError, text.clone())),
        }
    }
}

/// An open connection: TCP, with a TLS session over it for https.
#[derive(Debug)]
pub(crate) struct Stream {
    tcp: TcpStream,
    tls: Option<Box<ClientConnection>>,
}

impl Stream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            let read = match self.tls.as_mut() {
                Some(session) => {
                    match rustls::Stream::new(session.as_mut(), &mut self.tcp).read(buf) {
                        // A close without close_notify is the end, as Python's ssl module
                        // takes it (`suppress_ragged_eofs`).
                        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => Ok(0),
                        other => other,
                    }
                }
                None => self.tcp.read(buf),
            };
            match read {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                other => return other,
            }
        }
    }

    /// A new plain connection.
    pub(crate) fn plain(tcp: TcpStream) -> Self {
        Stream { tcp, tls: None }
    }

    /// The read and write timeouts of the socket; `None`: [`MAX_ANSWER_TIME`].
    pub(crate) fn set_timeouts(&self, timeout: Option<Duration>) {
        let wait = Some(timeout.unwrap_or(MAX_ANSWER_TIME));
        let _ = self.tcp.set_read_timeout(wait);
        let _ = self.tcp.set_write_timeout(wait);
    }

    pub(crate) fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
        match self.tls.as_mut() {
            Some(session) => rustls::Stream::new(session.as_mut(), &mut self.tcp).write_all(bytes),
            None => self.tcp.write_all(bytes),
        }
    }

    /// The TLS handshake of a new https connection, under the connect timeout as
    /// urllib3 does it.
    pub(crate) fn handshake(
        &mut self,
        config: Arc<ClientConfig>,
        host: &str,
        timeout: Option<Duration>,
    ) -> std::result::Result<(), SockError> {
        let mut session = tls::session(config, host).map_err(SockError::Tls)?;
        let wait = Some(timeout.unwrap_or(MAX_ANSWER_TIME));
        let _ = self.tcp.set_read_timeout(wait);
        let _ = self.tcp.set_write_timeout(wait);
        let started = Instant::now();
        while session.is_handshaking() {
            if started.elapsed() >= MAX_ANSWER_TIME {
                return Err(SockError::Timeout);
            }
            match session.complete_io(&mut self.tcp) {
                Ok(_) => {}
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => {
                    return Err(SockError::Tls(
                        "EOS TLS: the server closed the connection in the handshake".to_owned(),
                    ));
                }
                Err(e) => return Err(SockError::from_io(&e)),
            }
        }
        self.tls = Some(Box::new(session));
        Ok(())
    }

    /// `is_connection_dropped`: readable at once (closed by the server, or data that
    /// nobody asked for).
    fn dropped(&self) -> bool {
        if self.tcp.set_nonblocking(true).is_err() {
            return true;
        }
        let mut probe = [0u8; 1];
        let dropped = !matches!(
            self.tcp.peek(&mut probe),
            Err(ref e) if e.kind() == io::ErrorKind::WouldBlock
        );
        dropped || self.tcp.set_nonblocking(false).is_err()
    }
}

/// The key of a pool of urllib3: scheme, host and port.
#[derive(Clone, Debug, PartialEq, Eq)]
struct PoolKey {
    scheme: String,
    host: String,
    port: u16,
}

impl PoolKey {
    /// `str(pool)`: `HTTPConnectionPool(host='...', port=...)`.
    fn describe(&self) -> String {
        format!(
            "{}(host={}, port={})",
            if self.scheme == "https" {
                "HTTPSConnectionPool"
            } else {
                "HTTPConnectionPool"
            },
            pystr::repr(&self.host),
            self.port
        )
    }

    /// `str(conn)` of urllib3's connection: `HTTPConnection(host='...', port=...)`.
    fn connection_str(&self) -> String {
        format!(
            "{}(host={}, port={})",
            if self.scheme == "https" {
                "HTTPSConnection"
            } else {
                "HTTPConnection"
            },
            pystr::repr(&self.host),
            self.port
        )
    }

    /// `repr(conn)`: `<HTTPConnection(host='...', port=...) at 0x...>`, with the address of
    /// the object (normalized away by the cases).
    fn connection_repr(&self, address: usize) -> String {
        format!("<{} at {address:#x}>", self.connection_str())
    }
}

/// The connection pools of a call (the `PoolManager` of its session): the idle
/// connections.
#[derive(Debug, Default)]
pub struct Pools {
    idle: Vec<(PoolKey, Stream)>,
}

impl Pools {
    fn take(&mut self, key: &PoolKey) -> Option<Stream> {
        let at = self.idle.iter().rposition(|(k, _)| k == key)?;
        let (_, stream) = self.idle.remove(at);
        if stream.dropped() { None } else { Some(stream) }
    }

    fn put(&mut self, key: PoolKey, stream: Stream) {
        self.idle.push((key, stream));
    }
}

/// The message of the response headers: `(name, value)` as `email` parses them
/// (`compat32`), in order.
pub(crate) type Message = Vec<(String, String)>;

pub(crate) fn message_get<'a>(message: &'a Message, name: &str) -> Option<&'a str> {
    let name = pystr::lower(name);
    message
        .iter()
        .find(|(k, _)| pystr::lower(k) == name)
        .map(|(_, v)| v.as_str())
}

/// The lines of a text as `io.StringIO(newline='').readlines()` cuts them: after
/// `\r\n`, `\r` or `\n`.
fn crack_lines(text: &str) -> Vec<&str> {
    let mut lines = Vec::new();
    let bytes = text.as_bytes();
    let mut start = 0;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\n' => {
                lines.push(&text[start..=i]);
                start = i + 1;
            }
            b'\r' => {
                let end = if bytes.get(i + 1) == Some(&b'\n') {
                    i + 1
                } else {
                    i
                };
                lines.push(&text[start..=end]);
                i = end;
                start = end + 1;
            }
            _ => {}
        }
        i += 1;
    }
    if start < bytes.len() {
        lines.push(&text[start..]);
    }
    lines
}

/// `headerRE` of `email.feedparser`: `^(From |[\041-\071\073-\176]*:|[\t ])`.
fn is_header_line(line: &str) -> bool {
    if line.starts_with("From ") || line.starts_with('\t') || line.starts_with(' ') {
        return true;
    }
    for c in line.chars() {
        match c {
            ':' => return true,
            '\u{21}'..='\u{39}' | '\u{3b}'..='\u{7e}' => {}
            _ => return false,
        }
    }
    false
}

/// `email.parser.Parser().parsestr(text)` for the headers (`FeedParser._parsegen` and
/// `_parse_headers` with `compat32`).
fn parse_message(text: &str) -> Message {
    let mut lines = Vec::new();
    for line in crack_lines(text) {
        if !is_header_line(line) {
            break;
        }
        lines.push(line);
    }
    let mut message = Message::new();
    let mut last: Vec<&str> = Vec::new();
    let flush = |last: &mut Vec<&str>, message: &mut Message| {
        if let Some(first) = last.first() {
            let (name, value) = first.split_once(':').unwrap_or((first, ""));
            let mut value = value.trim_start_matches([' ', '\t']).to_owned();
            for more in &last[1..] {
                value.push_str(more);
            }
            let value = value.trim_end_matches(['\r', '\n']).to_owned();
            message.push((name.to_owned(), value));
        }
        last.clear();
    };
    let count = lines.len();
    for (lineno, line) in lines.into_iter().enumerate() {
        if line.starts_with(' ') || line.starts_with('\t') {
            if !last.is_empty() {
                last.push(line);
            }
            continue;
        }
        flush(&mut last, &mut message);
        if line.starts_with("From ") {
            if lineno + 1 == count && lineno != 0 {
                // Pushed back as the first line of the body.
                return message;
            }
            continue;
        }
        match line.find(':') {
            Some(0) | None => {}
            Some(_) => last.push(line),
        }
    }
    flush(&mut last, &mut message);
    message
}

/// `_normalize_header_value` of urllib3: an obsolete line fold `(OWS) CRLF (WS)+` is one
/// space.
fn unfold(value: &str) -> String {
    if !value.contains("\r\n") {
        return value.to_owned();
    }
    let bytes = value.as_bytes();
    let ws = |b: u8| b == b' ' || b == b'\t';
    let mut out = String::new();
    let mut i = 0;
    let mut copied = 0;
    while i < bytes.len() {
        let run_start = i;
        let mut j = i;
        if ws(bytes[i]) && (i == 0 || !ws(bytes[i - 1])) {
            while j < bytes.len() && ws(bytes[j]) {
                j += 1;
            }
        }
        let fold_at = if bytes[j..].starts_with(b"\r\n") {
            Some(j)
        } else if bytes[i..].starts_with(b"\r\n") {
            Some(i)
        } else {
            None
        };
        if let Some(at) = fold_at {
            let mut end = at + 2;
            if end < bytes.len() && ws(bytes[end]) {
                while end < bytes.len() && ws(bytes[end]) {
                    end += 1;
                }
                let start = if at == j { run_start } else { i };
                out.push_str(&value[copied..start]);
                out.push(' ');
                copied = end;
                i = end;
                continue;
            }
        }
        i += 1;
    }
    out.push_str(&value[copied..]);
    out
}

/// The most bytes the port reads of one answer, head and body as sent, and the most
/// bytes of a decoded body. Python reads without limit; the providers of EOS get answers
/// of a few megabytes.
pub const MAX_ANSWER_BYTES: usize = 64 * 1024 * 1024;

/// The longest the port reads one answer, however the server trickles it. Python waits
/// as long as every receive takes less than the read timeout, or forever without one.
pub const MAX_ANSWER_TIME: Duration = Duration::from_secs(600);

/// The `ConnectionError` of an answer beyond [`MAX_ANSWER_BYTES`].
pub(crate) fn too_large() -> String {
    format!("EOS: the answer exceeds the limit of {MAX_ANSWER_BYTES} bytes")
}

/// The buffered reader of a response (`sock.makefile("rb")`): each response has its own;
/// what it read ahead is lost with it.
#[derive(Debug)]
pub(crate) struct Buffer {
    data: Vec<u8>,
    pos: usize,
    eof: bool,
    /// The read timeout of the call: the longest one receive may wait.
    read_timeout: Option<Duration>,
    started: Instant,
    received: usize,
}

impl Buffer {
    pub(crate) fn new(read_timeout: Option<Duration>) -> Self {
        Buffer {
            data: Vec::new(),
            pos: 0,
            eof: false,
            read_timeout,
            started: Instant::now(),
            received: 0,
        }
    }

    fn fill(&mut self, stream: &mut Stream) -> std::result::Result<bool, SockError> {
        if self.eof {
            return Ok(false);
        }
        if self.pos > 0 && self.pos == self.data.len() {
            self.data.clear();
            self.pos = 0;
        }
        let late = || {
            SockError::Limit(format!(
                "EOS: the answer took longer than {} seconds",
                MAX_ANSWER_TIME.as_secs()
            ))
        };
        let Some(remaining) = MAX_ANSWER_TIME
            .checked_sub(self.started.elapsed())
            .filter(|left| !left.is_zero())
        else {
            return Err(late());
        };
        let wait = self.read_timeout.map_or(remaining, |t| t.min(remaining));
        let _ = stream.tcp.set_read_timeout(Some(wait));
        let mut chunk = [0u8; 8192];
        match stream.read(&mut chunk) {
            Ok(0) => {
                self.eof = true;
                Ok(false)
            }
            Ok(n) => {
                self.received += n;
                if self.received > MAX_ANSWER_BYTES {
                    return Err(SockError::Limit(too_large()));
                }
                self.data.extend_from_slice(&chunk[..n]);
                Ok(true)
            }
            Err(e) => match SockError::from_io(&e) {
                SockError::Timeout if self.started.elapsed() >= MAX_ANSWER_TIME => Err(late()),
                other => Err(other),
            },
        }
    }

    fn available(&self) -> &[u8] {
        &self.data[self.pos..]
    }

    fn take(&mut self, n: usize) -> Vec<u8> {
        let out = self.data[self.pos..self.pos + n].to_vec();
        self.pos += n;
        out
    }

    /// `readline(limit)`.
    pub(crate) fn readline(
        &mut self,
        stream: &mut Stream,
        limit: usize,
    ) -> std::result::Result<Vec<u8>, SockError> {
        loop {
            let available = self.available();
            if let Some(at) = available.iter().position(|&b| b == b'\n')
                && at < limit
            {
                return Ok(self.take(at + 1));
            }
            if available.len() >= limit {
                return Ok(self.take(limit));
            }
            if !self.fill(stream)? {
                let n = self.available().len();
                return Ok(self.take(n));
            }
        }
    }

    /// `read(n)`: `n` bytes, or fewer at the end of the stream.
    pub(crate) fn read(
        &mut self,
        stream: &mut Stream,
        n: usize,
    ) -> std::result::Result<Vec<u8>, SockError> {
        while self.available().len() < n {
            if !self.fill(stream)? {
                break;
            }
        }
        let n = n.min(self.available().len());
        Ok(self.take(n))
    }
}

pub(crate) const MAXLINE: usize = 65536;
const MAXHEADERS: usize = 100;
const MAX_CHUNK_LINE: usize = 65536;
const READ_CHUNK: usize = 10240;

/// An exception of `http.client` while reading the response head: its `repr`.
pub(crate) enum HeadError {
    Sock(SockError),
    /// An exception of `http.client`: its class and `str()` (its one argument).
    Http(&'static str, String),
}

impl HeadError {
    /// `repr()` of the exception of `http.client`.
    fn http_repr(class: &str, message: &str) -> String {
        format!("{class}({})", pystr::repr(message))
    }
}

/// The head of a response as `http.client` reads it.
pub(crate) struct Head {
    pub(crate) status: u16,
    pub(crate) reason: String,
    version: u8,
    pub(crate) message: Message,
}

/// `str.split(None, n)` of Python.
fn split_whitespace(s: &str, maxsplit: usize) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut rest = s;
    while parts.len() < maxsplit {
        rest = rest.trim_start_matches(pystr::is_space);
        if rest.is_empty() {
            return parts;
        }
        let end = rest.find(pystr::is_space).unwrap_or(rest.len());
        parts.push(&rest[..end]);
        rest = &rest[end..];
    }
    let rest = rest.trim_start_matches(pystr::is_space);
    if !rest.is_empty() {
        parts.push(rest);
    }
    parts
}

fn latin1(bytes: &[u8]) -> String {
    bytes.iter().map(|&b| char::from(b)).collect()
}

/// `_read_status` of `http.client`.
fn read_status(
    buffer: &mut Buffer,
    stream: &mut Stream,
) -> std::result::Result<(String, u16, String), HeadError> {
    let raw = buffer
        .readline(stream, MAXLINE + 1)
        .map_err(HeadError::Sock)?;
    let line = latin1(&raw);
    if raw.len() > MAXLINE {
        return Err(HeadError::Http(
            "LineTooLong",
            "got more than 65536 bytes when reading status line".to_owned(),
        ));
    }
    if raw.is_empty() {
        return Err(HeadError::Http(
            "RemoteDisconnected",
            "Remote end closed connection without response".to_owned(),
        ));
    }
    let bad = || HeadError::Http("BadStatusLine", line.clone());
    let parts = split_whitespace(&line, 2);
    let (version, status, reason) = match parts.as_slice() {
        [v, s, r] => (*v, *s, *r),
        _ => {
            let two = split_whitespace(&line, 1);
            match two.as_slice() {
                [v, s] => (*v, *s, ""),
                _ => ("", "", ""),
            }
        }
    };
    if !version.starts_with("HTTP/") {
        return Err(bad());
    }
    let status = match pystr::int(status) {
        Ok(n) => n.to_string().parse::<i64>().unwrap_or(0),
        Err(_) => return Err(bad()),
    };
    if !(100..=999).contains(&status) {
        return Err(bad());
    }
    Ok((
        version.to_owned(),
        u16::try_from(status).unwrap_or(0),
        reason.to_owned(),
    ))
}

/// `_read_headers` of `http.client`: the lines up to the empty one.
fn read_header_lines(
    buffer: &mut Buffer,
    stream: &mut Stream,
) -> std::result::Result<Vec<u8>, HeadError> {
    let mut lines = 0;
    let mut all = Vec::new();
    loop {
        let line = buffer
            .readline(stream, MAXLINE + 1)
            .map_err(HeadError::Sock)?;
        if line.len() > MAXLINE {
            return Err(HeadError::Http(
                "LineTooLong",
                "got more than 65536 bytes when reading header line".to_owned(),
            ));
        }
        lines += 1;
        if lines > MAXHEADERS {
            return Err(HeadError::Http(
                "HTTPException",
                "got more than 100 headers".to_owned(),
            ));
        }
        let end = line.as_slice() == b"\r\n" || line.as_slice() == b"\n" || line.is_empty();
        all.extend_from_slice(&line);
        if end {
            return Ok(all);
        }
    }
}

/// `HTTPResponse.begin` of `http.client` up to the headers.
pub(crate) fn read_head(
    buffer: &mut Buffer,
    stream: &mut Stream,
) -> std::result::Result<Head, HeadError> {
    let (version, status, reason) = loop {
        let (version, status, reason) = read_status(buffer, stream)?;
        if status != 100 {
            break (version, status, reason);
        }
        read_header_lines(buffer, stream)?;
    };
    let reason = pystr::strip(&reason).to_owned();
    let version = if version == "HTTP/1.0" || version == "HTTP/0.9" {
        10
    } else if version.starts_with("HTTP/1.") {
        11
    } else {
        return Err(HeadError::Http("UnknownProtocol", version));
    };
    let raw = read_header_lines(buffer, stream)?;
    Ok(Head {
        status,
        reason,
        version,
        message: parse_message(&latin1(&raw)),
    })
}

/// `int(value)` of Python as a length: `None` for a negative one.
fn py_length(value: &str) -> std::result::Result<Option<u64>, ()> {
    match pystr::int(value) {
        Ok(n) => {
            let text = n.to_string();
            if text.starts_with('-') {
                Ok(None)
            } else {
                text.parse::<u64>().map(Some).map_err(|_| ())
            }
        }
        Err(_) => Err(()),
    }
}

/// The head of a response and the state of reading its body (`http.client`'s
/// `HTTPResponse` inside urllib3's `HTTPResponse`).
#[derive(Debug)]
pub(crate) struct WireResponse {
    /// `status`.
    pub status: u16,
    /// `reason`.
    pub reason: String,
    /// The headers urllib3 hands to requests: each name once (first spelling), its
    /// values joined with `", "`.
    pub headers: Headers,
    stream: Option<Stream>,
    key: PoolKey,
    buffer: Buffer,
    /// `http.client`: `fp is not None`.
    fp_open: bool,
    head_request: bool,
    /// `http.client`: `length`.
    hc_length: Option<u64>,
    will_close: bool,
    /// urllib3: `chunked`.
    chunked: bool,
    length_remaining: Option<u64>,
    fp_bytes_read: u64,
    chunk_left: Option<u64>,
    decoder: Option<ContentDecoder>,
    decoder_initialized: bool,
    content_encoding: String,
    decoded: VecDeque<u8>,
    failed: bool,
}

/// A failure while reading the body, before requests names it.
enum BodyError {
    /// urllib3's `ProtocolError`: `str()` of it.
    Protocol(String),
    /// urllib3's `DecodeError`: `str()` of it.
    Decode(String),
    /// urllib3's `ReadTimeoutError` of the body.
    ReadTimeout,
    /// A limit of the port ([`MAX_ANSWER_BYTES`], [`MAX_ANSWER_TIME`]): the text of its
    /// `ConnectionError`.
    Limit(String),
    /// An exception that passes urllib3 and requests unchanged.
    Raised(Error),
    /// Not ported.
    Unported(Error),
}

impl WireResponse {
    fn close(&mut self) {
        self.fp_open = false;
        self.stream = None;
        self.failed = true;
    }

    /// `HTTPResponse._error_catcher` of urllib3 around a socket error.
    fn caught(&mut self, error: SockError) -> BodyError {
        self.close();
        match error {
            SockError::Timeout => BodyError::ReadTimeout,
            SockError::Limit(text) => BodyError::Limit(text),
            SockError::Tls(text) => BodyError::Raised(Error::new(Class::SslError, text)),
            other => match other.repr() {
                Ok(repr) => BodyError::Protocol(format!(
                    "({}, {repr})",
                    pystr::repr(&format!("Connection broken: {repr}"))
                )),
                Err(e) => BodyError::Unported(e),
            },
        }
    }

    fn incomplete(&mut self, read: usize, expected: usize) -> BodyError {
        self.close();
        let repr = format!("IncompleteRead({read} bytes read, {expected} more expected)");
        BodyError::Protocol(format!(
            "({}, {repr})",
            pystr::repr(&format!("Connection broken: {repr}"))
        ))
    }

    /// `http.client.HTTPResponse.read(amt)` of a response that is not chunked.
    fn hc_read(&mut self, amt: usize) -> std::result::Result<Vec<u8>, BodyError> {
        if !self.fp_open {
            return Ok(Vec::new());
        }
        if self.head_request {
            self.fp_open = false;
            return Ok(Vec::new());
        }
        let mut amt = amt;
        if let Some(length) = self.hc_length {
            amt = amt.min(usize::try_from(length).unwrap_or(usize::MAX));
        }
        let Some(stream) = self.stream.as_mut() else {
            return Ok(Vec::new());
        };
        let data = match self.buffer.read(stream, amt) {
            Ok(data) => data,
            Err(error) => return Err(self.caught(error)),
        };
        if data.is_empty() && amt > 0 {
            self.fp_open = false;
        } else if let Some(length) = self.hc_length {
            let length = length - data.len() as u64;
            self.hc_length = Some(length);
            if length == 0 {
                self.fp_open = false;
            }
        }
        Ok(data)
    }

    /// `HTTPResponse._raw_read(amt)` of urllib3.
    fn raw_read(&mut self, amt: usize) -> std::result::Result<Vec<u8>, BodyError> {
        let data = if self.fp_open {
            self.hc_read(amt)?
        } else {
            Vec::new()
        };
        if amt != 0 && data.is_empty() {
            self.fp_open = false;
            if let Some(remaining) = self.length_remaining
                && remaining != 0
            {
                self.close();
                let repr = format!(
                    "IncompleteRead({} bytes read, {remaining} more expected)",
                    self.fp_bytes_read
                );
                return Err(BodyError::Protocol(format!(
                    "({}, {repr})",
                    pystr::repr(&format!("Connection broken: {repr}"))
                )));
            }
        }
        if !data.is_empty() {
            self.fp_bytes_read += data.len() as u64;
            if let Some(remaining) = self.length_remaining {
                self.length_remaining = Some(remaining.saturating_sub(data.len() as u64));
            }
        }
        Ok(data)
    }

    fn init_decoder(&mut self) -> std::result::Result<(), BodyError> {
        if self.decoder_initialized {
            return Ok(());
        }
        let encoding = self.content_encoding.clone();
        let decodable = CONTENT_DECODERS.contains(&encoding.as_str())
            || (encoding.contains(',')
                && encoding
                    .split(',')
                    .any(|e| CONTENT_DECODERS.contains(&pystr::strip(e))));
        if decodable {
            self.decoder = Some(ContentDecoder::for_mode(&encoding).map_err(BodyError::Decode)?);
        }
        self.decoder_initialized = true;
        Ok(())
    }

    /// `HTTPResponse._decode(data, decode_content=True, flush_decoder, max_length)`.
    fn decode(
        &mut self,
        data: &[u8],
        flush: bool,
        max_length: i64,
    ) -> std::result::Result<Vec<u8>, BodyError> {
        let max_length = if flush { -1 } else { max_length };
        let mut out = match self.decoder.as_mut() {
            Some(decoder) => match decoder.decompress(data, max_length) {
                Ok(out) => out,
                Err(error) => {
                    return Err(BodyError::Decode(format!(
                        "({}, {})",
                        pystr::repr(&format!(
                            "Received response with content-encoding: {}, but failed to \
                             decode it.",
                            self.content_encoding
                        )),
                        error.repr()
                    )));
                }
            },
            None => data.to_vec(),
        };
        if flush && let Some(decoder) = self.decoder.as_mut() {
            let mut tail = decoder.decompress(&[], -1).unwrap_or_default();
            tail.extend(decoder.flush());
            out.extend(tail);
        }
        Ok(out)
    }

    fn has_tail(&self) -> bool {
        self.decoder
            .as_ref()
            .is_some_and(ContentDecoder::has_unconsumed_tail)
    }

    fn take_decoded(&mut self, n: usize) -> Vec<u8> {
        let n = n.min(self.decoded.len());
        self.decoded.drain(..n).collect()
    }

    /// `HTTPResponse.read(amt=10240, decode_content=True)` of urllib3.
    fn read(&mut self) -> std::result::Result<Vec<u8>, BodyError> {
        self.init_decoder()?;
        let amt = READ_CHUNK;
        if self.has_tail() && self.decoded.len() < amt {
            let room = (amt - self.decoded.len()) as i64;
            let decoded = self.decode(&[], false, room)?;
            self.decoded.extend(decoded);
        }
        if self.decoded.len() >= amt {
            return Ok(self.take_decoded(amt));
        }
        let mut data = self.raw_read(amt)?;
        let flush = data.is_empty();
        if data.is_empty() && self.decoded.is_empty() && !self.has_tail() {
            return Ok(data);
        }
        let room = (amt - self.decoded.len()) as i64;
        let decoded = self.decode(&data, flush, room)?;
        self.decoded.extend(decoded);
        while self.decoded.len() < amt && !data.is_empty() {
            data = self.raw_read(amt)?;
            let room = (amt - self.decoded.len()) as i64;
            let decoded = self.decode(&data, flush, room)?;
            self.decoded.extend(decoded);
        }
        Ok(self.take_decoded(amt))
    }

    fn readline_raw(&mut self, limit: usize) -> std::result::Result<Vec<u8>, BodyError> {
        let Some(stream) = self.stream.as_mut() else {
            return Ok(Vec::new());
        };
        match self.buffer.readline(stream, limit) {
            Ok(line) => Ok(line),
            Err(error) => Err(self.caught(error)),
        }
    }

    /// `http.client.HTTPResponse._safe_read(amt)`.
    fn safe_read(&mut self, amt: usize) -> std::result::Result<Vec<u8>, BodyError> {
        let Some(stream) = self.stream.as_mut() else {
            return Err(self.incomplete(0, amt));
        };
        let data = match self.buffer.read(stream, amt) {
            Ok(data) => data,
            Err(error) => return Err(self.caught(error)),
        };
        if data.len() < amt {
            return Err(self.incomplete(data.len(), amt - data.len()));
        }
        Ok(data)
    }

    /// `HTTPResponse._update_chunk_length` of urllib3.
    fn update_chunk_length(&mut self) -> std::result::Result<(), BodyError> {
        if self.chunk_left.is_some() {
            return Ok(());
        }
        let line = self.readline_raw(MAX_CHUNK_LINE + 1)?;
        if line.len() > MAX_CHUNK_LINE {
            self.close();
            return Err(BodyError::Protocol(
                "Response chunk size line exceeded maximum allowed length".to_owned(),
            ));
        }
        let size = match line.iter().position(|&b| b == b';') {
            Some(at) => &line[..at],
            None => &line[..],
        };
        match int_base16(size) {
            Some(Ok(n)) => {
                self.chunk_left = Some(n);
                Ok(())
            }
            Some(Err(error)) => {
                self.close();
                Err(BodyError::Raised(error))
            }
            None => {
                self.close();
                if size.is_empty() {
                    Err(BodyError::Protocol("Response ended prematurely".to_owned()))
                } else {
                    let repr = format!(
                        "InvalidChunkLength(got length {}, {} bytes read)",
                        bytes_repr(size),
                        self.fp_bytes_read
                    );
                    Err(BodyError::Protocol(format!(
                        "({}, {repr})",
                        pystr::repr(&format!("Connection broken: {repr}"))
                    )))
                }
            }
        }
    }

    /// `HTTPResponse._handle_chunk(amt=10240)` of urllib3.
    fn handle_chunk(&mut self) -> std::result::Result<Vec<u8>, BodyError> {
        let left = usize::try_from(self.chunk_left.unwrap_or(0)).unwrap_or(usize::MAX);
        if READ_CHUNK < left {
            let value = self.safe_read(READ_CHUNK)?;
            self.chunk_left = Some((left - READ_CHUNK) as u64);
            Ok(value)
        } else {
            let value = self.safe_read(left)?;
            self.safe_read(2)?;
            self.chunk_left = None;
            Ok(value)
        }
    }

    /// `HTTPResponse.read_chunked(amt=10240, decode_content=True)` of urllib3.
    fn read_chunked(&mut self, content: &mut Vec<u8>) -> std::result::Result<(), BodyError> {
        self.init_decoder()?;
        if self.head_request {
            self.fp_open = false;
            return Ok(());
        }
        if !self.fp_open {
            return Ok(());
        }
        loop {
            let chunk = if self.has_tail() {
                Vec::new()
            } else {
                self.update_chunk_length()?;
                if self.chunk_left == Some(0) {
                    break;
                }
                self.handle_chunk()?
            };
            let decoded = self.decode(&chunk, false, READ_CHUNK as i64)?;
            extend_limited(content, decoded)?;
        }
        if let Some(decoder) = self.decoder.as_mut() {
            let mut tail = decoder.decompress(&[], -1).unwrap_or_default();
            tail.extend(decoder.flush());
            content.extend(tail);
        }
        loop {
            let line = self.readline_raw(MAX_CHUNK_LINE + 1)?;
            if line.len() > MAX_CHUNK_LINE {
                self.close();
                return Err(BodyError::Protocol(
                    "Response chunk trailer line exceeded maximum allowed length".to_owned(),
                ));
            }
            if line.is_empty() || line.as_slice() == b"\r\n" {
                break;
            }
        }
        self.fp_open = false;
        Ok(())
    }

    /// `b"".join(Response.iter_content(10240))` of requests: the decoded body.
    pub(crate) fn content(&mut self) -> Result<Vec<u8>> {
        let mut content = Vec::new();
        let outcome = if self.chunked {
            self.read_chunked(&mut content)
        } else {
            (|| {
                while self.fp_open || !self.decoded.is_empty() || self.has_tail() {
                    let data = self.read()?;
                    extend_limited(&mut content, data)?;
                }
                Ok(())
            })()
        };
        match outcome {
            Ok(()) => Ok(content),
            Err(error) => {
                self.close();
                Err(match error {
                    BodyError::Protocol(text) => Error::new(Class::ChunkedEncodingError, text),
                    BodyError::Decode(text) => Error::new(Class::ContentDecodingError, text),
                    BodyError::ReadTimeout => Error::new(
                        Class::ConnectionError,
                        format!("{}: Read timed out.", self.key.describe()),
                    ),
                    BodyError::Limit(text) => Error::new(Class::ConnectionError, text),
                    BodyError::Raised(error) | BodyError::Unported(error) => error,
                })
            }
        }
    }

    /// The connection back to the pool when the body was read to its end and the server
    /// keeps it open (`release_conn`).
    pub(crate) fn release(mut self, pools: &mut Pools) {
        if self.failed || self.fp_open || self.will_close {
            return;
        }
        if let Some(stream) = self.stream.take() {
            pools.put(self.key.clone(), stream);
        }
    }
}

/// `content += data`, within [`MAX_ANSWER_BYTES`].
fn extend_limited(content: &mut Vec<u8>, data: Vec<u8>) -> std::result::Result<(), BodyError> {
    if content.len() + data.len() > MAX_ANSWER_BYTES {
        return Err(BodyError::Limit(too_large()));
    }
    content.extend(data);
    Ok(())
}

/// `int(line, 16)` of Python on bytes as urllib3 goes on with it: `None` for a
/// `ValueError` of `int`. A negative size makes `http.client` read a negative length,
/// whose `ValueError` passes urllib3 and requests unchanged. A size beyond 2**64 is
/// `u64::MAX`: no server sends as much, and the read fails as for any short chunk.
pub(crate) fn int_base16(raw: &[u8]) -> Option<Result<u64>> {
    let text: String = raw.iter().map(|&b| char::from(b)).collect();
    if !raw.is_ascii() {
        return None;
    }
    let trimmed =
        text.trim_matches(|c: char| matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0b' | '\x0c'));
    let (negative, body) = match trimmed.as_bytes().first() {
        Some(b'-') => (true, &trimmed[1..]),
        Some(b'+') => (false, &trimmed[1..]),
        _ => (false, trimmed),
    };
    let body = body
        .strip_prefix("0x")
        .or_else(|| body.strip_prefix("0X"))
        .map_or(body, |rest| rest.strip_prefix('_').unwrap_or(rest));
    if body.is_empty() || body.starts_with('_') || body.ends_with('_') || body.contains("__") {
        return None;
    }
    let digits: String = body.chars().filter(|&c| c != '_').collect();
    if !digits.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let value = u128::from_str_radix(&digits, 16).ok();
    Some(match value {
        Some(0) => Ok(0),
        _ if negative => Err(Error::new(
            Class::ValueError,
            "read length must be non-negative or -1",
        )),
        Some(v) => Ok(u64::try_from(v).unwrap_or(u64::MAX)),
        None => Ok(u64::MAX),
    })
}

/// The methods without a body for urllib3 (`_METHODS_NOT_EXPECTING_BODY`).
const NO_BODY_METHODS: [&str; 6] = ["GET", "HEAD", "DELETE", "TRACE", "OPTIONS", "CONNECT"];

/// The bytes `HTTPConnection.request` of urllib3 writes: the head and the body.
fn write_request(
    key: &PoolKey,
    method: &str,
    target: &str,
    headers: &Headers,
    body: Option<&[u8]>,
) -> Result<Vec<u8>> {
    if let Some(bad) = method
        .chars()
        .find(|&c| !(c.is_ascii_alphanumeric() || "-!#$%&'*+.^_`|~".contains(c)))
    {
        return Err(Error::new(
            Class::ValueError,
            format!(
                "Method cannot contain non-token characters {} (found at least {})",
                pystr::repr(method),
                pystr::repr(&bad.to_string())
            ),
        ));
    }
    if target.chars().any(|c| c <= ' ' || c == '\x7f') {
        return Err(Error::unported(
            "a request target with control characters (http.client.InvalidURL)",
        ));
    }
    let keys: Vec<String> = headers
        .items()
        .iter()
        .map(|(k, _)| pystr::lower(k))
        .collect();
    let has = |name: &str| keys.iter().any(|k| k == name);
    let mut lines: Vec<Vec<u8>> = vec![format!("{method} {target} HTTP/1.1").into_bytes()];
    let mut put = |name: &str, value: &str| -> Result<()> {
        let mut line = encode_below("ascii", name, 128)?;
        line.extend_from_slice(b": ");
        line.extend(encode_below("latin-1", value, 256)?);
        lines.push(line);
        Ok(())
    };
    if !has("host") {
        let default_port = if key.scheme == "https" { 443 } else { 80 };
        if key.port == default_port {
            put("Host", &key.host)?;
        } else {
            put("Host", &format!("{}:{}", key.host, key.port))?;
        }
    }
    if !has("accept-encoding") {
        put("Accept-Encoding", "identity")?;
    }
    let mut chunked = false;
    if has("content-length") {
    } else if has("transfer-encoding") {
        chunked = true;
    } else {
        match body {
            Some(body) => put("Content-Length", &body.len().to_string())?,
            None => {
                if !NO_BODY_METHODS.contains(&pystr::upper(method).as_str()) {
                    put("Content-Length", "0")?;
                }
            }
        }
    }
    if !has("user-agent") {
        put("User-Agent", "python-urllib3/2.8.0")?;
    }
    for (name, value) in headers.items() {
        put(name, value)?;
    }
    let mut out = lines.join(&b"\r\n"[..]);
    out.extend_from_slice(b"\r\n\r\n");
    if let Some(body) = body
        && !body.is_empty()
    {
        if chunked {
            out.extend_from_slice(format!("{:x}\r\n", body.len()).as_bytes());
            out.extend_from_slice(body);
            out.extend_from_slice(b"\r\n");
        } else {
            out.extend_from_slice(body);
        }
    }
    if chunked {
        out.extend_from_slice(b"0\r\n\r\n");
    }
    Ok(out)
}

/// `str(socket.gaierror)` of a failed lookup, from the text of the standard library
/// (`failed to lookup address information: <gai_strerror>`): `[Errno <n>] <text>` with the
/// numbers of glibc.
pub(crate) fn gai_text(rust: &str) -> String {
    const GAI: [(i32, &str); 12] = [
        (-1, "Bad value for ai_flags"),
        (-2, "Name or service not known"),
        (-3, "Temporary failure in name resolution"),
        (-4, "Non-recoverable failure in name resolution"),
        (-5, "No address associated with hostname"),
        (-6, "ai_family not supported"),
        (-7, "ai_socktype not supported"),
        (-8, "Servname not supported for ai_socktype"),
        (-9, "Address family for hostname not supported"),
        (-10, "Memory allocation failure"),
        (-11, "System error"),
        (-12, "Argument buffer overflow"),
    ];
    let text = rust
        .strip_prefix("failed to lookup address information: ")
        .unwrap_or(rust);
    match GAI.iter().find(|(_, known)| *known == text) {
        Some((errno, known)) => format!("[Errno {errno}] {known}"),
        None => text.to_owned(),
    }
}

/// `create_connection` of urllib3: every address of the host, the error of the last.
pub(crate) fn connect(
    host: &str,
    port: u16,
    timeout: Option<Duration>,
) -> std::result::Result<TcpStream, ConnectError> {
    let addresses: Vec<SocketAddr> = match (host, port).to_socket_addrs() {
        Ok(found) => found.collect(),
        Err(error) => return Err(ConnectError::Resolve(gai_text(&error.to_string()))),
    };
    let mut last = None;
    for address in addresses {
        let attempt = match timeout {
            Some(timeout) => TcpStream::connect_timeout(&address, timeout),
            None => TcpStream::connect(address),
        };
        match attempt {
            Ok(stream) => {
                // urllib3's default socket option; no effect a caller sees.
                let _ = stream.set_nodelay(true);
                return Ok(stream);
            }
            Err(error) => last = Some(SockError::from_io(&error)),
        }
    }
    Err(match last {
        Some(error) => ConnectError::Sock(error),
        None => ConnectError::NoAddress,
    })
}

pub(crate) enum ConnectError {
    Sock(SockError),
    /// `socket.gaierror`: its `str()`.
    Resolve(String),
    /// `OSError("getaddrinfo returns an empty list")`.
    NoAddress,
}

/// `HTTPAdapter.send(request, timeout=timeout)` of requests without redirects: the
/// response head, with the body still to read.
pub(crate) fn send(
    pools: &mut Pools,
    request: &PreparedRequest,
    timeout: &Timeout,
    tls_config: Option<&Arc<ClientConfig>>,
) -> Result<WireResponse> {
    // get_connection_with_tls_context: the pool of scheme, host and port; the
    // `ValueError` of a port and the `LocationValueError` of no host become `InvalidURL`.
    let split = urlsplit(&request.url)?;
    let scheme = pystr::lower(&split.scheme);
    let port = split.port().map_err(|e| {
        if e.class() == Class::ValueError {
            Error::new(Class::InvalidUrl, e.message())
        } else {
            e
        }
    })?;
    let Some(host) = split.hostname() else {
        return Err(Error::new(Class::InvalidUrl, "No host specified."));
    };
    let port = port.unwrap_or(if scheme == "https" { 443 } else { 80 });
    let key = PoolKey { scheme, host, port };
    // request_url: the path, `//` at its start made one.
    let mut target = request.path_url()?;
    if target.starts_with("//") {
        target = format!("/{}", target.trim_start_matches('/'));
    }
    timeout.validate()?;
    // urlopen: the target encoded.
    let target = if target.starts_with('/') {
        encode_target(&target)?
    } else {
        parse_url(&target)
            .map_err(|e| Error::new(Class::InvalidUrl, e.message().to_owned()))?
            .url()
    };
    let bytes = write_request(
        &key,
        &request.method,
        &target,
        &request.headers,
        request.body.as_deref(),
    )?;
    let reused = pools.take(&key);
    let address = &key as *const PoolKey as usize;
    let max_retries = |class: Class, reason: String| {
        let pool = key.describe();
        // The names a certificate is valid for are those of the server.
        let known = reason
            .split("; certificate is only")
            .next()
            .unwrap_or_default();
        Error::new(
            class,
            format!("{pool}: Max retries exceeded with url: {target} (Caused by {reason})"),
        )
        .telling(format!("{pool}: Max retries exceeded (Caused by {known})"))
    };
    let mut stream = match reused {
        Some(stream) => stream,
        None => {
            let connect_timeout = timeout.connect.map(Seconds::duration).transpose()?;
            match connect(&key.host, key.port, connect_timeout) {
                Ok(tcp) => {
                    let mut stream = Stream { tcp, tls: None };
                    if key.scheme == "https" {
                        let config = match tls_config {
                            Some(config) => Arc::clone(config),
                            None => tls::default_config().map_err(|text| {
                                Error::new(Class::SslError, format!("EOS TLS: {text}"))
                            })?,
                        };
                        match stream.handshake(config, &key.host, connect_timeout) {
                            Ok(()) => {}
                            // urllib3's `_raise_timeout`: a timeout of the handshake is a
                            // read timeout with the connect timeout as its value.
                            Err(SockError::Timeout) => {
                                return Err(Error::new(
                                    Class::ReadTimeout,
                                    format!(
                                        "{}: Read timed out. (read timeout={})",
                                        key.describe(),
                                        timeout.connect.map_or("None".to_owned(), Seconds::repr)
                                    ),
                                ));
                            }
                            Err(SockError::Tls(text)) => {
                                return Err(max_retries(
                                    Class::SslError,
                                    format!("SSLError({})", pystr::repr(&text)),
                                ));
                            }
                            Err(error) => {
                                return Err(Error::new(
                                    Class::ConnectionError,
                                    format!("('Connection aborted.', {})", error.repr()?),
                                ));
                            }
                        }
                    }
                    stream
                }
                Err(ConnectError::Sock(SockError::Timeout)) => {
                    let message = format!(
                        "Connection to {} timed out. (connect timeout={})",
                        key.host,
                        timeout.connect.map_or("None".to_owned(), Seconds::repr)
                    );
                    return Err(max_retries(
                        Class::ConnectTimeout,
                        format!(
                            "ConnectTimeoutError({}, {})",
                            key.connection_repr(address),
                            pystr::repr(&message)
                        ),
                    ));
                }
                Err(ConnectError::Sock(error)) => {
                    let message = format!(
                        "{}: Failed to establish a new connection: {}",
                        key.connection_str(),
                        error.text()?
                    );
                    return Err(max_retries(
                        Class::ConnectionError,
                        format!("NewConnectionError({})", pystr::repr(&message)),
                    ));
                }
                Err(ConnectError::Resolve(text)) => {
                    let message = format!(
                        "{}: Failed to resolve '{}' ({text})",
                        key.connection_str(),
                        key.host
                    );
                    return Err(max_retries(
                        Class::ConnectionError,
                        format!("NameResolutionError({})", pystr::repr(&message)),
                    ));
                }
                Err(ConnectError::NoAddress) => {
                    let message = format!(
                        "{}: Failed to establish a new connection: getaddrinfo returns an \
                         empty list",
                        key.connection_str()
                    );
                    return Err(max_retries(
                        Class::ConnectionError,
                        format!("NewConnectionError({})", pystr::repr(&message)),
                    ));
                }
            }
        }
    };
    let aborted = |repr: String| {
        Error::new(
            Class::ConnectionError,
            format!("('Connection aborted.', {repr})"),
        )
    };
    let write_timeout = timeout.connect.map(Seconds::duration).transpose()?;
    let _ = stream
        .tcp
        .set_write_timeout(Some(write_timeout.unwrap_or(MAX_ANSWER_TIME)));
    if let Err(error) = stream.write_all(&bytes) {
        match error.raw_os_error() {
            // BrokenPipeError and ECONNRESET: the response may still be readable.
            Some(32 | 104) => {}
            _ => return Err(aborted(SockError::from_io(&error).repr()?)),
        }
    }
    let read_timeout = timeout.read.map(Seconds::duration).transpose()?;
    let mut buffer = Buffer::new(read_timeout);
    let head = match read_head(&mut buffer, &mut stream) {
        Ok(head) => head,
        Err(HeadError::Sock(SockError::Timeout)) => {
            return Err(Error::new(
                Class::ReadTimeout,
                format!(
                    "{}: Read timed out. (read timeout={})",
                    key.describe(),
                    timeout.read.map_or("None".to_owned(), Seconds::repr)
                ),
            ));
        }
        Err(HeadError::Sock(error)) => return Err(aborted(error.repr()?)),
        // The message is what the server sent instead of a status line.
        Err(HeadError::Http(class, message)) => {
            return Err(aborted(HeadError::http_repr(class, &message))
                .telling(format!("('Connection aborted.', {class})")));
        }
    };
    let head_request = request.method == "HEAD";
    // http.client: chunked, will_close and length from the first of each header.
    let hc_chunked = message_get(&head.message, "transfer-encoding")
        .is_some_and(|v| pystr::lower(v) == "chunked");
    let mut will_close = check_close(&head);
    let mut hc_length = None;
    if let Some(length) = message_get(&head.message, "content-length")
        && !length.is_empty()
        && !hc_chunked
    {
        hc_length = py_length(length).ok().flatten();
    }
    let no_body = head.status == 204 || head.status == 304 || (100..200).contains(&head.status);
    if no_body || head_request {
        hc_length = Some(0);
    }
    if !will_close && !hc_chunked && hc_length.is_none() {
        will_close = true;
    }
    // urllib3: the headers merged, chunked and the length from the merged values.
    let mut merged: Vec<(String, Vec<String>)> = Vec::new();
    for (name, value) in &head.message {
        let value = unfold(value);
        let lower = pystr::lower(name);
        match merged.iter_mut().find(|(n, _)| pystr::lower(n) == lower) {
            Some((_, values)) => values.push(value),
            None => merged.push((name.clone(), vec![value])),
        }
    }
    let mut headers = Headers::new();
    for (name, values) in &merged {
        headers.set(name.clone(), values.join(", "));
    }
    let transfer_encoding = pystr::lower(headers.get("transfer-encoding").unwrap_or(""));
    let chunked = transfer_encoding
        .split(',')
        .any(|e| pystr::strip(e) == "chunked");
    let mut length_remaining = None;
    if let Some(value) = headers.get("content-length")
        && !chunked
    {
        let mut lengths: Vec<Option<u64>> = Vec::new();
        let mut invalid = false;
        for part in value.split(',') {
            match py_length(part) {
                Ok(length) => {
                    if !lengths.contains(&length) {
                        lengths.push(length);
                    }
                }
                Err(()) => invalid = true,
            }
        }
        if !invalid {
            if lengths.len() > 1 {
                return Err(Error::new(
                    Class::InvalidHeader,
                    format!("Content-Length contained multiple unmatching values ({value})"),
                ));
            }
            length_remaining = lengths.pop().flatten();
        }
    }
    if no_body || head_request {
        length_remaining = Some(0);
    }
    let content_encoding = pystr::lower(headers.get("content-encoding").unwrap_or(""));
    Ok(WireResponse {
        status: head.status,
        reason: head.reason,
        headers,
        stream: Some(stream),
        key,
        buffer,
        fp_open: true,
        head_request,
        hc_length,
        will_close,
        chunked,
        length_remaining,
        fp_bytes_read: 0,
        chunk_left: None,
        decoder: None,
        decoder_initialized: false,
        content_encoding,
        decoded: VecDeque::new(),
        failed: false,
    })
}

/// `HTTPResponse._check_close` of `http.client`.
fn check_close(head: &Head) -> bool {
    let conn = message_get(&head.message, "connection");
    if head.version == 11 {
        return conn.is_some_and(|c| pystr::lower(c).contains("close"));
    }
    if message_get(&head.message, "keep-alive").is_some_and(|v| !v.is_empty()) {
        return false;
    }
    if conn.is_some_and(|c| pystr::lower(c).contains("keep-alive")) {
        return false;
    }
    if message_get(&head.message, "proxy-connection")
        .is_some_and(|c| pystr::lower(c).contains("keep-alive"))
    {
        return false;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gai_text_as_python_shows_a_gaierror() {
        assert_eq!(
            gai_text("failed to lookup address information: Name or service not known"),
            "[Errno -2] Name or service not known"
        );
        assert_eq!(
            gai_text("failed to lookup address information: Temporary failure in name resolution"),
            "[Errno -3] Temporary failure in name resolution"
        );
        assert_eq!(gai_text("something else"), "something else");
    }

    #[test]
    fn unfold_joins_obsolete_folds() {
        assert_eq!(unfold("a\r\n b"), "a b");
        assert_eq!(unfold("a  \r\n\t b"), "a b");
        assert_eq!(unfold("a\r\nb"), "a\r\nb");
        assert_eq!(unfold("a\r\n \r\n b"), "a  b");
    }

    #[test]
    fn message_stops_at_a_line_without_colon() {
        let message = parse_message("A: 1\r\nBad Line: 2\r\nC: 3\r\n\r\n");
        assert_eq!(message, vec![("A".to_owned(), "1".to_owned())]);
    }

    #[test]
    fn bytes_repr_as_python() {
        assert_eq!(bytes_repr(b"zz\r\n"), "b'zz\\r\\n'");
        assert_eq!(bytes_repr(b"a'b"), "b\"a'b\"");
        assert_eq!(bytes_repr(b"\x00\xff"), "b'\\x00\\xff'");
    }
}
